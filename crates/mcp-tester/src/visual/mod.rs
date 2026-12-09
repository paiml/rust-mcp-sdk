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
//!   `since(seq)`, `epoch()`, `now()` and `lastSeq()`.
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
use chromiumoxide::{Browser, Page};
use serde_json::Value;
use tokio::task::JoinHandle;

use crate::visual_core::{
    BridgeLogSlice, SelectorError, SelectorErrorKind, TapPoint, UiDriver, UiFuture,
};

use self::browser::ProfileDir;
use self::frame::{
    click_at, eval_host, eval_in, host_center, mark_widgets_stale, wait_host, widget_context,
};

/// The state recorder installed in every document before its scripts run.
/// Replaced by `include_str!("recorder.js")` in Task 2 of plan 130-06.
const RECORDER_JS: &str = "";

/// How long `open` and `host_call` wait for the host and the widget.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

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
    timeout: Duration,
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
            timeout: DEFAULT_TIMEOUT,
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

    /// Open the host page at `url` in a new page, closing the previous one.
    /// The state recorder is installed before any document loads.
    pub async fn open_host(&mut self, url: &str) -> anyhow::Result<()> {
        if let Some(old) = self.page.take() {
            old.close().await?;
        }
        self.ready_css = None;
        let page = self.browser()?.new_page("about:blank").await?;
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

    async fn open_inner(&mut self, tool: &str, args: &Value, ready: &str) -> anyhow::Result<()> {
        let page = self.page()?;
        mark_widgets_stale(&page).await;
        self.run_host_tool(&page, tool, args).await?;
        widget_context(&page, ready, self.timeout).await?;
        self.ready_css = Some(ready.to_string());
        Ok(())
    }

    async fn count_inner(&self, css: &str) -> anyhow::Result<usize> {
        let page = self.page()?;
        let ready = self
            .ready_css
            .as_deref()
            .ok_or_else(|| anyhow!("no widget is open"))?;
        let ctx = widget_context(&page, ready, self.timeout).await?;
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

fn not_yet<T>(method: &str) -> anyhow::Result<T> {
    Err(anyhow!(
        "ChromeUiDriver::{method} is implemented in Task 2 of plan 130-06"
    ))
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

    fn tap<'a>(&'a mut self, _css: &'a str) -> UiFuture<'a, TapPoint> {
        Box::pin(async { not_yet("tap") })
    }

    fn states<'a>(&'a mut self, _css: &'a str, _attr: &'a str) -> UiFuture<'a, Vec<Value>> {
        Box::pin(async { not_yet("states") })
    }

    fn attr<'a>(&'a mut self, _css: &'a str, _attr: &'a str) -> UiFuture<'a, Value> {
        Box::pin(async { not_yet("attr") })
    }

    fn text<'a>(&'a mut self, _css: &'a str) -> UiFuture<'a, String> {
        Box::pin(async { not_yet("text") })
    }

    fn bridge_log(&mut self, _since_seq: u64) -> UiFuture<'_, BridgeLogSlice> {
        Box::pin(async { not_yet("bridge_log") })
    }

    fn host_call<'a>(&'a mut self, _tool: &'a str, _arguments: &'a Value) -> UiFuture<'a, ()> {
        Box::pin(async { not_yet("host_call") })
    }

    fn has_frame(&mut self) -> UiFuture<'_, bool> {
        let open = self.ready_css.is_some();
        Box::pin(async move { Ok(open) })
    }

    fn begin_step(&mut self) -> UiFuture<'_, u64> {
        Box::pin(async { not_yet("begin_step") })
    }

    fn capture_evidence<'a>(
        &'a mut self,
        _dir: &'a Path,
        _target_css: Option<&'a str>,
        _since_seq: u64,
    ) -> UiFuture<'a, Vec<PathBuf>> {
        Box::pin(async { not_yet("capture_evidence") })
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
    /// item appears after `delay_ms`; selecting it enables the run button,
    /// which loads `widget` into a sandboxed `#widget-frame`.
    fn stub_host(widget: &str, delay_ms: u64) -> String {
        let widget_js = serde_json::to_string(widget).unwrap().replace("</", "<\\/");
        let html = format!(
            r#"<!doctype html><html><body>
<div id="tools"></div>
<textarea id="args-editor">{{}}</textarea>
<button id="execute-btn" disabled>Run</button>
<iframe id="widget-frame" style="width:600px;height:400px"></iframe>
<script>
let selected = null, epoch = 0;
window.previewRuntime = {{ automation: Object.freeze({{
  since: (s) => ({{ entries: [], dropped: 0, next_seq: 1 }}),
  epoch: () => epoch, now: () => Date.now(), lastSeq: () => 0,
}}) }};
setTimeout(() => {{
  const item = document.createElement('div');
  item.className = 'tool-item'; item.dataset.name = 'show'; item.textContent = 'show';
  item.addEventListener('click', () => {{ selected = 'show'; document.getElementById('execute-btn').disabled = false; }});
  document.getElementById('tools').appendChild(item);
}}, {delay_ms});
document.getElementById('execute-btn').addEventListener('click', () => {{
  if (!selected) return;
  const f = document.getElementById('widget-frame');
  f.setAttribute('sandbox', 'allow-scripts');
  epoch += 1;
  f.srcdoc = {widget_js};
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
}
