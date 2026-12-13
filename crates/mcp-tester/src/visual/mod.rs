//! The Chrome DevTools Protocol driver for visual scenarios (Phase 130).
//!
//! Compiled only with the `visual` cargo feature (D-05). [`ChromeUiDriver`]
//! implements [`UiDriver`] against a host page that follows the mcp-preview
//! contract:
//!
//! - the widget iframe `#widget-frame`;
//! - the tool list `.tool-item[data-name="{tool}"]`;
//! - the arguments editor `#args-editor`;
//! - the run button `#execute-btn`, disabled until the host is ready;
//! - `window.previewRuntime.automation`, of which the driver uses only
//!   `since(seq)` (evidence, with message bodies), `entries(seq)` (the settle
//!   poll, without them), `epoch()`, `now()`, `lastSeq()`,
//!   `hostCallsDone()` (host tool runs and synthetic renders finished, read
//!   to know a host call is done even when it loaded no widget) and
//!   `renderSynthetic(spec)` (a widget with a synthetic tool result, used
//!   only by [`UiDriver::open_synthetic`]) and `setEnvironment(env)` (the
//!   frame size, theme and direction, used only by
//!   [`UiDriver::set_environment`]).
//!
//! The widget is reached through its frame's execution context and tapped
//! with CDP mouse events at computed coordinates (D-01). State history comes
//! from a `MutationObserver` recorder installed before any document loads
//! (D-04), and a step settles by [`crate::visual_core::settle_decision`].

pub mod browser;
pub mod frame;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail};
use chromiumoxide::cdp::browser_protocol::emulation::{
    ClearDeviceMetricsOverrideParams, SetDeviceMetricsOverrideParams,
};
use chromiumoxide::cdp::browser_protocol::page::{CaptureScreenshotFormat, Viewport};
use chromiumoxide::cdp::js_protocol::runtime::ExecutionContextId;
use chromiumoxide::page::ScreenshotParams;
use chromiumoxide::{Browser, Page};
use serde_json::{json, Value};
use tokio::task::JoinHandle;

use crate::visual_core::{
    BridgeLogSlice, HostEnvironment, LayoutSpec, SelectorError, SelectorErrorKind, SyntheticOpen,
    TapPoint, UiDriver, UiFuture,
};

use self::browser::ProfileDir;
use self::frame::{
    attr_history, click_at, context_is_live, eval_host, eval_in, host_center, host_progress,
    live_context, log_since, mark, mark_widgets_stale, settle, tap_in_widget, unmark_widgets_stale,
    wait_host, wait_host_call_done, wait_live_context, widget_context, HostProgress, Mark,
};

/// The state recorder installed in every document before its scripts run
/// (D-04): a `MutationObserver` over every attribute, lossless through the
/// `oldValue` chain.
const RECORDER_JS: &str = include_str!("recorder.js");

/// The read-only layout checks of a `ui_layout` step (G-130-R3-04): function
/// declarations with one entry point, `pmcpLayout(scopeCss, spec)`, evaluated
/// in the live widget document inside an arrow function, so none is global.
const LAYOUT_JS: &str = include_str!("layout.js");

/// How long `open` and `host_call` wait for the host and the widget.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a step waits to settle before it fails (D-04).
const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);

/// How Chrome is launched.
#[derive(Clone, Debug, Default)]
pub struct ChromeOptions {
    /// Show the browser window (headless when false)
    pub headed: bool,
    /// Launch with `--no-sandbox` (the CI escape hatch; off by default)
    pub chrome_no_sandbox: bool,
    /// Use this executable instead of detecting one
    pub chrome_executable: Option<PathBuf>,
    /// Download the pinned Chromium when no Chrome is installed
    pub allow_download: bool,
}

impl ChromeOptions {
    /// Options from the process environment: headless; `chrome_no_sandbox`
    /// only when `PMCP_CHROME_NO_SANDBOX` is exactly `1`; downloading allowed
    /// unless `CI` is set, where only `PMCP_VISUAL_ALLOW_DOWNLOAD=1` allows it.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// [`ChromeOptions::from_env`] over any variable lookup.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let is_one = |key: &str| lookup(key).as_deref() == Some("1");
        let ci = lookup("CI").is_some();
        Self {
            headed: false,
            chrome_no_sandbox: is_one("PMCP_CHROME_NO_SANDBOX"),
            chrome_executable: None,
            allow_download: !ci || is_one("PMCP_VISUAL_ALLOW_DOWNLOAD"),
        }
    }
}

/// True when a missing Chrome must fail a browser test instead of skipping it:
/// `CI` or `PMCP_VISUAL_REQUIRE_CHROME` is set.
pub fn chrome_required() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("PMCP_VISUAL_REQUIRE_CHROME").is_some()
}

/// Launch a driver for a browser test with [`ChromeOptions::from_env`].
///
/// When Chrome cannot be launched, prints
/// `SKIP: no Chrome (...); set PMCP_VISUAL_REQUIRE_CHROME=1 to fail instead`
/// and returns `None`, unless [`chrome_required`], in which case it panics
/// with the launch error.
pub async fn launch_for_tests() -> Option<ChromeUiDriver> {
    match ChromeUiDriver::launch(ChromeOptions::from_env()).await {
        Ok(driver) => Some(driver),
        Err(e) if chrome_required() => {
            panic!("Chrome is required but could not be launched: {e:#}")
        },
        Err(e) => {
            println!("SKIP: no Chrome ({e}); set PMCP_VISUAL_REQUIRE_CHROME=1 to fail instead");
            None
        },
    }
}

/// A [`UiDriver`] over one Chrome instance.
///
/// One driver serves many scenarios: each [`ChromeUiDriver::open_host`]
/// closes the previous page and opens a fresh one. Call
/// [`ChromeUiDriver::close`] when done; dropping the driver closes it on a
/// best-effort basis.
pub struct ChromeUiDriver {
    browser: Option<Browser>,
    handler: Option<JoinHandle<()>>,
    profile: Option<ProfileDir>,
    page: Option<Page>,
    ready_css: Option<String>,
    widget_ctx: Option<ExecutionContextId>,
    timeout: Duration,
    settle_timeout: Duration,
}

/// Which step runs a host tool: `open` needs the call to load a widget.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallKind {
    Open,
    Host,
}

/// What the host is asked to do: run a tool like a person, or render a
/// widget with a synthetic tool result (G-130-R3-03). Both finish the same
/// way: the host counts the run in `hostCallsDone()`.
#[derive(Clone, Copy)]
enum HostAction<'a> {
    /// Run `tool` with `args` through the tool list and the run button
    Tool { tool: &'a str, args: &'a Value },
    /// `automation.renderSynthetic(spec)` with this host spec
    Synthetic(&'a Value),
}

/// The refusal when the host page never exposes `automation.renderSynthetic`.
const NO_RENDER_SYNTHETIC: &str = "preview host has no automation.renderSynthetic; synthetic \
     results need mcp-preview 0.4.0 or later";

