//! Real-browser proofs of the mcp-preview fidelity fixes (Phase 130, plan 08;
//! D-11, D-12, D-20).
//!
//! Plans 130-02 and 130-05 fixed six host-fidelity gaps in mcp-preview and
//! pinned them with asset-string tests. These tests prove each fix end to end:
//! the real preview host, bound in-process with the widget iframe sandboxed,
//! a real Chrome driven through CDP input events, and the shortlist fixture
//! as the MCP server under test.
//!
//! Every test starts its OWN fixture on a free port through [`harness`], so no
//! saved state or call recorder is shared between tests (130-04 contract).
//! Each test asserts on server-side records or on JSON-equal ids, never on
//! display labels, and the bridge assertions check their traffic counts before
//! they pair anything, so an empty log cannot pass.
//!
//! Chrome gating (130-06): when Chrome cannot be launched a test prints
//! `SKIP: no Chrome` and returns, unless `CI` or `PMCP_VISUAL_REQUIRE_CHROME`
//! is set, in which case it fails. Run with `--test-threads=1`.
//!
//! `host_page_protocol_tab_renders_server_strings_inert` (130-14, CR-02) points
//! the preview at an in-test HOSTILE server ([`start_hostile_server`]) whose
//! resource mimeType carries an `<img onerror>` payload, and proves the Protocol
//! tab shows it as literal text without running it, with a positive control.
//! `host_page_renders_server_strings_inert` does the same for every other host
//! sink (tool list, resource picker, widget error, network and event logs).
//! `host_tool_result_notification_carries_is_error` (130-16, WR-07) proves a
//! host-run `isError` result reaches the widget flagged, read from the bridge log.
//! `host_page_oauth_login_refuses_non_web_endpoint` (130-20, review-2 CR-01) feeds
//! a `javascript:` authorization endpoint through `/api/config` and proves sign-in
//! never hands a non-http(s) endpoint to `window.open`, with http(s) controls.

// Why: the fixture module is shared with the visual_shortlist example and the
// other visual tests, and each mount site uses a different subset of its items.
#[allow(dead_code)]
#[path = "../examples/fixtures/visual/fixture_server.rs"]
mod fixture_server;

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fixture_server::{start_fixture, FailMode, Fixture, SAVE_FAILURE_TEXT};
use mcp_preview::{
    OAuthPreviewConfig, PreviewConfig, PreviewMode, PreviewServer, SyntheticEntry, TextDirection,
};
use mcp_tester::visual::{launch_for_tests, ChromeUiDriver};
use mcp_tester::visual_core::{
    BridgeLogSlice, EntryKind, HostEnvironment, LogEntry, SelectorError, SelectorErrorKind,
    SyntheticDelivery, SyntheticOpen, UiDriver, WidgetSource,
};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::server::ServerBuilder;
use pmcp::types::{Content, ListResourcesResult, ReadResourceResult, ResourceInfo, ToolInfo};
use pmcp::{RequestHandlerExtra, ResourceHandler, ToolHandler};
use serde_json::{json, Value};

/// Save delay for most tests: long enough to observe the `saving` state.
const SAVE_DELAY_MS: u64 = 250;

/// The widget is ready once the shortlist root has rendered its cards.
const SHORTLIST_READY: &str = r#"[data-testid="shortlist"][data-rendered]"#;

/// The `window.openai` probe button and its status (outside the shortlist root).
const PROBE: &str = r#"[data-testid="openai-probe"]"#;
const PROBE_STATUS: &str = r#"[data-testid="openai-status"]"#;

/// How long a polled host or widget value may take to appear.
const POLL_TIMEOUT: Duration = Duration::from_secs(5);