/// The refusal when the host page never exposes `automation.setEnvironment`.
const NO_SET_ENVIRONMENT: &str = "preview host has no automation.setEnvironment; host \
     environments need mcp-preview 0.4.0 or later";

/// Wait up to `timeout` for the host page to expose the function
/// `automation.{name}`; `refusal` is the error when it never does.
async fn require_automation(
    page: &Page,
    name: &str,
    timeout: Duration,
    refusal: &'static str,
) -> anyhow::Result<()> {
    let has = format!("typeof window.previewRuntime?.automation?.{name} === 'function'");
    if wait_host(page, &has, timeout).await.is_none() {
        bail!(refusal);
    }
    Ok(())
}

impl ChromeUiDriver {
    /// Launch Chrome for `opts`.
    pub async fn launch(opts: ChromeOptions) -> anyhow::Result<Self> {
        let launched = browser::launch(&opts).await?;
        Ok(Self {
            browser: Some(launched.browser),
            handler: Some(launched.handler),
            profile: Some(launched.profile),
            page: None,
            ready_css: None,
            widget_ctx: None,
            timeout: DEFAULT_TIMEOUT,
            settle_timeout: SETTLE_TIMEOUT,
        })
    }

    fn browser(&self) -> anyhow::Result<&Browser> {
        self.browser
            .as_ref()
            .ok_or_else(|| anyhow!("the browser is closed"))
    }

    fn page(&self) -> anyhow::Result<Page> {
        self.page
            .clone()
            .ok_or_else(|| anyhow!("no host page is open; call open_host first"))
    }

    /// Open the host page at `url` in a new page and close every other page
    /// (the previous scenario's page and Chrome's start-up tab), so one driver
    /// serving many scenarios keeps exactly one page open. The state recorder
    /// is installed before any document loads.
    pub async fn open_host(&mut self, url: &str) -> anyhow::Result<()> {
        self.ready_css = None;
        self.widget_ctx = None;
        self.page = None;
        let browser = self.browser()?;
        let page = browser.new_page("about:blank").await?;
        for other in browser.pages().await? {
            if other.target_id() != page.target_id() {
                other.close().await?;
            }
        }
        page.evaluate_on_new_document(RECORDER_JS).await?;
        page.goto(url).await?;
        self.page = Some(page);
        Ok(())
    }

    /// Evaluate a read-only expression in the host page (tests and
    /// diagnostics only; never used to click).
    pub async fn host_eval(&self, js: &str) -> anyhow::Result<Value> {
        eval_host(&self.page()?, js).await
    }

    /// Evaluate a read-only expression in the live widget document (tests
    /// and diagnostics only; never used to act on the widget).
    pub async fn widget_eval(&mut self, js: &str) -> anyhow::Result<Value> {
        let (page, ctx) = self.widget().await?;
        eval_in(&page, ctx, js).await
    }

    /// How many pages the browser has open.
    pub async fn open_page_count(&self) -> anyhow::Result<usize> {
        Ok(self.browser()?.pages().await?.len())
    }

    /// Close the page and the browser, wait for the process to exit and join
    /// the CDP handler task (bounded at 5 s).
    pub async fn close(mut self) -> anyhow::Result<()> {
        self.shutdown().await
    }

    async fn shutdown(&mut self) -> anyhow::Result<()> {
        if let Some(page) = self.page.take() {
            let _ = page.close().await;
        }
        let mut first_error = None;
        if let Some(mut b) = self.browser.take() {
            if let Err(e) = b.close().await {
                first_error = Some(anyhow!("close Chrome: {e}"));
            }
            let _ = b.wait().await;
        }
        if let Some(handler) = self.handler.take() {
            let abort = handler.abort_handle();
            if tokio::time::timeout(Duration::from_secs(5), handler)
                .await
                .is_err()
            {
                abort.abort();
                first_error.get_or_insert(anyhow!("the CDP handler task did not stop within 5 s"));
            }
        }
        self.profile.take();
        first_error.map_or(Ok(()), Err)
    }

    /// Run `tool` through the host page like a person: wait for the host,
    /// click the tool, wait for the run button, write the arguments, run.
    async fn run_host_tool(&self, page: &Page, tool: &str, args: &Value) -> anyhow::Result<()> {
        let tool_js = serde_json::to_string(tool)?;
        let finder = format!(
            "[...document.querySelectorAll('.tool-item')].find(el => el.dataset.name === {tool_js}) || null"
        );
        if wait_host(page, &format!("!!({finder})"), self.timeout)
            .await
            .is_none()
        {
            bail!("preview host not ready: tool item .tool-item[data-name={tool_js}] not found");
        }
        let item = host_center(page, &finder)
            .await?
            .ok_or_else(|| anyhow!("tool item {tool_js} vanished"))?;
        click_at(page, item).await?;
        let enabled = "(() => { const b = document.getElementById('execute-btn'); return !!b && !b.disabled; })()";
        if wait_host(page, enabled, self.timeout).await.is_none() {
            bail!("preview host not ready: #execute-btn missing or still disabled after selecting {tool_js}");
        }
        let text = serde_json::to_string(&serde_json::to_string_pretty(args)?)?;
        let set = format!(
            "(() => {{ const ed = document.getElementById('args-editor'); if (!ed) return false; \
             ed.value = {text}; ed.dispatchEvent(new Event('input', {{bubbles: true}})); return true; }})()"
        );
        if eval_host(page, &set).await? != Value::Bool(true) {
            bail!("preview host not ready: #args-editor missing");
        }
        let run = host_center(page, "document.getElementById('execute-btn')")
            .await?
            .ok_or_else(|| anyhow!("#execute-btn vanished"))?;
        click_at(page, run).await
    }

    /// Start a synthetic render (G-130-R3-03): wait for the host page to
    /// expose `automation.renderSynthetic`, then call it with `spec` WITHOUT
    /// awaiting the render. Completion is read from `hostCallsDone()`,
    /// exactly as for a tool run.
    async fn start_synthetic(&self, page: &Page, spec: &Value) -> anyhow::Result<()> {
        require_automation(page, "renderSynthetic", self.timeout, NO_RENDER_SYNTHETIC).await?;
        let spec = serde_json::to_string(spec)?;
        eval_host(
            page,
            &format!("(window.previewRuntime.automation.renderSynthetic({spec}), true)"),
        )
        .await?;
        Ok(())
    }

    /// Ask the host to run `action`: a tool run or a synthetic render.
    async fn start_action(&self, page: &Page, action: HostAction<'_>) -> anyhow::Result<()> {
        match action {
            HostAction::Tool { tool, args } => self.run_host_tool(page, tool, args).await,
            HostAction::Synthetic(spec) => self.start_synthetic(page, spec).await,
        }
    }

    /// Run `action` (a tool run or a synthetic render) through the host and
    /// wait for the host to report it finished (`hostCallsDone()`), then
    /// settle (D-04).
    ///
    /// When the host loaded a new widget document (`epoch()` advanced), the
    /// new document must match `ready` exactly once (when given) and becomes
    /// the cached widget. When it loaded none, the previous widget is current
    /// again; `open` (`CallKind::Open`) then fails at once with a `NotFound`
    /// selector error for its `ready`, while a host call carries on.
    ///
    /// A synthetic render (`open_synthetic`) is a `CallKind::Open` like a
    /// tool-form `open`: it shares every rule here, and differs only in how
    /// [`HostAction`] starts it.
    ///
    /// A call that fails before the host reports the run finished (an
    /// unknown tool, a run button that stays disabled, a host page without
    /// `renderSynthetic`, a run the host never reports finished, a failed log
    /// mark) clears the stale marks unless a
    /// new document was loaded (`epoch()` advanced; an unreadable epoch
    /// counts as unchanged), so the current widget stays usable and its
    /// evidence capturable. The error is returned unchanged.
    async fn call_and_settle(
        &mut self,
        action: HostAction<'_>,
        ready: Option<&str>,
        kind: CallKind,
    ) -> anyhow::Result<()> {
        let page = self.page()?;
        let start = host_progress(&page).await?;
        mark_widgets_stale(&page).await;
        let (before, done) = match self.run_and_wait(&page, action, start.calls_done).await {
            Ok(ran) => ran,
            Err(e) => {
                restore_after_failed_call(&page, start.epoch).await;
                return Err(e);
            },
        };
        if done.epoch == start.epoch {
            unmark_widgets_stale(&page).await;
            if kind == CallKind::Open {
                let css = ready.unwrap_or_default();
                return Err(SelectorError::new("", css, SelectorErrorKind::NotFound).into());
            }
        } else {
            self.adopt_new_document(&page, ready).await?;
        }
        settle(&page, before, self.settle_timeout).await
    }

    /// Every fallible step of a host call after the widgets are marked stale:
    /// mark the log, start `action` in the host, and wait for the host to
    /// report a run finished beyond `calls_before`.
    async fn run_and_wait(
        &self,
        page: &Page,
        action: HostAction<'_>,
        calls_before: u64,
    ) -> anyhow::Result<(Mark, HostProgress)> {
        let before = mark(page).await?;
        self.start_action(page, action).await?;
        let done = wait_host_call_done(page, calls_before, self.timeout).await?;
        Ok((before, done))
    }

    /// Cache the new widget document: the one matching `ready` exactly once,
    /// or the first live one when no `ready` is known.
    async fn adopt_new_document(&mut self, page: &Page, ready: Option<&str>) -> anyhow::Result<()> {
        match ready {
            Some(ready) => {
                let ctx = widget_context(page, ready, self.timeout).await?;
                self.widget_ctx = Some(ctx);
                self.ready_css = Some(ready.to_string());
            },
            None => self.widget_ctx = wait_live_context(page, self.timeout).await?,
        }
        Ok(())
    }

    async fn open_inner(&mut self, tool: &str, args: &Value, ready: &str) -> anyhow::Result<()> {
        self.call_and_settle(HostAction::Tool { tool, args }, Some(ready), CallKind::Open)
            .await
    }

    async fn host_call_inner(&mut self, tool: &str, args: &Value) -> anyhow::Result<()> {
        let ready = self.ready_css.clone();
        self.call_and_settle(
            HostAction::Tool { tool, args },
            ready.as_deref(),
            CallKind::Host,
        )
        .await
    }

    /// A synthetic render is an `open`: the same completion, new-document,
    /// ready and settle rules, with no tool call (G-130-R3-03).
    async fn open_synthetic_inner(
        &mut self,
        spec: &SyntheticOpen,
        ready: &str,
    ) -> anyhow::Result<()> {
        let host_spec = spec.host_spec();
        self.call_and_settle(
            HostAction::Synthetic(&host_spec),
            Some(ready),
            CallKind::Open,
        )
        .await
    }

    /// Apply `env` in the host page (G-130-R3-01, G-130-R3-02): wait for
    /// `automation.setEnvironment`, call it (awaited; it answers with the
    /// host's `environment()`), and fail when a requested field was not
    /// applied. When a widget is live, the host-context change it receives
    /// is settled like any other bridge traffic (D-04).
    async fn set_environment_inner(&mut self, env: &HostEnvironment) -> anyhow::Result<()> {
        let page = self.page()?;
        require_automation(&page, "setEnvironment", self.timeout, NO_SET_ENVIRONMENT).await?;
        let before = if self.has_frame_inner().await? {
            Some(mark(&page).await?)
        } else {
            None
        };
        let spec = serde_json::to_string(env)?;
        let got = eval_host(
            &page,
            &format!("window.previewRuntime.automation.setEnvironment({spec})"),
        )
        .await?;
        if let Some((key, want, have)) = env.mismatch(&got) {
            bail!("the preview host did not apply {key}: asked {want}, got {have}");
        }
        if let Some(before) = before {
            settle(&page, before, self.settle_timeout).await?;
        }
        Ok(())
    }

    /// Run the layout checks of `spec` in the live widget document
    /// (G-130-R3-04) over the element `scope_css` matches, or the whole
    /// document. A scope that matches nothing is a `NotFound` selector error.
    async fn layout_inner(
        &mut self,
        scope_css: Option<&str>,
        spec: &LayoutSpec,
    ) -> anyhow::Result<Value> {
        let (page, ctx) = self.widget().await?;
        let scope = serde_json::to_string(&scope_css)?;
        let spec_json = serde_json::to_string(spec)?;
        // The script's declarations live inside this arrow, so none is global.
        let js = format!("(() => {{\n{LAYOUT_JS}\nreturn pmcpLayout({scope}, {spec_json});\n}})()");
        let observed = eval_in(&page, ctx, &js).await?;
        if observed.is_null() {
            let css = scope_css.unwrap_or(":root");
            return Err(SelectorError::new("", css, SelectorErrorKind::NotFound).into());
        }
        Ok(observed)
    }

    /// The host page and the live widget document's context (WR-05).
    ///
    /// Uses the cached context while it is live, else re-resolves to the live
    /// (not stale) widget document. It never evaluates the `ready` selector:
    /// `ready` is checked only by `open` and by a host call that loads a new
    /// document, so a widget that changes view keeps working.
    async fn widget(&mut self) -> anyhow::Result<(Page, ExecutionContextId)> {
        let page = self.page()?;
        if self.ready_css.is_none() && self.widget_ctx.is_none() {
            bail!("no widget is open; run ui_open first");
        }
        if let Some(ctx) = self.widget_ctx {
            if context_is_live(&page, ctx).await {
                return Ok((page, ctx));
            }
        }
        let ctx = wait_live_context(&page, self.timeout)
            .await?
            .ok_or_else(|| anyhow!("no live widget document in the host page"))?;
        self.widget_ctx = Some(ctx);
        Ok((page, ctx))
    }