fn toggle(n: usize) -> String {
    format!(r#"[data-testid="card"]:nth-of-type({n}) [data-testid="save-toggle"]"#)
}

fn card_status(n: usize) -> String {
    format!(r#"[data-testid="card"]:nth-of-type({n}) [data-testid="card-status"]"#)
}

/// A fresh fixture, a preview host bound on `127.0.0.1:0` with the widget
/// sandboxed in `mode`, and a Chrome driver with that host page open.
///
/// `fail` is applied to the fixture before anything runs; `save_delay_ms` is
/// how long each save takes. Returns `None` (after printing SKIP) when Chrome
/// cannot be launched and is not required.
async fn harness(
    mode: PreviewMode,
    fail: FailMode,
    save_delay_ms: u64,
) -> Option<(Fixture, String, ChromeUiDriver)> {
    let fixture = start_fixture(0, save_delay_ms)
        .await
        .expect("start a fresh fixture");
    fixture.state.set_fail_mode(fail);
    let (preview_url, driver) = boot_preview(fixture.url.clone(), mode).await?;
    Some((fixture, preview_url, driver))
}

/// A preview host for `mcp_url`, bound on `127.0.0.1:0` with the widget
/// sandboxed in `mode`, and a Chrome driver with that host page open.
///
/// Returns `None` (after printing SKIP) when Chrome cannot be launched and is
/// not required.
async fn boot_preview(mcp_url: String, mode: PreviewMode) -> Option<(String, ChromeUiDriver)> {
    boot_preview_with(PreviewConfig {
        mcp_url,
        port: 0,
        mode,
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await
}

/// A preview host bound from `config` (which should name port 0), and a
/// Chrome driver with that host page open.
///
/// Returns `None` (after printing SKIP) when Chrome cannot be launched and is
/// not required.
async fn boot_preview_with(config: PreviewConfig) -> Option<(String, ChromeUiDriver)> {
    let (addr, serve) = PreviewServer::bind(config).await.expect("bind preview");
    tokio::spawn(async move {
        // The serve future ends only on a listener error, which the test
        // notices through a failing step.
        let _ = serve.await;
    });
    let preview_url = format!("http://{addr}/");
    let mut driver = launch_for_tests().await?;
    driver
        .open_host(&preview_url)
        .await
        .expect("open the preview host page");
    Some((preview_url, driver))
}

/// A markup payload that records `sink` in the HOST page's `window.__pmcpPwned`
/// if the string is ever parsed as HTML: the image fails to load and its
/// `onerror` handler runs.
fn payload(sink: &str) -> String {
    format!(r#"<img src=x onerror="(window.__pmcpPwned=window.__pmcpPwned||[]).push('{sink}')">"#)
}

/// The hostile widget document; the payloads that matter are in the metadata.
const HOSTILE_HTML: &str =
    "<!doctype html><html><head><title>hostile</title></head><body><p>hostile</p></body></html>";

/// `hostile_tool`: its description and its result carry payloads.
struct HostileTool;

#[async_trait]
impl ToolHandler for HostileTool {
    async fn handle(&self, _args: Value, _extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        Ok(json!({ "text": payload("tool-result") }))
    }

    fn metadata(&self) -> Option<ToolInfo> {
        Some(ToolInfo::new(
            "hostile_tool",
            Some(payload("tool-description")),
            json!({ "type": "object" }),
        ))
    }
}

/// Two UI resources; the first has a payload name and description, and every
/// read returns a mimeType that still contains `html` but carries a payload.
struct HostileResources;

#[async_trait]
impl ResourceHandler for HostileResources {
    async fn read(
        &self,
        uri: &str,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<ReadResourceResult> {
        Ok(ReadResourceResult::new(vec![Content::resource_with_text(
            uri,
            HOSTILE_HTML,
            format!("text/html{}", payload("mime")),
        )]))
    }

    async fn list(
        &self,
        _cursor: Option<String>,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<ListResourcesResult> {
        let mime = "text/html;profile=mcp-app";
        Ok(ListResourcesResult::new(vec![
            ResourceInfo::new("ui://app/hostile", payload("resource-name"))
                .with_description(payload("resource-description"))
                .with_mime_type(mime),
            ResourceInfo::new("ui://app/second", "second").with_mime_type(mime),
        ]))
    }
}

/// Start the hostile MCP server on `127.0.0.1:0` and return its base URL.
async fn start_hostile_server() -> anyhow::Result<String> {
    let server = ServerBuilder::new()
        .name("hostile-fixture")
        .version("0.1.0")
        .tool("hostile_tool", HostileTool)
        .resources(HostileResources)
        .build()
        .map_err(|e| anyhow::anyhow!("build hostile server: {e}"))?;
    let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0);
    let config = StreamableHttpServerConfig {
        session_id_generator: None,
        enable_json_response: true,
        ..Default::default()
    };
    let http = StreamableHttpServer::with_config_concurrent(addr, Arc::new(server), config);
    let (bound, handle) = http
        .start()
        .await
        .map_err(|e| anyhow::anyhow!("start hostile server: {e}"))?;
    tokio::spawn(handle);
    Ok(format!("http://127.0.0.1:{}", bound.port()))
}

/// The JSON of the host page's `window.__pmcpPwned` (the fired sinks).
async fn pwned(driver: &ChromeUiDriver) -> String {
    driver
        .host_eval("JSON.stringify(window.__pmcpPwned || [])")
        .await
        .expect("read __pmcpPwned")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The host element `id`'s textContent.
async fn host_text(driver: &ChromeUiDriver, id: &str) -> String {
    driver
        .host_eval(&format!(
            "(document.getElementById({}) || {{}}).textContent || ''",
            json!(id)
        ))
        .await
        .expect("read host text")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Positive control: the same payload written through innerHTML by the test
/// DOES fire, so an empty `__pmcpPwned` means "nothing fired", not "the
/// detector is blind".
async fn assert_detector_sees_control(driver: &ChromeUiDriver) {
    let js = format!(
        "(() => {{ const d = document.createElement('div'); d.innerHTML = {}; \
         document.body.appendChild(d); return true; }})()",
        json!(payload("control"))
    );
    driver.host_eval(&js).await.expect("inject the control");
    let fired = wait_host(driver, "JSON.stringify(window.__pmcpPwned || [])", |v| {
        v.as_str().unwrap_or_default().contains("control")
    })
    .await;
    assert!(
        fired.as_str().unwrap_or_default().contains("control"),
        "positive control: the detector must see a payload written through innerHTML: {fired}"
    );
}

/// Render the shortlist widget (a new widget document and epoch).
async fn open_shortlist(driver: &mut ChromeUiDriver) {
    driver
        .open("show_shortlist", &json!({}), SHORTLIST_READY)
        .await
        .expect("open the shortlist widget");
}

/// Evaluate `js` in the host page until `done` accepts the value.
async fn wait_host(driver: &ChromeUiDriver, js: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let value = driver.host_eval(js).await.expect("host_eval");
        if done(&value) || Instant::now() >= deadline {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The widget text at `css` once `done` accepts it (or the last text read).
async fn wait_text(driver: &mut ChromeUiDriver, css: &str, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let text = driver.text(css).await.expect("read widget text");
        if done(&text) || Instant::now() >= deadline {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn is_widget_request(e: &LogEntry, method: &str) -> bool {
    e.incoming && e.kind == EntryKind::Request && e.method.as_deref() == Some(method)
}

fn is_host_response(e: &LogEntry) -> bool {
    !e.incoming && e.kind == EntryKind::Response
}

/// The first widget request with `method` in `slice`.
fn first_request<'a>(slice: &'a BridgeLogSlice, method: &str) -> &'a LogEntry {
    slice
        .entries
        .iter()
        .find(|e| is_widget_request(e, method))
        .unwrap_or_else(|| panic!("no widget {method} request in the log: {slice:?}"))
}

/// The host responses answering `request` (same epoch, JSON-equal id).
fn responses_to<'a>(slice: &'a BridgeLogSlice, request: &LogEntry) -> Vec<&'a LogEntry> {
    slice
        .entries
        .iter()
        .filter(|e| is_host_response(e) && e.epoch == request.epoch && e.id == request.id)
        .collect()
}

/// Check the bridge log's answered widget requests (gap 4).
///
/// FIRST the counts: at least `min_requests` widget `tools/call` requests and
/// at least `min_requests` host responses, so an empty or broken log fails
/// here. THEN every entry must carry a positive `seq` (strictly increasing), a
/// positive `t` and an epoch of at least 1. ONLY THEN the pairing: in `seq`
/// order, each host response answers the oldest open widget request with a
/// JSON-equal id in the same epoch (FIFO), a response with no open request is
/// an error, and every `tools/call` request must end with exactly one response.
fn assert_answered_pairs(slice: &BridgeLogSlice, min_requests: usize) -> Result<(), String> {
    let calls = slice
        .entries
        .iter()
        .filter(|e| is_widget_request(e, "tools/call"))
        .count();
    let responses = slice.entries.iter().filter(|e| is_host_response(e)).count();
    if calls < min_requests || responses < min_requests {
        return Err(format!(
            "expected at least {min_requests} widget tools/call requests and {min_requests} host \
             responses, found {calls} and {responses}"
        ));
    }
    check_entry_fields(slice)?;
    let mut open: HashMap<(u64, String), VecDeque<&LogEntry>> = HashMap::new();
    for entry in &slice.entries {
        let Some(id) = entry.id.as_ref() else {
            continue;
        };
        let key = (entry.epoch, id.to_string());
        if entry.incoming && entry.kind == EntryKind::Request {
            open.entry(key).or_default().push_back(entry);
        } else if is_host_response(entry) {
            let answered = open.get_mut(&key).and_then(VecDeque::pop_front);
            if answered.is_none() {
                return Err(format!(
                    "host response seq {} (epoch {}, id {id}) answers no open widget request",
                    entry.seq, entry.epoch
                ));
            }
        }
    }
    let unanswered: Vec<String> = open
        .values()
        .flatten()
        .filter(|e| e.method.as_deref() == Some("tools/call"))
        .map(|e| format!("seq {} id {:?}", e.seq, e.id))
        .collect();
    if unanswered.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unanswered widget tools/call requests: {unanswered:?}"
        ))
    }
}

/// Every entry carries a positive, strictly increasing seq, a positive t and an epoch.
fn check_entry_fields(slice: &BridgeLogSlice) -> Result<(), String> {
    let mut last_seq = 0;
    for e in &slice.entries {
        if e.seq <= last_seq || e.t == 0 || e.epoch == 0 {
            return Err(format!(
                "entry has a bad seq/t/epoch (previous seq {last_seq}): {e:?}"
            ));
        }
        last_seq = e.seq;
    }
    Ok(())
}

/// Run `tool` from the host (the run button's path) with `args` as the editor
/// text, and wait for the host to finish handling the result.
async fn host_run_tool(driver: &ChromeUiDriver, tool: &str, args: &str) {
    let js = format!(
        "(async () => {{ const rt = window.previewRuntime; \
         const tool = rt.tools.find((t) => t.name === {}); \
         if (!tool) throw new Error('no such tool'); \
         rt.selectTool(tool); \
         document.getElementById('args-editor').value = {}; \
         await rt.executeTool(); return true; }})()",
        json!(tool),
        json!(args)
    );
    driver
        .host_eval(&js)
        .await
        .unwrap_or_else(|e| panic!("host-run {tool}: {e:#}"));
}

/// Wait until the host element `id`'s text contains `needle`, then return it.
async fn wait_host_text(driver: &ChromeUiDriver, id: &str, needle: &str) -> String {
    let js = format!(
        "(document.getElementById({}) || {{}}).textContent || ''",
        json!(id)
    );
    let value = wait_host(driver, &js, |v| {
        v.as_str().unwrap_or_default().contains(needle)
    })
    .await;
    value.as_str().unwrap_or_default().to_string()
}

/// A widget with no SDK of its own (the preview's wrapper injects the bridge)
/// that draws what the host delivers: one `article[data-testid="card"]` per
/// `structuredContent.items` entry of a tool result; `data-state="malformed"`
/// when a result has no such array; `data-input` and, before any result,
/// `data-state="loading"` on a tool input.
const SYNTH_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="list"></main>
<script>
  const root = document.querySelector('[data-testid="list"]');
  let gotResult = false;
  function onResult(p) {
    gotResult = true;
    const sc = p && typeof p === 'object' ? p.structuredContent : null;
    const items = sc && typeof sc === 'object' && Array.isArray(sc.items) ? sc.items : null;
    if (!items) {
      root.replaceChildren();
      root.setAttribute('data-state', 'malformed');
      root.setAttribute('data-rendered', '');
      return;
    }
    root.replaceChildren(...items.map((item) => {
      const card = document.createElement('article');
      card.setAttribute('data-testid', 'card');
      card.textContent = String(item);
      return card;
    }));
    root.setAttribute('data-state', 'ready');
    root.setAttribute('data-rendered', '');
  }
  window.addEventListener('message', (e) => {
    if (e.source !== window.parent) return;
    const m = e.data;
    if (!m || typeof m !== 'object') return;
    if (m.method === 'ui/notifications/tool-result' || m.method === 'ui/toolResult') {
      onResult(m.params);
    } else if (m.method === 'ui/notifications/tool-input' || m.method === 'ui/toolInput') {
      root.setAttribute('data-input', JSON.stringify(m.params));
      if (!gotResult) root.setAttribute('data-state', 'loading');
    }
  });
</script></body></html>"#;

/// The synthetic widget's ready selector once a result has been drawn.
const SYNTH_READY: &str = r#"[data-testid="list"][data-rendered]"#;

/// The synthetic widget's ready selector while it waits for a result.
const SYNTH_LOADING: &str = r#"[data-testid="list"][data-state="loading"]"#;

/// A preview host with NO MCP server (a dead URL) serving `SYNTH_WIDGET` from
/// a temporary `widgets_dir` as `ui://app/cards`, and a Chrome driver with the
/// host page open. The directory lives as long as the returned guard.
async fn synthetic_preview() -> Option<(tempfile::TempDir, ChromeUiDriver)> {
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("cards.html"), SYNTH_WIDGET).expect("write the widget");
    let (_url, driver) = boot_preview_with(PreviewConfig {
        mcp_url: "http://127.0.0.1:9/mcp".into(),
        port: 0,
        widgets_dir: Some(dir.path().to_path_buf()),
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await?;
    Some((dir, driver))
}

/// A synthetic open of `uri` with `arguments` and `delivery`.
fn synthetic(uri: &str, arguments: Value, delivery: SyntheticDelivery) -> SyntheticOpen {
    SyntheticOpen {
        source: WidgetSource::Uri(uri.to_string()),
        arguments,
        delivery,
    }
}

/// The params of every host-to-widget `method` notification logged after
/// `since` in the CURRENT widget document, read from the host's bridge log.
async fn host_notes(driver: &ChromeUiDriver, since: u64, method: &str) -> Vec<Value> {
    let notes = driver
        .host_eval(&format!(
            "(() => {{ const a = window.previewRuntime.automation; const ep = a.epoch(); \
             return a.since({since}).entries \
             .filter((e) => !e.incoming && e.epoch === ep && e.method === {}) \
             .map((e) => e.raw.params); }})()",
            json!(method)
        ))
        .await
        .expect("read the host's notifications");
    notes.as_array().cloned().unwrap_or_default()
}

/// A preview host with NO MCP server (a dead URL) serving the shipped fixture
/// widgets (`ui://app/probe` among them) from
/// `examples/fixtures/visual/widgets`, and a Chrome driver with the host page
/// open. Nothing is written.
async fn probe_preview() -> Option<ChromeUiDriver> {
    probe_preview_with(probe_config()).await
}

/// The preview configuration [`probe_preview`] boots: a dead MCP URL, port 0,
/// the shipped fixture widgets, sandboxed; everything else default.
fn probe_config() -> PreviewConfig {
    let widgets = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/fixtures/visual/widgets");
    PreviewConfig {
        mcp_url: "http://127.0.0.1:9/mcp".into(),
        port: 0,
        widgets_dir: Some(widgets),
        widget_sandbox: true,
        ..PreviewConfig::default()
    }
}

/// [`probe_preview`] booted from `config` instead of the default probe config.
async fn probe_preview_with(config: PreviewConfig) -> Option<ChromeUiDriver> {
    let (_url, driver) = boot_preview_with(config).await?;
    Some(driver)
}

/// The widget document generation.
async fn host_epoch(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval("window.previewRuntime.automation.epoch()")
        .await
        .expect("read the epoch")
}

/// A width-only environment.
fn width_env(width: u32) -> HostEnvironment {
    HostEnvironment {
        width: Some(width),
        ..HostEnvironment::default()
    }
}

/// The type of every entry in the host page's events log, in order.
async fn host_event_types(driver: &ChromeUiDriver) -> anyhow::Result<Vec<String>> {
    let types = driver
        .host_eval(
            "Array.from(document.querySelectorAll('#events-log .event-type'), (e) => e.textContent)",
        )
        .await?;
    Ok(types
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|t| t.as_str().unwrap_or_default().to_string())
        .collect())
}

/// The handshake-fallback tripwire every real-host-page test closes through
/// (G-130-R4-01). It reads the host events log, closes the driver before it
/// asserts anything (so a failing test never leaks Chrome), then fails if the
/// read failed or the host fell back on the 3 s handshake deadline even once.
/// A widget that trips it must be made to complete its handshake; no test
/// other than `handshake_timeout_still_delivers_and_logs` is exempt.
async fn close_checked(driver: ChromeUiDriver) {
    let types = host_event_types(&driver).await;
    driver.close().await.expect("close Chrome");
    let types = types.expect("read the host events log before closing");
    let timeouts = types.iter().filter(|t| *t == "handshakeTimeout").count();
    assert_eq!(
        timeouts, 0,
        "the host fell back on the handshake deadline {timeouts} time(s): a widget in this \
         test never finished its ui/initialize handshake: {types:?}"
    );
}

#[path = "visual_preview_fidelity/chatgpt_output.rs"]
mod chatgpt_output;
#[path = "visual_preview_fidelity/display_mode.rs"]
mod display_mode;
#[path = "visual_preview_fidelity/environment.rs"]
mod environment;
#[path = "visual_preview_fidelity/frame_lifecycle.rs"]
mod frame_lifecycle;
#[path = "visual_preview_fidelity/handshake.rs"]
mod handshake;
#[path = "visual_preview_fidelity/hostile.rs"]
mod hostile;
#[path = "visual_preview_fidelity/panel.rs"]
mod panel;
#[path = "visual_preview_fidelity/synthetic.rs"]
mod synthetic;
#[path = "visual_preview_fidelity/tool_data.rs"]
mod tool_data;