    /// Evaluate `js` against the first element matching `css` (bound as
    /// `el`); a `null` result means no element matched.
    async fn on_element(&mut self, css: &str, js: &str) -> anyhow::Result<Value> {
        let (page, ctx) = self.widget().await?;
        let sel = serde_json::to_string(css)?;
        let v = eval_in(
            &page,
            ctx,
            &format!(
                "(() => {{ const el = document.querySelector({sel}); return el ? ({js}) : null; }})()"
            ),
        )
        .await?;
        if v.is_null() {
            bail!("no element matches {css} in the widget");
        }
        Ok(v)
    }

    async fn tap_inner(&mut self, css: &str) -> anyhow::Result<TapPoint> {
        let (page, ctx) = self.widget().await?;
        let before = mark(&page).await?;
        let point = tap_in_widget(&page, ctx, css).await?;
        settle(&page, before, self.settle_timeout).await?;
        Ok(point)
    }

    async fn states_inner(&mut self, css: &str, attr: &str) -> anyhow::Result<Vec<Value>> {
        let (page, ctx) = self.widget().await?;
        attr_history(&page, ctx, css, attr).await
    }

    async fn attr_inner(&mut self, css: &str, attr: &str) -> anyhow::Result<Value> {
        let name = serde_json::to_string(attr)?;
        let v = self
            .on_element(css, &format!("{{value: el.getAttribute({name})}}"))
            .await?;
        Ok(v.get("value").cloned().unwrap_or(Value::Null))
    }

    async fn text_inner(&mut self, css: &str) -> anyhow::Result<String> {
        let v = self
            .on_element(css, "(el.textContent || '').trim()")
            .await?;
        Ok(v.as_str().unwrap_or_default().to_string())
    }

    async fn bridge_log_inner(&self, since_seq: u64) -> anyhow::Result<BridgeLogSlice> {
        log_since(&self.page()?, since_seq).await
    }

    /// True when a page is open and holds a live widget document, whether or
    /// not `open` matched its `ready` (WR-04, D-15).
    async fn has_frame_inner(&self) -> anyhow::Result<bool> {
        let Some(page) = self.page.as_ref() else {
            return Ok(false);
        };
        Ok(matches!(live_context(page).await, Ok(Some(_))))
    }

    async fn begin_step_inner(&self) -> anyhow::Result<u64> {
        Ok(mark(&self.page()?).await?.seq)
    }

    async fn capture_inner(
        &self,
        dir: &Path,
        target: Option<&str>,
        since_seq: u64,
    ) -> anyhow::Result<Vec<PathBuf>> {
        tokio::fs::create_dir_all(dir).await?;
        let page = self.page()?;
        let files = evidence_files(gather_evidence(&page, target, since_seq).await)?;
        let mut written = Vec::with_capacity(files.len());
        for (name, bytes) in files {
            let path = dir.join(name);
            tokio::fs::write(&path, bytes).await?;
            written.push(path);
        }
        Ok(written)
    }

    async fn count_inner(&mut self, css: &str) -> anyhow::Result<usize> {
        let (page, ctx) = self.widget().await?;
        let sel = serde_json::to_string(css)?;
        let v = eval_in(
            &page,
            ctx,
            &format!("(() => {{ try {{ return document.querySelectorAll({sel}).length; }} catch (e) {{ return -1; }} }})()"),
        )
        .await?;
        match v.as_i64() {
            Some(-1) => Err(SelectorError::new("", css, SelectorErrorKind::Syntax).into()),
            Some(n) => Ok(usize::try_from(n).unwrap_or(0)),
            None => bail!("count of {css} returned {v}"),
        }
    }
}

impl Drop for ChromeUiDriver {
    fn drop(&mut self) {
        // Best effort: `close` was never called. Abort the handler task;
        // chromiumoxide kills the Chrome child on drop, and the profile
        // directory removes itself.
        if let Some(handler) = self.handler.take() {
            handler.abort();
        }
    }
}

/// After a host call that failed before the host reported the run finished:
/// when `epoch()` moved past `start_epoch`, a new widget document was loaded
/// and is already fresh, so the marks stay; otherwise (unchanged, or the epoch
/// could not be read) clear them, so the previous widget is current again.
async fn restore_after_failed_call(page: &Page, start_epoch: u64) {
    match host_progress(page).await {
        Ok(now) if now.epoch != start_epoch => {},
        _ => unmark_widgets_stale(page).await,
    }
}

/// A PNG of the widget frame, clipped to its rect; a full-page PNG when the
/// clip is not possible, with the reason as a note for bridge.json.
///
/// A frame larger than the part of the host page that shows it (a step
/// viewport wider than the preview's widget area, G-130-R4-02) is captured
/// whole, through [`with_viewport_override`]. Otherwise the capture is
/// exactly [`clipped_screenshot`].
async fn screenshot_widget(page: &Page) -> (anyhow::Result<Vec<u8>>, Option<String>) {
    match frame_overflow(page).await {
        Some(overflow) => with_viewport_override(page, &overflow).await,
        None => clipped_screenshot(page).await,
    }
}

/// How far a px-sized `#widget-frame` extends past the part of the host
/// page that shows it, and the page's own viewport size.
#[derive(serde::Deserialize)]
struct FrameOverflow {
    /// CSS px of frame width the visible area cuts off (0 for an unsized axis)
    extra_w: u32,
    /// CSS px of frame height the visible area cuts off (0 for an unsized axis)
    extra_h: u32,
    /// The host page's `innerWidth`
    inner_w: u32,
    /// The host page's `innerHeight`
    inner_h: u32,
}

/// The visible box of the frame is its rect intersected with the window and
/// with the padding boxes of the ancestors that clip it (`#widget-container`,
/// `.preview-container`, `.preview-area`). Only an axis the environment sized
/// in px counts: an unsized axis follows its container and must not grow, or
/// the widget would be resized.
const FRAME_OVERFLOW_JS: &str = "(() => { const f = document.getElementById('widget-frame');  if (!f) return null; const r = f.getBoundingClientRect();  if (!(r.width > 0 && r.height > 0)) return null;  let left = 0, top = 0, right = window.innerWidth, bottom = window.innerHeight;  for (const sel of ['#widget-container', '.preview-container', '.preview-area']) {    const el = document.querySelector(sel); if (!el) continue; const b = el.getBoundingClientRect();    const l = b.left + el.clientLeft, t = b.top + el.clientTop;    left = Math.max(left, l); top = Math.max(top, t);    right = Math.min(right, l + el.clientWidth); bottom = Math.min(bottom, t + el.clientHeight); }  const vw = Math.max(0, Math.min(r.right, right) - Math.max(r.left, left));  const vh = Math.max(0, Math.min(r.bottom, bottom) - Math.max(r.top, top));  const px = (v) => /px$/.test(v);  return { extra_w: px(f.style.width) ? Math.ceil(Math.max(0, r.width - vw)) : 0,           extra_h: px(f.style.height) ? Math.ceil(Math.max(0, r.height - vh)) : 0,           inner_w: Math.ceil(window.innerWidth), inner_h: Math.ceil(window.innerHeight) }; })()";

/// Pin each axis of `#widget-frame` that the environment left unsized to the
/// px size it has now, so the frame keeps its size while the host page is
/// grown: an unsized axis follows its container, which can change when the
/// page is wider (host controls above it wrap onto fewer lines). The previous
/// inline sizes are kept for [`FRAME_UNPIN_JS`].
const FRAME_PIN_JS: &str = "(() => { const f = document.getElementById('widget-frame');  if (!f) return false; const r = f.getBoundingClientRect();  window.__pmcpFramePin = { width: f.style.width, height: f.style.height };  if (!/px$/.test(f.style.width)) f.style.width = r.width + 'px';  if (!/px$/.test(f.style.height)) f.style.height = r.height + 'px'; return true; })()";

/// Put back the inline sizes [`FRAME_PIN_JS`] replaced.
const FRAME_UNPIN_JS: &str = "(() => { const f = document.getElementById('widget-frame');  const p = window.__pmcpFramePin; delete window.__pmcpFramePin;  if (!f || !p) return false; f.style.width = p.width; f.style.height = p.height; return true; })()";

/// The frame's overflow past its visible area, or `None` when it has none
/// (or cannot be measured, which keeps the plain clipped capture).
async fn frame_overflow(page: &Page) -> Option<FrameOverflow> {
    let value = eval_host(page, FRAME_OVERFLOW_JS).await.ok()?;
    let overflow: FrameOverflow = serde_json::from_value(value).ok()?;
    (overflow.extra_w > 0 || overflow.extra_h > 0).then_some(overflow)
}

/// Capture the frame whole while the host page's viewport is grown by the
/// frame's overflow (a temporary CDP device-metrics override, at the
/// device's own scale). The frame keeps its px size on both axes (the
/// unsized one is pinned for the capture), so the widget sees no resize and
/// is sent no message. The override is cleared and the pin removed on every
/// path, after a failed screenshot too; a failure in any of these is a note
/// for bridge.json, never an error.
async fn with_viewport_override(
    page: &Page,
    overflow: &FrameOverflow,
) -> (anyhow::Result<Vec<u8>>, Option<String>) {
    let grow = SetDeviceMetricsOverrideParams::new(
        i64::from(overflow.inner_w.saturating_add(overflow.extra_w)),
        i64::from(overflow.inner_h.saturating_add(overflow.extra_h)),
        0.0,
        false,
    );
    let pinned = eval_host(page, FRAME_PIN_JS)
        .await
        .err()
        .map(|e| format!("the frame's size could not be pinned for the capture ({e:#})"));
    let grown = page.execute(grow).await.err().map(|e| {
        format!("the host page could not be grown to show the whole frame ({e}); the screenshot may be cut")
    });
    let (png, note) = clipped_screenshot(page).await;
    let cleared = page
        .execute(ClearDeviceMetricsOverrideParams::default())
        .await
        .err()
        .map(|e| format!("the host page's size override could not be cleared ({e})"));
    let unpinned = eval_host(page, FRAME_UNPIN_JS)
        .await
        .err()
        .map(|e| format!("the frame's size pin could not be removed ({e:#})"));
    let notes: Vec<String> = [pinned, grown, note, cleared, unpinned]
        .into_iter()
        .flatten()
        .collect();
    (png, (!notes.is_empty()).then(|| notes.join("; ")))
}

/// [`screenshot_widget`]'s plain capture: the frame's rect as it is shown.
async fn clipped_screenshot(page: &Page) -> (anyhow::Result<Vec<u8>>, Option<String>) {
    let rect = eval_host(
        page,
        "(() => { const f = document.getElementById('widget-frame'); if (!f) return null; \
         const r = f.getBoundingClientRect(); if (!(r.width > 0 && r.height > 0)) return null; \
         return {x: r.left + window.scrollX, y: r.top + window.scrollY, width: r.width, height: r.height}; })()",
    )
    .await
    .unwrap_or(Value::Null);
    let note = match serde_json::from_value::<ClipRect>(rect) {
        Ok(r) => {
            let clip = Viewport {
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
                scale: 1.0,
            };
            let params = ScreenshotParams::builder()
                .format(CaptureScreenshotFormat::Png)
                .clip(clip)
                .build();
            match page.screenshot(params).await {
                Ok(png) => return (Ok(png), None),
                Err(e) => {
                    format!("clipped widget screenshot failed ({e}); full-page screenshot instead")
                },
            }
        },
        Err(_) => "no visible #widget-frame; full-page screenshot instead".to_string(),
    };
    let params = ScreenshotParams::builder()
        .format(CaptureScreenshotFormat::Png)
        .full_page(true)
        .build();
    (
        page.screenshot(params).await.map_err(Into::into),
        Some(note),
    )
}

/// Every evidence part of a step, each gathered on its own: one part's
/// failure never stops the others being read.
struct EvidenceParts {
    /// The widget PNG
    png: anyhow::Result<Vec<u8>>,
    /// Why the screenshot is not the clipped widget, when it is not
    png_note: Option<String>,
    /// The widget document's outer HTML
    html: anyhow::Result<String>,
    /// The bridge-log slice since the step began
    bridge: anyhow::Result<BridgeLogSlice>,
    /// The recorder store for the step's target
    states: anyhow::Result<Value>,
}

/// Read every evidence part from `page`, keeping each result.
async fn gather_evidence(page: &Page, target: Option<&str>, since_seq: u64) -> EvidenceParts {
    let (png, png_note) = screenshot_widget(page).await;
    let (html, states) = match live_context(page).await {
        Ok(ctx) => (
            widget_html(page, ctx).await,
            state_store(page, ctx, target).await,
        ),
        Err(e) => (
            Err(anyhow!("widget document lookup failed: {e:#}")),
            Err(anyhow!("widget document lookup failed: {e:#}")),
        ),
    };
    EvidenceParts {
        png,
        png_note,
        html,
        bridge: log_since(page, since_seq).await,
        states,
    }
}

/// The part's value, or `None` with `<name> failed: <error>` added to `notes`.
fn keep_part<T>(part: anyhow::Result<T>, name: &str, notes: &mut Vec<String>) -> Option<T> {
    match part {
        Ok(value) => Some(value),
        Err(e) => {
            notes.push(format!("{name} failed: {e:#}"));
            None
        },
    }
}

/// The evidence files to write, by name, from the gathered parts (WR-08).
///
/// Every part that was read is written: widget.png, widget.html and
/// states.json only when theirs succeeded, and bridge.json always (the slice,
/// or `{"entries": [], "error": ...}` when the log could not be read). Each
/// failed part adds `<part> failed: <error>` to bridge.json's `note`, after
/// the screenshot's own note. Fails only when no part could be read.
fn evidence_files(parts: EvidenceParts) -> anyhow::Result<Vec<(&'static str, Vec<u8>)>> {
    let mut notes: Vec<String> = parts.png_note.into_iter().collect();
    let bridge_error = parts.bridge.as_ref().err().map(|e| format!("{e:#}"));
    let png = keep_part(parts.png, "screenshot", &mut notes);
    let html = keep_part(parts.html, "widget.html", &mut notes);
    let bridge = keep_part(parts.bridge, "bridge log", &mut notes);
    let states = keep_part(parts.states, "states", &mut notes);
    if png.is_none() && html.is_none() && bridge.is_none() && states.is_none() {
        bail!("no evidence could be captured: {}", notes.join("; "));
    }
    let mut bridge = match bridge {
        Some(slice) => serde_json::to_value(slice)?,
        None => json!({ "entries": [], "error": bridge_error }),
    };
    if !notes.is_empty() {
        bridge["note"] = Value::String(notes.join("; "));
    }
    let mut files = Vec::with_capacity(4);
    if let Some(png) = png {
        files.push(("widget.png", png));
    }
    if let Some(html) = html {
        files.push(("widget.html", html.into_bytes()));
    }
    files.push(("bridge.json", serde_json::to_vec_pretty(&bridge)?));
    if let Some(states) = states {
        files.push(("states.json", serde_json::to_vec_pretty(&states)?));
    }
    Ok(files)
}

/// The widget frame's rect in page coordinates.
#[derive(serde::Deserialize)]
struct ClipRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// The widget document's outer HTML.
async fn widget_html(page: &Page, ctx: Option<ExecutionContextId>) -> anyhow::Result<String> {
    let Some(ctx) = ctx else {
        return Ok("<!-- no live widget document -->".to_string());
    };
    let v = eval_in(page, ctx, "document.documentElement.outerHTML").await?;
    Ok(v.as_str().unwrap_or_default().to_string())
}

/// The recorder store for `target`, or all of it.
async fn state_store(
    page: &Page,
    ctx: Option<ExecutionContextId>,
    target: Option<&str>,
) -> anyhow::Result<Value> {
    let Some(ctx) = ctx else {
        return Ok(json!({ "target": target, "states": [] }));
    };
    let css = serde_json::to_string(&target)?;
    let states = eval_in(
        page,
        ctx,
        &format!(
            "(typeof window.__pmcpStateStore === 'function' ? window.__pmcpStateStore({css}) : [])"
        ),
    )
    .await?;
    Ok(json!({ "target": target, "states": states }))
}

impl UiDriver for ChromeUiDriver {
    fn open<'a>(
        &'a mut self,
        tool: &'a str,
        arguments: &'a Value,
        ready_css: &'a str,
    ) -> UiFuture<'a, ()> {
        Box::pin(self.open_inner(tool, arguments, ready_css))
    }

    fn count<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, usize> {
        Box::pin(self.count_inner(css))
    }

    fn tap<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, TapPoint> {
        Box::pin(self.tap_inner(css))
    }

    fn states<'a>(&'a mut self, css: &'a str, attr: &'a str) -> UiFuture<'a, Vec<Value>> {
        Box::pin(self.states_inner(css, attr))
    }

    fn attr<'a>(&'a mut self, css: &'a str, attr: &'a str) -> UiFuture<'a, Value> {
        Box::pin(self.attr_inner(css, attr))
    }

    fn text<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, String> {
        Box::pin(self.text_inner(css))
    }

    fn bridge_log(&mut self, since_seq: u64) -> UiFuture<'_, BridgeLogSlice> {
        Box::pin(self.bridge_log_inner(since_seq))
    }

    fn host_call<'a>(&'a mut self, tool: &'a str, arguments: &'a Value) -> UiFuture<'a, ()> {
        Box::pin(self.host_call_inner(tool, arguments))
    }

    fn open_synthetic<'a>(
        &'a mut self,
        spec: &'a SyntheticOpen,
        ready_css: &'a str,
    ) -> UiFuture<'a, ()> {
        Box::pin(self.open_synthetic_inner(spec, ready_css))
    }

    fn set_environment<'a>(&'a mut self, env: &'a HostEnvironment) -> UiFuture<'a, ()> {
        Box::pin(self.set_environment_inner(env))
    }

    fn layout<'a>(
        &'a mut self,
        scope_css: Option<&'a str>,
        spec: &'a LayoutSpec,
    ) -> UiFuture<'a, Value> {
        Box::pin(self.layout_inner(scope_css, spec))
    }

    fn has_frame(&mut self) -> UiFuture<'_, bool> {
        Box::pin(self.has_frame_inner())
    }

    fn begin_step(&mut self) -> UiFuture<'_, u64> {
        Box::pin(self.begin_step_inner())
    }

    fn capture_evidence<'a>(
        &'a mut self,
        dir: &'a Path,
        target_css: Option<&'a str>,
        since_seq: u64,
    ) -> UiFuture<'a, Vec<PathBuf>> {
        Box::pin(self.capture_inner(dir, target_css, since_seq))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    const CARDS_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="shortlist">
  <article data-testid="card">One</article>
  <article data-testid="card">Two</article>
  <article data-testid="card">Three</article>
</main></body></html>"#;

    /// A self-contained host page implementing the preview contract. The tool
    /// items appear after `delay_ms`:
    ///
    /// - `show`: selecting it enables the run button, which loads `widget`
    ///   into a sandboxed `#widget-frame`;
    /// - `locked`: selecting it leaves the run button disabled;
    /// - `hang`: selecting it enables the run button, but the run never
    ///   finishes (no new document, `hostCallsDone()` never moves).
    fn stub_host(widget: &str, delay_ms: u64) -> String {
        let widget_js = serde_json::to_string(widget).unwrap().replace("</", "<\\/");
        let html = format!(
            r#"<!doctype html><html><body>
<div id="tools"></div>
<textarea id="args-editor">{{}}</textarea>
<button id="execute-btn" disabled>Run</button>
<iframe id="widget-frame" style="width:600px;height:400px"></iframe>
<script>
let selected = null, epoch = 0, calls = 0;
window.previewRuntime = {{ automation: Object.freeze({{
  since: (s) => ({{ entries: [], dropped: 0, next_seq: 1 }}),
  entries: (s) => ({{ entries: [], dropped: 0, next_seq: 1 }}),
  epoch: () => epoch, now: () => Date.now(), lastSeq: () => 0,
  hostCallsDone: () => calls,
}}) }};
function addTool(name, enables) {{
  const item = document.createElement('div');
  item.className = 'tool-item'; item.dataset.name = name; item.textContent = name;
  item.addEventListener('click', () => {{ selected = name; document.getElementById('execute-btn').disabled = !enables; }});
  document.getElementById('tools').appendChild(item);
}}
setTimeout(() => {{
  addTool('show', true);
  addTool('locked', false);
  addTool('hang', true);
}}, {delay_ms});
document.getElementById('execute-btn').addEventListener('click', () => {{
  if (!selected) return;
  if (selected === 'hang') return;
  const f = document.getElementById('widget-frame');
  f.setAttribute('sandbox', 'allow-scripts');
  epoch += 1;
  f.srcdoc = {widget_js};
  calls += 1;
}});
</script></body></html>"#
        );
        format!(
            "data:text/html;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(html)
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_tracer_open_and_count() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.open_host(&stub_host(CARDS_WIDGET, 0)).await.unwrap();
        d.open(
            "show",
            &serde_json::json!({}),
            "[data-testid=\"shortlist\"]",
        )
        .await
        .unwrap();
        assert_eq!(d.count("[data-testid=\"card\"]").await.unwrap(), 3);
        d.close().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_waits_for_delayed_host_controls() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.open_host(&stub_host(CARDS_WIDGET, 1500)).await.unwrap();
        d.open(
            "show",
            &serde_json::json!({"n": 1}),
            "[data-testid=\"shortlist\"]",
        )
        .await
        .unwrap();
        assert_eq!(d.count("[data-testid=\"card\"]").await.unwrap(), 3);
        d.close().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_ready_must_match_exactly_one() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.timeout = Duration::from_millis(1500);
        d.open_host(&stub_host(CARDS_WIDGET, 0)).await.unwrap();
        let err = d
            .open(
                "show",
                &serde_json::json!({}),
                "[data-testid=\"card\"]:nth-child(-n+2)",
            )
            .await
            .unwrap_err();
        let sel = err
            .downcast_ref::<SelectorError>()
            .expect("a SelectorError");
        assert_eq!(sel.kind, SelectorErrorKind::Ambiguous(2), "{err}");
        d.close().await.unwrap();
    }

    /// G-130-R3-04 (130-27): a 900 px wide block inside the 600 px stub
    /// frame overflows the document horizontally.
    const OVERFLOW_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="root"><div data-testid="wide" style="width:900px;height:40px">wide</div></main>
</body></html>"#;

    /// G-130-R3-04 (130-27): the same root with content that fits.
    const CLEAN_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="root"><div data-testid="narrow" style="width:200px;height:40px">narrow</div></main>
</body></html>"#;

    /// A visual scenario: open `show` (ready `root`), then one `ui_layout`
    /// step with the `root_overflow` check over the whole document.
    fn root_overflow_scenario() -> crate::scenario::TestScenario {
        serde_yaml::from_str(
            "name: layout\nselectors:\n  root: '[data-testid=\"root\"]'\nsteps:\n  \
             - name: open\n    operation: { type: ui_open, tool: show, ready: root }\n  \
             - name: layout\n    operation: { type: ui_layout, checks: [{ check: root_overflow }] }\n",
        )
        .expect("layout scenario")
    }

    /// Run `root_overflow_scenario` through `execute_reported` with the
    /// Chrome driver over a never-contacted server; the layout step's result.
    async fn run_layout_step(d: &mut ChromeUiDriver, strict: bool) -> crate::scenario::StepResult {
        let mut tester = crate::tester::ServerTester::offline().expect("offline tester");
        let mut executor = crate::scenario_executor::ScenarioExecutor::new(&mut tester, false)
            .with_ui_driver(d)
            .with_strict(strict);
        let result = executor
            .execute_reported(root_overflow_scenario())
            .await
            .expect("execute_reported");
        result
            .step_results
            .into_iter()
            .find(|s| s.step_name == "layout")
            .expect("the layout step")
    }

    /// G-130-R3-04 (130-27): a widget wider than its frame is one or more
    /// `root_overflow` findings measured in real Chrome; the step passes
    /// without strict mode and fails with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_layout_root_overflow_through_executor() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.open_host(&stub_host(OVERFLOW_WIDGET, 0)).await.unwrap();
        let step = run_layout_step(&mut d, false).await;
        assert_eq!(
            step.status,
            Some(crate::visual_core::StepStatus::Pass),
            "{step:?}"
        );
        let observed = step.response.expect("an observation");
        println!("chrome_driver_layout_root_overflow_through_executor: {observed}");
        assert_eq!(observed["width"], 600, "{observed}");
        assert!(observed["count"].as_u64().unwrap_or(0) >= 1, "{observed}");
        let first = &observed["findings"][0];
        assert_eq!(first["check"], "root_overflow", "{observed}");
        assert!(
            first["measured"].as_f64().unwrap_or(0.0) > first["limit"].as_f64().unwrap_or(f64::MAX),
            "{observed}"
        );
        assert!(
            first["element"].as_str().unwrap_or("").contains("wide"),
            "{observed}"
        );
        assert_eq!(observed["truncated"], false);

        d.open_host(&stub_host(OVERFLOW_WIDGET, 0)).await.unwrap();
        let step = run_layout_step(&mut d, true).await;
        assert_eq!(
            step.status,
            Some(crate::visual_core::StepStatus::Fail),
            "{step:?}"
        );
        assert!(step
            .assertion_results
            .iter()
            .any(|a| !a.passed && a.assertion == "layout findings (--strict)"));
        d.close().await.unwrap();
    }

    /// G-130-R3-04 (130-27): content that fits its frame has no findings.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_layout_clean_widget_has_no_findings() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.open_host(&stub_host(CLEAN_WIDGET, 0)).await.unwrap();
        let step = run_layout_step(&mut d, true).await;
        let observed = step.response.clone().expect("an observation");
        println!("chrome_driver_layout_clean_widget_has_no_findings: {observed}");
        assert_eq!(
            step.status,
            Some(crate::visual_core::StepStatus::Pass),
            "{step:?}"
        );
        assert_eq!(observed["count"], 0, "{observed}");
        assert_eq!(observed["findings"], serde_json::json!([]));
        assert_eq!(observed["width"], 600, "{observed}");
        d.close().await.unwrap();
    }

    /// G-130-R3-04 (130-27, T-130-108): the layout script reads geometry and
    /// computed styles only. Positive control: it does read
    /// `getBoundingClientRect`. It names no DOM, style, scroll or focus write,
    /// and it is plain ASCII, so no invisible or bidi character hides in it.
    #[test]
    fn layout_js_is_read_only() {
        assert!(
            LAYOUT_JS.contains("getBoundingClientRect"),
            "positive control: the layout script measures geometry"
        );
        assert!(
            LAYOUT_JS.contains("getComputedStyle"),
            "positive control: the layout script reads computed styles"
        );
        for write in [
            "appendChild",
            "removeChild",
            "insertBefore",
            "replaceChild",
            "replaceChildren",
            "setAttribute",
            "removeAttribute",
            "toggleAttribute",
            "innerHTML",
            "outerHTML =",
            "textContent =",
            "innerText =",
            ".style.",
            "dataset",
            "classList",
            "scrollTo",
            "scrollBy",
            "scrollIntoView",
            "scrollTop =",
            "scrollLeft =",
            "focus(",
            "blur(",
            "click(",
            "dispatchEvent",
            "document.write",
        ] {
            assert!(
                !LAYOUT_JS.contains(write),
                "the layout script must not contain `{write}`"
            );
        }
        assert!(
            LAYOUT_JS.is_ascii(),
            "the layout script must be plain ASCII"
        );
    }

    /// Parts that all succeed, for the evidence tests to break one at a time.
    fn good_parts() -> EvidenceParts {
        EvidenceParts {
            png: Ok(b"\x89PNG-bytes".to_vec()),
            png_note: None,
            html: Ok("<html><body data-testid=\"card\"></body></html>".to_string()),
            bridge: Ok(BridgeLogSlice {
                entries: Vec::new(),
                dropped: 0,
                next_seq: 7,
            }),
            states: Ok(serde_json::json!({ "target": null, "states": [] })),
        }
    }

    fn names(files: &[(&'static str, Vec<u8>)]) -> Vec<&'static str> {
        files.iter().map(|(name, _)| *name).collect()
    }

    fn bridge_json(files: &[(&'static str, Vec<u8>)]) -> Value {
        let (_, bytes) = files
            .iter()
            .find(|(name, _)| *name == "bridge.json")
            .expect("bridge.json is always written");
        serde_json::from_slice(bytes).unwrap()
    }

    /// Positive control: with every part present all four files are written.
    #[test]
    fn visual_evidence_all_parts_write_four_files() {
        let files = evidence_files(good_parts()).unwrap();
        assert_eq!(
            names(&files),
            ["widget.png", "widget.html", "bridge.json", "states.json"]
        );
        assert!(bridge_json(&files).get("note").is_none());
    }

    /// WR-08 (130-18): a screenshot failure keeps the DOM, bridge slice and
    /// states, and records why the screenshot is missing.
    #[test]
    fn visual_evidence_partial_when_screenshot_fails() {
        let parts = EvidenceParts {
            png: Err(anyhow!("detached frame")),
            ..good_parts()
        };
        let files = evidence_files(parts).expect("partial evidence is not an error");
        assert_eq!(names(&files), ["widget.html", "bridge.json", "states.json"]);
        let note = bridge_json(&files)["note"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(note.contains("screenshot failed: detached frame"), "{note}");
    }

    /// WR-08 (130-18): a failed bridge read still yields a bridge.json that
    /// holds the error, beside the other files.
    #[test]
    fn visual_evidence_bridge_error_still_writes_bridge_json() {
        let parts = EvidenceParts {
            bridge: Err(anyhow!("automation API gone")),
            ..good_parts()
        };
        let files = evidence_files(parts).expect("partial evidence is not an error");
        assert_eq!(
            names(&files),
            ["widget.png", "widget.html", "bridge.json", "states.json"]
        );
        let bridge = bridge_json(&files);
        assert_eq!(bridge["entries"], serde_json::json!([]), "{bridge}");
        assert!(
            bridge["error"]
                .as_str()
                .is_some_and(|e| e.contains("automation API gone")),
            "{bridge}"
        );
    }

    /// WR-08 (130-18): capture fails only when no part could be read, and the
    /// error names each failure.
    #[test]
    fn visual_evidence_nothing_captured_is_error() {
        let parts = EvidenceParts {
            png: Err(anyhow!("no screenshot")),
            png_note: None,
            html: Err(anyhow!("no dom")),
            bridge: Err(anyhow!("no bridge")),
            states: Err(anyhow!("no states")),
        };
        let err = evidence_files(parts).unwrap_err().to_string();
        for part in ["no screenshot", "no dom", "no bridge", "no states"] {
            assert!(err.contains(part), "{part} missing from: {err}");
        }
    }

    /// WR-04 (130-18): an `open` whose `ready` matched several elements still
    /// leaves a widget document, so the failing step gets its evidence.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_failed_open_still_has_frame() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.timeout = Duration::from_millis(1500);
        d.open_host(&stub_host(CARDS_WIDGET, 0)).await.unwrap();
        let ready = "[data-testid=\"card\"]";
        let err = d
            .open("show", &serde_json::json!({}), ready)
            .await
            .unwrap_err();
        let sel = err
            .downcast_ref::<SelectorError>()
            .expect("a SelectorError");
        assert_eq!(sel.kind, SelectorErrorKind::Ambiguous(3), "{err}");
        assert!(
            d.has_frame().await.unwrap(),
            "a failed open left a widget document"
        );
        let dir = tempfile::tempdir().unwrap();
        d.capture_evidence(dir.path(), Some(ready), 0)
            .await
            .unwrap();
        let html = std::fs::read_to_string(dir.path().join("widget.html")).unwrap();
        assert!(html.contains("data-testid=\"card\""), "{html}");
        d.close().await.unwrap();
    }

    /// After a failed call: the current widget is still live, its evidence is
    /// capturable, and a count on it returns at once with the 10 s timeout.
    async fn assert_widget_usable(d: &mut ChromeUiDriver, case: &str) {
        assert!(
            d.has_frame().await.unwrap(),
            "after a failed {case}, has_frame() is false: the failed call left the widget marked stale"
        );
        let dir = tempfile::tempdir().unwrap();
        d.capture_evidence(dir.path(), None, 0)
            .await
            .unwrap_or_else(|e| panic!("after a failed {case}, evidence capture failed: {e:#}"));
        let html = std::fs::read_to_string(dir.path().join("widget.html"))
            .unwrap_or_else(|e| panic!("after a failed {case}, no widget.html: {e}"));
        assert!(
            html.contains("data-testid=\"card\""),
            "after a failed {case}, widget.html lacks the cards: {html}"
        );
        d.timeout = Duration::from_secs(10);
        let started = std::time::Instant::now();
        let n = d.count("[data-testid=\"card\"]").await.unwrap();
        let took = started.elapsed();
        d.timeout = Duration::from_millis(1500);
        assert_eq!(n, 3, "after a failed {case}, count saw {n} cards");
        assert!(
            took < Duration::from_secs(3),
            "after a failed {case}, count took {took:?}: it waited for a live widget"
        );
    }

    /// Review-2 WR-01 (130-21): a host call or open that fails before the
    /// host reports the run finished (unknown tool, run button that stays
    /// disabled, a run that never finishes) leaves the current widget usable.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chrome_driver_failed_host_call_keeps_widget() {
        let Some(mut d) = launch_for_tests().await else {
            return;
        };
        d.timeout = Duration::from_millis(1500);
        d.open_host(&stub_host(CARDS_WIDGET, 0)).await.unwrap();
        let ready = "[data-testid=\"shortlist\"]";
        let no_args = serde_json::json!({});
        d.open("show", &no_args, ready).await.unwrap();
        for (tool, fragment) in [
            ("no-such-tool", "not found"),
            ("locked", "still disabled"),
            ("hang", "did not finish running the tool"),
        ] {
            let err = d.host_call(tool, &no_args).await.unwrap_err();
            assert!(
                format!("{err:#}").contains(fragment),
                "host_call({tool}) failed with an unexpected error: {err:#}"
            );
            assert_widget_usable(&mut d, &format!("host_call({tool})")).await;
        }
        let err = d.open("no-such-tool", &no_args, ready).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("not found"),
            "open(no-such-tool) failed with an unexpected error: {err:#}"
        );
        assert_widget_usable(&mut d, "open(no-such-tool)").await;
        d.close().await.unwrap();
    }
}
