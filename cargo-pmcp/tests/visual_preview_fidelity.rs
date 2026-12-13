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

/// D-11, gap 1: in `ChatGPT` mode with the widget sandboxed, the host's
/// `window.openai.callTool` reaches the MCP server and its result returns to
/// the widget; in standard mode the host injects no `window.openai`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn chatgpt_mode_call_tool_sandboxed() {
    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::ChatGpt, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    let sandbox = driver
        .host_eval("document.getElementById('widget-frame').getAttribute('sandbox')")
        .await
        .expect("read the frame's sandbox attribute");
    assert_eq!(
        sandbox,
        json!("allow-scripts"),
        "the widget must be sandboxed"
    );
    assert!(fixture.state.calls_to("save_episode").is_empty());

    let cursor = driver.begin_step().await.expect("begin step");
    driver.tap(PROBE).await.expect("tap the openai probe");
    let status = wait_text(&mut driver, PROBE_STATUS, |t| t == "probe ok").await;
    assert_eq!(status, "probe ok");

    let saves = fixture.state.calls_to("save_episode");
    assert_eq!(
        saves.len(),
        1,
        "exactly one save reached the server: {saves:?}"
    );
    assert_eq!(saves[0].args["id"], json!("ep-3"));

    // The call went through the host's stub (string id), and the host answered it.
    let log = driver.bridge_log(cursor).await.expect("bridge log");
    let request = first_request(&log, "tools/call");
    let id = request
        .id
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        id.starts_with("openai-"),
        "the stub's request id: {request:?}"
    );
    assert_eq!(responses_to(&log, request).len(), 1, "one answer: {log:?}");
    close_checked(driver).await;

    // Standard mode: no host-injected window.openai, and nothing is saved.
    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    driver.tap(PROBE).await.expect("tap the openai probe");
    let status = wait_text(&mut driver, PROBE_STATUS, |t| !t.is_empty()).await;
    assert_eq!(status, "no openai");
    assert!(fixture.state.calls_to("save_episode").is_empty());
    close_checked(driver).await;
}

/// Gap 4: the host logs its responses to widget requests, in the shared
/// schema, and each widget `tools/call` has exactly one answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn bridge_log_has_responses() {
    // The assertion cannot pass on an empty log: it fails on the count first.
    let empty =
        assert_answered_pairs(&BridgeLogSlice::default(), 2).expect_err("an empty log must fail");
    assert!(
        empty.contains("at least 2 widget tools/call requests"),
        "{empty}"
    );

    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    driver.tap(&toggle(1)).await.expect("tap toggle 1");
    driver.tap(&toggle(2)).await.expect("tap toggle 2");
    assert_eq!(fixture.state.calls_to("save_episode").len(), 2);

    let log = driver.bridge_log(0).await.expect("bridge log");
    assert_eq!(log.dropped, 0, "nothing evicted");
    assert_answered_pairs(&log, 2).expect("every widget tools/call answered once");
    close_checked(driver).await;
}

/// 130-05's `_destroyed` guard and per-bridge epoch: a reply that arrives after
/// the widget document was replaced is never delivered into the new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn reload_with_request_in_flight_not_delivered() {
    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, 8000).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    let cursor = driver.begin_step().await.expect("begin step");
    let err = driver
        .tap(&toggle(1))
        .await
        .expect_err("the tap cannot settle while the save takes 8 s");
    assert!(
        format!("{err:#}").contains("tools/call"),
        "the error names the pending tools/call: {err:#}"
    );
    let log = driver.bridge_log(cursor).await.expect("bridge log");
    let old = first_request(&log, "tools/call").clone();
    assert_eq!(
        fixture.state.calls_to("save_episode").len(),
        1,
        "save in flight"
    );

    // Reload: show_shortlist again creates a new srcdoc and a new epoch.
    open_shortlist(&mut driver).await;
    let new_epoch = driver
        .host_eval("window.previewRuntime.automation.epoch()")
        .await
        .expect("read the epoch")
        .as_u64()
        .expect("numeric epoch");
    assert!(
        new_epoch > old.epoch,
        "new epoch {new_epoch} after {}",
        old.epoch
    );

    // Wait out the late reply: the save finishes 8 s after the tap.
    tokio::time::sleep(Duration::from_secs(9)).await;
    let saved = fixture
        .state
        .episodes()
        .iter()
        .any(|e| e.id == "ep-1" && e.saved);
    assert!(
        saved,
        "the late reply really happened: the server saved ep-1"
    );

    let states = driver
        .states(&toggle(1), "data-state")
        .await
        .expect("toggle 1 states");
    assert!(
        !states.contains(&json!("saved")),
        "new document states: {states:?}"
    );
    let now = driver
        .attr(&toggle(1), "data-state")
        .await
        .expect("toggle 1 state");
    assert_eq!(now, json!("unsaved"));

    let full = driver.bridge_log(0).await.expect("bridge log");
    let new_requests_with_old_id = full
        .entries
        .iter()
        .filter(|e| {
            e.incoming && e.kind == EntryKind::Request && e.epoch == new_epoch && e.id == old.id
        })
        .count();
    let leaked: Vec<&LogEntry> = full
        .entries
        .iter()
        .filter(|e| is_host_response(e) && e.epoch == new_epoch && e.id == old.id)
        .collect();
    assert!(
        leaked.len() <= new_requests_with_old_id
            && leaked
                .iter()
                .all(|e| e.method.as_deref() != Some("tools/call")),
        "the old request's reply was logged under the new epoch: {leaked:?}"
    );
    close_checked(driver).await;
}

/// D-12, gap 5: after two model-context updates, the host keeps only the
/// latest, both in the automation API and in the Model Context panel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn model_context_panel_shows_latest() {
    let Some((_fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    driver.tap(&toggle(1)).await.expect("tap toggle 1");
    driver.tap(&toggle(2)).await.expect("tap toggle 2");

    let context = wait_host(
        &driver,
        "(() => { const c = window.previewRuntime.automation.modelContext(); \
         return c ? c.params : null; })()",
        |v| v.to_string().contains("(ep-2)"),
    )
    .await;
    let text = context["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("(ep-2)"), "the second update: {context}");
    assert!(
        !text.contains("(ep-1)"),
        "the first update is gone: {context}"
    );
    assert_eq!(
        context["structuredContent"]["lastSaved"]["id"],
        json!("ep-2")
    );

    let panel = driver
        .host_eval("document.getElementById('model-context-log').textContent")
        .await
        .expect("read the Model Context panel");
    let panel = panel.as_str().unwrap_or_default();
    assert!(panel.contains("Why Bridges Sing"), "panel: {panel}");
    assert!(
        !panel.contains("Lighthouse"),
        "panel keeps only the latest: {panel}"
    );
    close_checked(driver).await;
}

/// Gap 6: a widget request with a STRING id gets a response with the same id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn string_id_request_answered() {
    let Some((_fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    let cursor = driver.begin_step().await.expect("begin step");
    driver.tap(&toggle(1)).await.expect("tap toggle 1");
    let log = driver.bridge_log(cursor).await.expect("bridge log");
    let request = first_request(&log, "ui/update-model-context");
    let id = request.id.clone().expect("the request has an id");
    assert!(
        id.as_str().is_some_and(|s| s.starts_with("ctx-")),
        "a string id: {id}"
    );
    let answers = responses_to(&log, request);
    assert_eq!(answers.len(), 1, "exactly one answer: {log:?}");
    assert_eq!(answers[0].raw["id"], id, "the wire id is the same string");
    close_checked(driver).await;
}

/// Gap 7 / control A: on both error paths the widget shows the server's text,
/// and the bridge log records the matching response shape.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn control_a_error_text_reaches_widget() {
    for fail in [FailMode::ToolError, FailMode::IsErrorResult] {
        let Some((fixture, _url, mut driver)) =
            harness(PreviewMode::Standard, fail, SAVE_DELAY_MS).await
        else {
            return;
        };
        open_shortlist(&mut driver).await;
        let cursor = driver.begin_step().await.expect("begin step");
        driver.tap(&toggle(1)).await.expect("tap toggle 1");
        let status = wait_text(&mut driver, &card_status(1), |t| {
            t.contains(SAVE_FAILURE_TEXT)
        })
        .await;
        assert!(
            status.contains(SAVE_FAILURE_TEXT),
            "{fail:?}: status {status}"
        );
        assert_eq!(fixture.state.calls_to("save_episode").len(), 1, "{fail:?}");

        let log = driver.bridge_log(cursor).await.expect("bridge log");
        let request = first_request(&log, "tools/call");
        let answers = responses_to(&log, request);
        assert_eq!(answers.len(), 1, "{fail:?}: one answer: {log:?}");
        let raw = &answers[0].raw;
        match fail {
            FailMode::ToolError => assert!(
                raw.get("error").is_some() && raw.get("result").is_none(),
                "a JSON-RPC error response: {raw}"
            ),
            _ => assert_eq!(
                raw["result"]["isError"],
                json!(true),
                "an isError result: {raw}"
            ),
        }
        close_checked(driver).await;
    }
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

/// Gap 7 / VIS-06 (130-16, WR-07): when the HOST runs a tool itself (the run
/// button, a scenario's `ui_open` or `model_turn`) and the result carries
/// `isError: true`, the tool-result notification the host sends the widget
/// carries it too; an unflagged result's notification has no `isError` key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_tool_result_notification_carries_is_error() {
    let Some((fixture, _url, driver)) = harness(
        PreviewMode::Standard,
        FailMode::IsErrorResult,
        SAVE_DELAY_MS,
    )
    .await
    else {
        return;
    };
    let tools = wait_host(
        &driver,
        "(window.previewRuntime && window.previewRuntime.tools || []).length",
        |v| v.as_u64().unwrap_or(0) > 0,
    )
    .await;
    assert!(tools.as_u64().unwrap_or(0) > 0, "no tools loaded: {tools}");

    host_run_tool(&driver, "show_shortlist", "{}").await;
    host_run_tool(&driver, "save_episode", r#"{"id": "ep-1"}"#).await;

    let notes = driver
        .host_eval(
            "window.previewRuntime.automation.since(0).entries \
             .filter((e) => !e.incoming && e.method === 'ui/notifications/tool-result') \
             .map((e) => e.raw.params)",
        )
        .await
        .expect("read the host's tool-result notifications");
    let notes = notes.as_array().cloned().unwrap_or_default();
    assert!(
        notes.len() >= 2,
        "positive control: the bridge log must hold a tool-result notification for each \
         host run, found {}: {notes:?}",
        notes.len()
    );
    let first = &notes[0];
    let last = &notes[notes.len() - 1];
    assert_eq!(
        last["isError"],
        json!(true),
        "the host-run save_episode isError result reached the widget unflagged: {last}"
    );
    assert!(
        first.get("isError").is_none(),
        "an unflagged host-run result must carry no isError key: {first}"
    );
    let saves = fixture.state.calls_to("save_episode");
    assert_eq!(
        saves.len(),
        1,
        "exactly one save reached the server: {saves:?}"
    );
    close_checked(driver).await;
}

/// CR-02 (130-14, T-130-79): a hostile server's resource mimeType reaches the
/// Protocol tab as visible literal text and runs nothing in the host page, and
/// `pushProtocolResult` text is shown once, not double-escaped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_page_protocol_tab_renders_server_strings_inert() {
    let url = start_hostile_server()
        .await
        .expect("start the hostile server");
    let Some((_preview, driver)) = boot_preview(url, PreviewMode::Standard).await else {
        return;
    };
    let checks = wait_host(
        &driver,
        "document.getElementById('protocol-checks').textContent",
        |v| v.as_str().unwrap_or_default().contains("resources/read"),
    )
    .await;
    assert!(
        checks
            .as_str()
            .unwrap_or_default()
            .contains("resources/read"),
        "the resources/read check never rendered: {checks}"
    );
    // Give a parsed image time to fail and run its handler.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let fired = pwned(&driver).await;
    assert!(
        !fired.contains("\"mime\""),
        "__pmcpPwned names the mime sink: the Protocol tab parsed the server's mimeType as \
         markup: {fired}"
    );
    let tab = host_text(&driver, "protocol-checks").await;
    assert!(
        tab.contains("text/html<img src=x onerror="),
        "the mimeType payload is visible as literal text: {tab}"
    );

    driver
        .host_eval("previewRuntime.pushProtocolResult('csp <b>x</b>', false, 'blocked <i>y</i>')")
        .await
        .expect("push a protocol result");
    let tab = host_text(&driver, "protocol-checks").await;
    assert!(
        tab.contains("csp <b>x</b>") && tab.contains("blocked <i>y</i>"),
        "pushProtocolResult text is shown literally, not double-escaped: {tab}"
    );
    assert!(
        !tab.contains("&lt;"),
        "no escaped entities in the tab: {tab}"
    );

    assert_detector_sees_control(&driver).await;
    close_checked(driver).await;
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

/// CR-02 (130-14, T-130-79, T-130-80): every other host sink fed by the MCP
/// server or the widget renders its string as text. The hostile server's tool
/// description and resource name and description load as literal text; then
/// each sink is fed a payload directly through `previewRuntime`, and nothing
/// fires, every payload is visible in its panel, and an attribute-breaking URI
/// and a markup tool name round-trip exactly through `dataset`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_page_renders_server_strings_inert() {
    let url = start_hostile_server()
        .await
        .expect("start the hostile server");
    let Some((_preview, driver)) = boot_preview(url, PreviewMode::Standard).await else {
        return;
    };
    // Connect is done once the first resource's read has been validated; keep
    // the server-loaded panels as the page rendered them (the feed below
    // replaces them).
    let checks = wait_host_text(&driver, "protocol-checks", "resources/read").await;
    assert!(
        checks.contains("resources/read"),
        "the preview never loaded the hostile resource: {checks}"
    );
    let loaded_tools = host_text(&driver, "tool-list").await;
    let loaded_resources = host_text(&driver, "resource-list").await;

    let feed = r#"(() => {
        const p = (sink) => `<img src=x onerror="(window.__pmcpPwned=window.__pmcpPwned||[]).push('${sink}')">`;
        const rt = window.previewRuntime;
        rt.logNetwork('response', p('network-method'), { text: p('network-body') }, 5, true);
        rt.showWidgetError(p('widget-error'));
        rt.logEvent('authError', { error: p('auth-error') });
        rt.logEvent('authSuccess', { message: p('auth-success') });
        rt.logEvent('authExpired', { action: 'relogin', error: p('auth-expired') });
        rt.validateProtocol('resources/read [' + p('check-name') + ']', { [p('meta-key')]: 1 }, [p('expected-key')]);
        window.__injectedUri = 'ui://a" data-x="' + p('picker-uri');
        rt.uiResources = [
            { uri: window.__injectedUri, name: p('picker-name'), description: p('picker-desc') },
            { uri: 'ui://b', name: 'b' },
        ];
        rt.renderResourcePicker();
        window.__injectedName = p('tool-name');
        rt.tools = [{ name: window.__injectedName, description: p('tool-desc') }];
        rt.renderToolList();
        return true;
    })()"#;
    driver.host_eval(feed).await.expect("feed every sink");
    // Give any parsed image time to fail and run its handler.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let fired = pwned(&driver).await;
    assert_eq!(
        fired, "[]",
        "a host sink parsed a server- or widget-supplied string as markup"
    );

    for (text, panel, sink) in [
        (&loaded_tools, "tool-list", "tool-description"),
        (&loaded_resources, "resource-list", "resource-name"),
        (&loaded_resources, "resource-list", "resource-description"),
    ] {
        assert!(
            text.contains(&format!("push('{sink}')")) && text.contains("<img src=x onerror="),
            "the server's {sink} was not visible as literal text in #{panel}: {text}"
        );
    }

    for (panel, sinks) in [
        ("network-log", &["network-method", "network-body"][..]),
        ("widget-container", &["widget-error"][..]),
        (
            "events-log",
            &["auth-error", "auth-success", "auth-expired"][..],
        ),
        (
            "protocol-checks",
            &["check-name", "meta-key", "expected-key"][..],
        ),
        ("resource-list", &["picker-name", "picker-desc"][..]),
        ("tool-list", &["tool-name", "tool-desc"][..]),
    ] {
        let text = host_text(&driver, panel).await;
        for sink in sinks {
            assert!(
                text.contains(&format!("push('{sink}')")),
                "the {sink} payload is not visible as literal text in #{panel}: {text}"
            );
        }
    }

    let round_trip = driver
        .host_eval(
            "(() => { \
             const e = document.querySelector('#resource-list .resource-entry'); \
             const t = document.querySelector('#tool-list .tool-item'); \
             return { uri: e && e.dataset.uri === window.__injectedUri, \
                      name: t && t.dataset.name === window.__injectedName, \
                      injectedAttr: !!document.querySelector('[data-x]') }; })()",
        )
        .await
        .expect("read the dataset round trip");
    assert_eq!(
        round_trip,
        json!({ "uri": true, "name": true, "injectedAttr": false }),
        "the injected URI and tool name must round-trip exactly through dataset"
    );

    assert_detector_sees_control(&driver).await;
    close_checked(driver).await;
}

/// A `javascript:` authorization endpoint in the reviewer's attack shape: run in
/// a popup it records `oauth` in the opener's `window.__pmcpPwned`, and the
/// trailing `//` comments out any query appended after it.
const HOSTILE_AUTH_ENDPOINT: &str =
    "javascript:(window.opener.__pmcpPwned=window.opener.__pmcpPwned||[]).push('oauth')//";

/// Point sign-in at `endpoint`, run `startLogin`, and return what reached the
/// `window.open` recorder (installed by the caller).
async fn login_opens(driver: &ChromeUiDriver, endpoint: &str) -> Vec<String> {
    let js = format!(
        "(() => {{ window.__opened = []; \
         previewRuntime.oauth.setConfig({{ client_id: 'c', authorization_endpoint: {}, \
         scopes: ['openid'] }}); \
         return previewRuntime.oauth.startLogin().then(() => JSON.stringify(window.__opened)); }})()",
        json!(endpoint)
    );
    let opened = driver.host_eval(&js).await.expect("run startLogin");
    serde_json::from_str(opened.as_str().unwrap_or("null"))
        .unwrap_or_else(|e| panic!("the recorder returned no JSON list ({e}): {opened}"))
}

/// Review-2 CR-01 (130-20, T-130-92): an OAuth authorization endpoint a hostile
/// MCP server delivers through `/api/config` never reaches `window.open` unless
/// it is an absolute http(s) URL, and an accepted endpoint keeps its own query.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_page_oauth_login_refuses_non_web_endpoint() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start a fresh fixture");
    let config = PreviewConfig {
        mcp_url: fixture.url.clone(),
        port: 0,
        mode: PreviewMode::Standard,
        widget_sandbox: true,
        oauth_config: Some(OAuthPreviewConfig {
            client_id: "preview-client".to_string(),
            authorization_endpoint: HOSTILE_AUTH_ENDPOINT.to_string(),
            token_endpoint: "https://auth.invalid/token".to_string(),
            scopes: vec!["openid".to_string()],
        }),
        ..PreviewConfig::default()
    };
    let Some((preview_url, driver)) = boot_preview_with(config).await else {
        return;
    };

    // (b) The hostile value reached the page through /api/config.
    let delivered = wait_host(
        &driver,
        "previewRuntime.oauth.isConfigured \
         ? (previewRuntime.oauth.oauthConfig.authorization_endpoint || '') : ''",
        |v| v.as_str() == Some(HOSTILE_AUTH_ENDPOINT),
    )
    .await;
    assert_eq!(
        delivered.as_str(),
        Some(HOSTILE_AUTH_ENDPOINT),
        "the hostile authorization endpoint never reached the page through /api/config"
    );

    // (c) Record window.open instead of opening anything.
    driver
        .host_eval(
            "(() => { window.__opened = []; \
             window.open = (url) => { window.__opened.push(String(url)); return null; }; \
             return true; })()",
        )
        .await
        .expect("install the window.open recorder");

    // (d) Sign-in with the delivered hostile endpoint opens nothing.
    let opened = driver
        .host_eval("previewRuntime.oauth.startLogin().then(() => JSON.stringify(window.__opened))")
        .await
        .expect("run startLogin");
    assert_eq!(
        opened.as_str(),
        Some("[]"),
        "startLogin passed a non-http(s) authorization endpoint to window.open: {opened}"
    );
    let log = host_text(&driver, "events-log").await;
    assert!(
        log.contains("Refusing non-http(s) authorization endpoint"),
        "the refusal is reported in the events log: {log}"
    );

    // (e) Other non-web or non-absolute endpoints open nothing either.
    for endpoint in [
        "JAVASCRIPT:alert(1)//",
        " javascript:alert(1)//",
        "java\tscript:alert(1)//",
        "data:text/html,<script>alert(1)</script>",
        "file:///etc/passwd",
        "/relative/authorize",
        "not a url",
    ] {
        let opened = login_opens(&driver, endpoint).await;
        assert!(
            opened.is_empty(),
            "startLogin passed {endpoint:?} to window.open: {opened:?}"
        );
    }
    let log = host_text(&driver, "events-log").await;
    assert!(
        log.contains("Refusing authorization endpoint that is not an absolute URL"),
        "the non-URL refusal is reported in the events log: {log}"
    );

    // (f) Positive controls: the recorder sees accepted endpoints.
    let opened = login_opens(&driver, "https://login.example.test/authorize?tenant=t1").await;
    assert_eq!(
        opened.len(),
        1,
        "an https endpoint is opened once: {opened:?}"
    );
    let parts = driver
        .host_eval(&format!(
            "(() => {{ const u = new URL({}); const p = u.searchParams; \
             return {{ origin: u.origin, path: u.pathname, tenant: p.get('tenant'), \
             client_id: p.get('client_id'), response_type: p.get('response_type'), \
             method: p.get('code_challenge_method'), redirect_uri: p.get('redirect_uri'), \
             state: p.get('state') || '', challenge: p.get('code_challenge') || '' }}; }})()",
            json!(opened[0])
        ))
        .await
        .expect("parse the opened URL");
    assert_eq!(parts["origin"], "https://login.example.test", "{parts}");
    assert_eq!(parts["path"], "/authorize", "{parts}");
    assert_eq!(
        parts["tenant"], "t1",
        "the endpoint's own query is kept: {parts}"
    );
    assert_eq!(parts["client_id"], "c", "{parts}");
    assert_eq!(parts["response_type"], "code", "{parts}");
    assert_eq!(parts["method"], "S256", "{parts}");
    assert_eq!(
        parts["redirect_uri"],
        format!("{preview_url}api/auth/callback"),
        "{parts}"
    );
    assert!(
        !parts["state"].as_str().unwrap_or_default().is_empty()
            && !parts["challenge"].as_str().unwrap_or_default().is_empty(),
        "state and code_challenge are set: {parts}"
    );

    let opened = login_opens(&driver, "http://127.0.0.1:9/authorize").await;
    assert_eq!(
        opened.len(),
        1,
        "a loopback http endpoint is opened once: {opened:?}"
    );
    let origin = driver
        .host_eval(&format!("new URL({}).origin", json!(opened[0])))
        .await
        .expect("parse the loopback URL");
    assert_eq!(origin, "http://127.0.0.1:9");

    close_checked(driver).await;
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

/// G-130-R3-03 (130-23): with no MCP server at all, a synthetic result renders
/// a widget read from `widgets_dir` and reaches it as exactly one
/// `ui/notifications/tool-result`, whose params are built by the same rule as
/// a host-run result's (`_meta: {}`, `isError` only when set).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn synthetic_result_reaches_widget_without_server() {
    let Some((_dir, mut driver)) = synthetic_preview().await else {
        return;
    };
    let cursor = driver.begin_step().await.expect("begin step");
    let spec = synthetic(
        "ui://app/cards",
        json!({"q": "rust"}),
        SyntheticDelivery::Result(json!({"structuredContent": {"items": ["a", "b", "c"]}})),
    );
    driver
        .open_synthetic(&spec, SYNTH_READY)
        .await
        .expect("render the synthetic result");
    let cards = driver
        .count(r#"[data-testid="card"]"#)
        .await
        .expect("count cards");
    assert_eq!(cards, 3, "the widget drew the delivered items");

    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert_eq!(results.len(), 1, "exactly one tool result: {results:?}");
    assert_eq!(
        results[0],
        json!({"structuredContent": {"items": ["a", "b", "c"]}, "_meta": {}}),
        "the params follow the host-run rule"
    );
    let inputs = host_notes(&driver, cursor, "ui/notifications/tool-input").await;
    assert_eq!(inputs, vec![json!({"q": "rust"})], "the tool input");

    let cursor = driver.begin_step().await.expect("begin step");
    let spec = synthetic(
        "ui://app/cards",
        json!({}),
        SyntheticDelivery::Result(json!({
            "structuredContent": {"items": []},
            "isError": true,
            "content": [{"type": "text", "text": "boom"}]
        })),
    );
    driver
        .open_synthetic(&spec, SYNTH_READY)
        .await
        .expect("render the synthetic error result");
    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert_eq!(results.len(), 1, "exactly one tool result: {results:?}");
    assert_eq!(
        results[0],
        json!({
            "structuredContent": {"items": []},
            "content": [{"type": "text", "text": "boom"}],
            "_meta": {},
            "isError": true
        }),
        "an error result is flagged like a host-run one"
    );
    close_checked(driver).await;
}

/// G-130-R3-03 (130-23): a malformed result is delivered byte for byte as the
/// tool-result params.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn synthetic_malformed_result_is_delivered_verbatim() {
    let Some((_dir, mut driver)) = synthetic_preview().await else {
        return;
    };
    let raw = json!({"structuredContent": "not-an-object", "extra": [1, 2]});
    let cursor = driver.begin_step().await.expect("begin step");
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/cards",
                json!({}),
                SyntheticDelivery::Malformed(raw.clone()),
            ),
            SYNTH_READY,
        )
        .await
        .expect("render the malformed result");
    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert_eq!(results.len(), 1, "exactly one tool result: {results:?}");
    assert_eq!(results[0], raw, "the malformed value is sent verbatim");
    let state = driver
        .attr(r#"[data-testid="list"]"#, "data-state")
        .await
        .expect("read data-state");
    assert_eq!(state, json!("malformed"));
    close_checked(driver).await;
}

/// G-130-R3-03 (130-23): a loading open delivers the tool input and no tool
/// result; an open of a widget that does not exist fails with a `NotFound`
/// selector error for its `ready`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn synthetic_loading_delivers_input_only() {
    let Some((_dir, mut driver)) = synthetic_preview().await else {
        return;
    };
    let cursor = driver.begin_step().await.expect("begin step");
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/cards",
                json!({"q": "slow"}),
                SyntheticDelivery::Loading,
            ),
            SYNTH_LOADING,
        )
        .await
        .expect("render the loading state");
    let inputs = host_notes(&driver, cursor, "ui/notifications/tool-input").await;
    assert_eq!(inputs, vec![json!({"q": "slow"})], "the tool input");
    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert!(
        results.is_empty(),
        "no tool result while loading: {results:?}"
    );

    let err = driver
        .open_synthetic(
            &synthetic("ui://app/nope", json!({}), SyntheticDelivery::Loading),
            SYNTH_LOADING,
        )
        .await
        .expect_err("a missing widget cannot match ready");
    let selector = err
        .downcast_ref::<SelectorError>()
        .unwrap_or_else(|| panic!("a selector error, got {err:#}"));
    assert_eq!(selector.kind, SelectorErrorKind::NotFound, "{err:#}");
    close_checked(driver).await;
}

/// The probe widget's root, and its ready selector: the probe reports its
/// width, direction, language, theme and locale as data attributes and sets
/// `data-rendered` once the bridge has handed it a theme.
const PROBE_ROOT: &str = r#"[data-testid="probe"]"#;
const PROBE_READY: &str = r#"[data-testid="probe"][data-rendered]"#;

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

/// Render the probe widget with an empty synthetic result.
async fn open_probe(driver: &mut ChromeUiDriver) {
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/probe",
                json!({}),
                SyntheticDelivery::Result(json!({"structuredContent": {}})),
            ),
            PROBE_READY,
        )
        .await
        .expect("open the probe widget");
}

/// The probe's `attr` once it equals `want` (or the last value read).
async fn wait_probe(driver: &mut ChromeUiDriver, attr: &str, want: &str) -> Value {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let value = driver
            .attr(PROBE_ROOT, attr)
            .await
            .expect("read a probe attribute");
        if value == json!(want) || Instant::now() >= deadline {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The host context of the CURRENT widget document's `ui/initialize` answer,
/// read from the host's bridge log (`null` when there is none).
async fn init_host_context(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const hits = a.since(0).entries.filter((e) => !e.incoming && e.epoch === ep \
             && e.raw && e.raw.result && e.raw.result.hostContext); \
             return hits.length ? hits[hits.length - 1].raw.result.hostContext : null; })()",
        )
        .await
        .expect("read the initialize host context")
}

/// The `containerDimensions` of every host-to-widget message of the CURRENT
/// widget document whose params carry one (the host-context changes).
async fn sent_container_dimensions(driver: &ChromeUiDriver) -> Vec<Value> {
    let v = driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             return a.since(0).entries.filter((e) => !e.incoming && e.epoch === ep \
             && e.raw && e.raw.params && e.raw.params.containerDimensions) \
             .map((e) => e.raw.params.containerDimensions); })()",
        )
        .await
        .expect("read the host-context changes");
    v.as_array().cloned().unwrap_or_default()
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

/// G-130-R3-01 (130-25): a stated width sizes the widget frame the way a host
/// constrains its iframe, so the widget's own `innerWidth` is exactly that
/// width; the host context reports it as `containerDimensions`; and a live
/// change resizes the open widget without reloading it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_width_reaches_widget() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    driver
        .set_environment(&width_env(320))
        .await
        .expect("set a 320 px frame");
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "320").await,
        json!("320"),
        "the widget sees a 320 px frame"
    );
    let ctx = init_host_context(&driver).await;
    assert_eq!(
        ctx["containerDimensions"],
        json!({"width": 320}),
        "ui/initialize reports the width: {ctx:#}"
    );

    let epoch = host_epoch(&driver).await;
    driver
        .set_environment(&width_env(390))
        .await
        .expect("set a 390 px frame");
    assert_eq!(
        wait_probe(&mut driver, "data-width", "390").await,
        json!("390"),
        "the open widget is resized live"
    );
    let dims = sent_container_dimensions(&driver).await;
    assert!(
        dims.iter().any(|d| d["width"] == json!(390)),
        "a host-context change carries the new width: {dims:?}"
    );
    assert_eq!(host_epoch(&driver).await, epoch, "no reload");
    close_checked(driver).await;
}

/// G-130-R3-01 (130-25): with no environment set, the frame has no inline
/// size, the widget fills the container, and the host context has exactly the
/// keys it had at 8770ffde (no `containerDimensions`) and the document no `dir`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_default_leaves_frame_and_host_context_unchanged() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    open_probe(&mut driver).await;
    let style = driver
        .host_eval(
            "(() => { const f = document.getElementById('widget-frame'); \
             return [f.style.width, f.style.height]; })()",
        )
        .await
        .expect("read the frame style");
    assert_eq!(style, json!(["", ""]), "no inline frame size");
    let ctx = init_host_context(&driver).await;
    let mut keys: Vec<&str> = ctx
        .as_object()
        .unwrap_or_else(|| panic!("an initialize host context: {ctx:#}"))
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "displayMode",
            "locale",
            "styles",
            "theme",
            "toolInput",
            "toolOutput",
            "toolResponseMetadata"
        ],
        "the host context keys are unchanged: {ctx:#}"
    );
    assert!(sent_container_dimensions(&driver).await.is_empty());
    let width = driver
        .attr(PROBE_ROOT, "data-width")
        .await
        .expect("read data-width");
    let width: u32 = width
        .as_str()
        .and_then(|w| w.parse().ok())
        .unwrap_or_else(|| panic!("a numeric data-width, got {width}"));
    println!("unsized probe innerWidth: {width}");
    assert!(width > 320, "the widget fills the container: {width}");
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-dir")
            .await
            .expect("read data-dir"),
        json!(""),
        "no dir attribute by default"
    );
    close_checked(driver).await;
}

/// G-130-R3-02 (130-25): a theme and a direction reach the widget through the
/// channels a real host uses (the bridge's theme, the document's `dir`), and a
/// live direction change updates the open widget without reloading it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_dir_and_theme_reach_widget() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    driver
        .set_environment(&HostEnvironment {
            theme: Some(mcp_tester::scenario::Theme::Dark),
            dir: Some(mcp_tester::scenario::TextDirection::Rtl),
            ..HostEnvironment::default()
        })
        .await
        .expect("set dark and rtl");
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-theme", "dark").await,
        json!("dark")
    );
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl")
    );

    let epoch = host_epoch(&driver).await;
    driver
        .set_environment(&HostEnvironment {
            dir: Some(mcp_tester::scenario::TextDirection::Ltr),
            ..HostEnvironment::default()
        })
        .await
        .expect("set ltr");
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "ltr").await,
        json!("ltr"),
        "the open widget's direction changes live"
    );
    assert_eq!(host_epoch(&driver).await, epoch, "no reload");
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-theme")
            .await
            .expect("read data-theme"),
        json!("dark"),
        "an absent theme leaves the theme as it is"
    );
    close_checked(driver).await;
}

/// Choose `locale` in the host page's `#locale` control, as a person would,
/// once the page has loaded its config; answers the control's value.
async fn choose_locale(driver: &ChromeUiDriver, locale: &str) -> Value {
    driver
        .host_eval(&format!(
            "(async () => {{ await window.previewRuntime.initDone; \
             const s = document.getElementById('locale'); s.value = {}; \
             s.dispatchEvent(new Event('change')); return s.value; }})()",
            json!(locale)
        ))
        .await
        .expect("choose a locale")
}

/// G-130-R3-02 (130-25): an RTL locale implies `dir="rtl"` on the widget
/// document unless a direction is given explicitly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_rtl_locale_implies_rtl() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    assert_eq!(choose_locale(&driver, "he-IL").await, json!("he-IL"));
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl")
    );
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he-IL").await,
        json!("he-IL")
    );

    driver
        .set_environment(&HostEnvironment {
            dir: Some(mcp_tester::scenario::TextDirection::Ltr),
            ..HostEnvironment::default()
        })
        .await
        .expect("set ltr explicitly");
    assert_eq!(choose_locale(&driver, "he-IL").await, json!("he-IL"));
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he-IL").await,
        json!("he-IL")
    );
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-dir")
            .await
            .expect("read data-dir"),
        json!("ltr"),
        "an explicit direction wins over the locale"
    );
    close_checked(driver).await;
}

/// The value the host page's `#locale` control shows once the page has loaded
/// its config.
async fn locale_control(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(async () => { await window.previewRuntime.initDone; \
             return document.getElementById('locale').value; })()",
        )
        .await
        .expect("read the locale control")
}

/// G-130-R3-01/02 (130-26): a preview CONFIG (what `cargo pmcp preview --width
/// --dir` builds) sizes and orients the widget from the first load, through
/// `/api/config` and the same page code a scenario uses: the widget's
/// `innerWidth` is the width, its document is `dir="rtl"`, and `ui/initialize`
/// reports `containerDimensions`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_config_width_and_dir_reach_widget() {
    let Some(mut driver) = probe_preview_with(PreviewConfig {
        frame_width: Some(320),
        dir: Some(TextDirection::Rtl),
        ..probe_config()
    })
    .await
    else {
        return;
    };
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "320").await,
        json!("320"),
        "the widget sees a 320 px frame"
    );
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl"),
        "the widget document is right to left"
    );
    let ctx = init_host_context(&driver).await;
    assert_eq!(
        ctx["containerDimensions"]["width"],
        json!(320),
        "ui/initialize reports the width: {ctx:#}"
    );
    close_checked(driver).await;
}

/// G-130-R3-02 (130-26): a configured RTL locale (`--locale he`) implies rtl
/// and shows in the locale control even when the control has no option for
/// it; an explicit configured direction wins over the locale.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_config_rtl_locale_implies_rtl() {
    let Some(mut driver) = probe_preview_with(PreviewConfig {
        locale: "he".into(),
        ..probe_config()
    })
    .await
    else {
        return;
    };
    assert_eq!(
        locale_control(&driver).await,
        json!("he"),
        "the locale control shows the configured locale"
    );
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he").await,
        json!("he")
    );
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl"),
        "an RTL locale implies rtl"
    );
    close_checked(driver).await;

    let Some(mut driver) = probe_preview_with(PreviewConfig {
        locale: "he".into(),
        dir: Some(TextDirection::Ltr),
        ..probe_config()
    })
    .await
    else {
        return;
    };
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he").await,
        json!("he"),
        "positive control: the widget is loaded with the configured locale"
    );
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-dir")
            .await
            .expect("read data-dir"),
        json!("ltr"),
        "an explicit direction wins over the locale"
    );
    close_checked(driver).await;
}

/// Choose `value` in the host page's width selector (with `custom` set to
/// `custom` first when given), as a person would.
async fn choose_width(driver: &ChromeUiDriver, value: &str, custom: Option<u32>) {
    let custom = custom.map_or(String::new(), |w| {
        format!("document.getElementById('frame-width-custom').value = '{w}';")
    });
    driver
        .host_eval(&format!(
            "(async () => {{ await window.previewRuntime.initDone; {custom} \
             const s = document.getElementById('frame-width'); s.value = {}; \
             s.dispatchEvent(new Event('change')); return s.value; }})()",
            json!(value)
        ))
        .await
        .expect("choose a width");
}

/// The width selector's value, the custom input's visibility and value, and
/// the active direction buttons.
async fn controls_state(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const c = document.getElementById('frame-width-custom'); \
             return { width: document.getElementById('frame-width').value, \
             customHidden: c.hidden, custom: c.value, \
             active: Array.from(document.querySelectorAll('.dir-toggle button.active')) \
             .map((b) => b.dataset.dir) }; })()",
        )
        .await
        .expect("read the live controls")
}

/// G-130-R3-01/02 (130-26): the page's width selector and direction toggle
/// change the OPEN widget without reloading it, and a scenario's environment
/// shows in them. The 700 px preset is wider than the default preview area;
/// the frame keeps 700 and the area scrolls (the presets are provisional).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_width_and_dir_controls_update_widget_live() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    open_probe(&mut driver).await;
    let epoch = host_epoch(&driver).await;
    let start = controls_state(&driver).await;
    assert_eq!(start["width"], json!("full"), "{start}");
    assert_eq!(
        start["active"],
        json!([]),
        "no direction by default: {start}"
    );

    choose_width(&driver, "390", None).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "390").await,
        json!("390")
    );

    driver
        .host_eval("document.querySelector('.dir-toggle button[data-dir=\"rtl\"]').click()")
        .await
        .expect("click rtl");
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl")
    );
    assert_eq!(controls_state(&driver).await["active"], json!(["rtl"]));

    choose_width(&driver, "custom", Some(500)).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "500").await,
        json!("500")
    );
    let state = controls_state(&driver).await;
    assert_eq!(state["width"], json!("custom"), "{state}");
    assert_eq!(state["customHidden"], json!(false), "{state}");

    choose_width(&driver, "full", None).await;
    let style = wait_host(
        &driver,
        "document.getElementById('widget-frame').style.width",
        |v| v == &json!(""),
    )
    .await;
    assert_eq!(style, json!(""), "full clears the frame's inline width");

    // A scenario's environment shows in the controls.
    driver
        .set_environment(&width_env(700))
        .await
        .expect("set a 700 px frame");
    assert_eq!(
        wait_probe(&mut driver, "data-width", "700").await,
        json!("700"),
        "the frame keeps 700 px even where the preview area is narrower"
    );
    assert_eq!(controls_state(&driver).await["width"], json!("700"));
    driver
        .set_environment(&width_env(640))
        .await
        .expect("set a 640 px frame");
    let state = controls_state(&driver).await;
    assert_eq!(state["width"], json!("custom"), "{state}");
    assert_eq!(state["custom"], json!("640"), "{state}");

    assert_eq!(host_epoch(&driver).await, epoch, "no reload");
    close_checked(driver).await;
}

/// The episode widget's root, the stable hook every replay test reads.
const EPISODE_ROOT: &str = r#"[data-testid="episode"]"#;

/// A preview entry labelled `label` whose spec is `open`'s host spec, built
/// the way `cargo pmcp preview --scenarios` builds one.
fn entry(label: &str, open: &SyntheticOpen) -> SyntheticEntry {
    SyntheticEntry {
        label: label.to_string(),
        spec: open.host_spec(),
    }
}

/// A preview with NO MCP server (a dead URL), the shipped fixture widgets and
/// `entries` in its synthetic selector, and a Chrome driver with the host page
/// open. The driver opens the episode widget in its loading state first, so
/// it has a widget document to follow when the PAGE reloads the widget.
async fn replay_preview(entries: Vec<SyntheticEntry>) -> Option<ChromeUiDriver> {
    replay_preview_with(PreviewConfig {
        synthetic: entries,
        ..probe_config()
    })
    .await
}

/// [`replay_preview`] booted from `config`.
async fn replay_preview_with(config: PreviewConfig) -> Option<ChromeUiDriver> {
    let mut driver = probe_preview_with(config).await?;
    driver
        .open_synthetic(
            &synthetic("ui://app/episode", json!({}), SyntheticDelivery::Loading),
            r#"[data-testid="episode"][data-state="loading"][data-input]"#,
        )
        .await
        .expect("open the episode widget");
    Some(driver)
}

/// The synthetic panel as the page shows it once its config is loaded: the
/// panel's `hidden`, and each option's text and value.
async fn synthetic_panel(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(async () => { await window.previewRuntime.initDone; \
             const s = document.getElementById('synthetic-select'); \
             const panel = s ? s.closest('.synthetic-panel') : null; \
             return { present: !!s, hidden: panel ? panel.hidden : null, \
             display: panel ? getComputedStyle(panel).display : null, \
             options: s ? Array.from(s.options).map((o) => ({ text: o.textContent, value: o.value })) : [] }; })()",
        )
        .await
        .expect("read the synthetic panel")
}

/// Choose the entry labelled `label` in the page's selector and click Deliver,
/// as a person would; wait until the page has finished that delivery
/// (`hostCallsDone` moved past its value before the click).
async fn deliver_entry(driver: &ChromeUiDriver, label: &str) {
    let before = driver
        .host_eval(&format!(
            "(async () => {{ await window.previewRuntime.initDone; \
             const s = document.getElementById('synthetic-select'); \
             const o = Array.from(s.options).find((x) => x.textContent === {}); \
             if (!o) throw new Error('no such entry'); \
             const before = window.previewRuntime.automation.hostCallsDone(); \
             s.value = o.value; s.dispatchEvent(new Event('change')); \
             document.getElementById('synthetic-deliver').click(); return before; }})()",
            json!(label)
        ))
        .await
        .unwrap_or_else(|e| panic!("deliver {label}: {e:#}"));
    let before = before.as_u64().unwrap_or(0);
    let done = wait_host(
        driver,
        "window.previewRuntime.automation.hostCallsDone()",
        |v| v.as_u64().unwrap_or(0) > before,
    )
    .await;
    assert!(
        done.as_u64().unwrap_or(0) > before,
        "the delivery of {label} did not finish: hostCallsDone {done}, before {before}"
    );
}

/// The live widget's `attr` at `css` once it equals `want` (or the last value
/// read); a read that fails while the page swaps the document is retried.
async fn wait_widget_attr(driver: &mut ChromeUiDriver, css: &str, attr: &str, want: &str) -> Value {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let value = driver.attr(css, attr).await.unwrap_or(Value::Null);
        if value == json!(want) || Instant::now() >= deadline {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The live widget's text at `css` once it contains `needle` (or the last
/// text read); a read that fails while the page swaps the document is retried.
async fn wait_widget_text(driver: &mut ChromeUiDriver, css: &str, needle: &str) -> String {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let text = driver.text(css).await.unwrap_or_default();
        if text.contains(needle) || Instant::now() >= deadline {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// G-130-R3-03 (130-29): a preview given synthetic entries lists them by label
/// in `#synthetic-select`, and Deliver renders the chosen one through the CI
/// delivery path (`automation.renderSynthetic`): a malformed entry, then a
/// result entry, each reaching the episode widget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_synthetic_selector_delivers_chosen_entry() {
    let long_title = synthetic(
        "ui://app/episode",
        json!({}),
        SyntheticDelivery::Result(json!({"structuredContent": {"episode": {
            "title": "A long episode title that keeps its last words END-OF-LONG-TITLE",
            "show": "Rustacean Station",
            "matches": []
        }}})),
    );
    let malformed = synthetic(
        "ui://app/episode",
        json!({}),
        SyntheticDelivery::Malformed(json!({"structuredContent": "oops"})),
    );
    let Some(mut driver) = replay_preview(vec![
        entry("long title", &long_title),
        entry("malformed", &malformed),
    ])
    .await
    else {
        return;
    };
    let panel = synthetic_panel(&driver).await;
    assert_eq!(panel["present"], json!(true), "{panel}");
    assert_eq!(panel["hidden"], json!(false), "the panel is shown: {panel}");
    assert_ne!(panel["display"], json!("none"), "{panel}");
    let texts: Vec<Value> = panel["options"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|o| o["text"].clone())
        .collect();
    assert_eq!(
        texts,
        vec![json!("long title"), json!("malformed")],
        "one option per entry, labelled: {panel}"
    );

    deliver_entry(&driver, "malformed").await;
    assert_eq!(
        wait_widget_attr(&mut driver, EPISODE_ROOT, "data-state", "malformed").await,
        json!("malformed"),
        "the malformed entry reached the widget"
    );

    deliver_entry(&driver, "long title").await;
    let title =
        wait_widget_text(&mut driver, r#"[data-testid="title"]"#, "END-OF-LONG-TITLE").await;
    assert!(
        title.contains("END-OF-LONG-TITLE"),
        "the long-title entry reached the widget: {title:?}"
    );
    assert_eq!(
        wait_widget_attr(&mut driver, EPISODE_ROOT, "data-state", "ok").await,
        json!("ok")
    );
    close_checked(driver).await;
}

/// G-130-R3-03, T-130-111 (130-29): an entry label is scenario-file text and
/// reaches the host page only as text: a markup label shows literally in the
/// selector, and neither listing nor delivering it runs anything in the host
/// page (positive control: the detector sees a payload written as markup).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_synthetic_label_rendered_as_text() {
    let label = payload("synthetic-label");
    let open = synthetic(
        "ui://app/episode",
        json!({}),
        SyntheticDelivery::Result(json!({"structuredContent": {"episode": null}})),
    );
    let Some(mut driver) = replay_preview(vec![entry(&label, &open)]).await else {
        return;
    };
    let panel = synthetic_panel(&driver).await;
    assert_eq!(
        panel["options"][0]["text"],
        json!(label),
        "the label is literal option text: {panel}"
    );
    deliver_entry(&driver, &label).await;
    assert_eq!(
        wait_widget_attr(&mut driver, EPISODE_ROOT, "data-state", "empty").await,
        json!("empty"),
        "positive control: the hostile-labelled entry was delivered"
    );
    assert_eq!(pwned(&driver).await, "[]", "a label ran as markup");
    assert_detector_sees_control(&driver).await;
    close_checked(driver).await;
}

/// The shipped episode-states scenario's entries, built as `cargo pmcp preview
/// --scenarios` builds them: `TestScenario::synthetic_opens` (the conversion
/// the CI runner uses), labelled by step name, each spec its host spec.
fn episode_state_entries() -> Vec<SyntheticEntry> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/fixtures/visual/episode-states.visual.yaml");
    let mut scenario =
        mcp_tester::scenario::TestScenario::from_yaml_file(&path).expect("parse episode-states");
    scenario
        .resolve_widget_paths(path.parent().expect("a parent dir"))
        .expect("resolve widget paths");
    scenario
        .synthetic_opens()
        .expect("the shared conversion")
        .iter()
        .map(|(label, open)| entry(label, open))
        .collect()
}

/// The host page's session start as the user sees it: the status text and
/// dot, the tool list's text, and the URIs of the listed resources.
async fn session_start(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(async () => { const rt = window.previewRuntime; await rt.initDone; \
             return { status: document.getElementById('status-text').textContent, \
             dot: document.getElementById('status-dot').className, \
             tools: document.getElementById('tool-list').textContent.trim(), \
             serverless: rt.serverless, \
             resources: (rt.uiResources || []).map((r) => r.uri) }; })()",
        )
        .await
        .expect("read the session start")
}

/// G-130-R3-03, T-130-112 (130-29): a preview with NO MCP server (an empty
/// URL, `cargo pmcp preview --widgets-dir --scenarios`) says so instead of
/// reporting a connection error, lists the disk widgets, and delivers the
/// shipped scenario's states, built through the shared conversion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_serverless_page_has_no_connection_error() {
    let entries = episode_state_entries();
    assert_eq!(entries.len(), 11, "the eleven episode states");
    let Some(mut driver) = replay_preview_with(PreviewConfig {
        mcp_url: String::new(),
        synthetic: entries,
        ..probe_config()
    })
    .await
    else {
        return;
    };
    let start = session_start(&driver).await;
    let status = start["status"].as_str().unwrap_or_default();
    assert!(status.contains("No MCP server"), "{start}");
    assert!(!status.contains("Error:"), "no error status: {start}");
    assert!(
        start["dot"]
            .as_str()
            .unwrap_or_default()
            .contains("connected")
            && !start["dot"]
                .as_str()
                .unwrap_or_default()
                .contains("disconnected"),
        "{start}"
    );
    let tools = start["tools"].as_str().unwrap_or_default();
    assert!(!tools.contains("Error"), "no error row: {start}");
    assert!(!tools.contains("Failed to connect"), "{start}");
    assert!(
        tools.contains("No MCP server"),
        "the tool list says why: {start}"
    );
    assert_eq!(start["serverless"], json!(true), "{start}");
    assert!(
        start["resources"]
            .as_array()
            .is_some_and(|r| r.contains(&json!("ui://app/episode"))),
        "the disk widgets are listed: {start}"
    );
    let panel = synthetic_panel(&driver).await;
    assert_eq!(
        panel["options"].as_array().map(Vec::len),
        Some(11),
        "{panel}"
    );

    deliver_entry(&driver, "7 open a right-to-left title").await;
    let title = wait_widget_text(&mut driver, r#"[data-testid="title"]"#, "פרק").await;
    assert!(title.contains("פרק"), "the RTL state rendered: {title:?}");

    deliver_entry(&driver, "10 open a failed tool result").await;
    assert_eq!(
        wait_widget_attr(&mut driver, EPISODE_ROOT, "data-state", "error").await,
        json!("error"),
        "the failed state rendered"
    );
    let status = wait_widget_text(
        &mut driver,
        r#"[data-testid="status"]"#,
        "Search backend unavailable",
    )
    .await;
    assert!(status.contains("Search backend unavailable"), "{status:?}");
    close_checked(driver).await;
}

/// G-130-R3-03 (130-29): with a server URL and no `--scenarios`, the session
/// start is what it was before this plan: a dead server's error reaches the
/// tool list, the status is the usual one, and the synthetic panel stays
/// hidden (positive control for the server-less branch).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_with_url_unchanged_session_start() {
    let Some(driver) = probe_preview().await else {
        return;
    };
    let start = session_start(&driver).await;
    let tools = start["tools"].as_str().unwrap_or_default();
    assert!(
        tools.starts_with("Error: "),
        "the connection error reaches the tool list as before: {start}"
    );
    let status = start["status"].as_str().unwrap_or_default();
    assert!(
        status.starts_with("Connected (0 tools, "),
        "the status line is the one this path always set: {start}"
    );
    assert!(!status.contains("No MCP server"), "{start}");
    assert_eq!(start["serverless"], json!(false), "{start}");
    let panel = synthetic_panel(&driver).await;
    assert_eq!(panel["hidden"], json!(true), "{panel}");
    assert_eq!(panel["display"], json!("none"), "{panel}");
    assert_eq!(panel["options"], json!([]), "{panel}");
    close_checked(driver).await;
}

// =============================================================================
// G-130-R4-01 (130-31): tool data only after the widget's handshake
// =============================================================================

/// The recording script every handshake widget carries: a classic body script
/// that writes, as space-separated tokens in `data-order` on the
/// `[data-testid="hs"]` root, the first time it sees each of three messages
/// from `window.parent`: `init-response` (a response whose `result` has a
/// `hostContext` key), `tool-input` and `tool-result`. The tool result also
/// sets `data-rendered`.
macro_rules! hs_recorder {
    () => {
        r#"<script>
  (function () {
    const root = document.querySelector('[data-testid="hs"]');
    const seen = new Set();
    function note(token) {
      if (seen.has(token)) return;
      seen.add(token);
      const prev = root.getAttribute('data-order');
      root.setAttribute('data-order', prev ? prev + ' ' + token : token);
    }
    window.addEventListener('message', (e) => {
      if (e.source !== window.parent) return;
      const m = e.data;
      if (!m || typeof m !== 'object') return;
      const isResponse = m.id !== undefined && m.id !== null && m.method === undefined;
      if (isResponse && m.result && typeof m.result === 'object' && 'hostContext' in m.result) {
        note('init-response');
      } else if (m.method === 'ui/notifications/tool-input') {
        note('tool-input');
      } else if (m.method === 'ui/notifications/tool-result') {
        note('tool-result');
        root.setAttribute('data-rendered', '');
      }
    });
  })();
</script>"#
    };
}

/// A handshake probe with no SDK of its own: the preview's wrapper App does
/// the handshake.
const HS_RAW_WIDGET: &str = concat!(
    "<!doctype html><html><body>\n<main data-testid=\"hs\"></main>\n",
    hs_recorder!(),
    "\n</body></html>"
);

/// The same probe with its own ext-apps App. The CDN import makes the wrapper
/// skip its App, and the import map redirects it to the bundled runtime.
const HS_OWN_APP_WIDGET: &str = concat!(
    "<!doctype html><html><body>\n<main data-testid=\"hs\"></main>\n",
    hs_recorder!(),
    r#"
<script type="module">
  import { App } from 'https://esm.sh/@modelcontextprotocol/ext-apps@1.7.5';
  const app = new App({ name: 'hs', version: '1.0.0' });
  app.ontoolresult = () => {};
  await app.connect();
</script>
</body></html>"#
);

/// A probe that never handshakes: the text below makes the wrapper's own-App
/// detection skip its App, and the page has none.
const HS_NO_APP_WIDGET: &str = concat!(
    "<!doctype html><html><body>\n<!-- mentions _requestHandlers but runs no App -->\n",
    "<main data-testid=\"hs\"></main>\n",
    hs_recorder!(),
    "\n</body></html>"
);

/// The handshake probe's root and its ready selector (a tool result arrived).
const HS_ROOT: &str = r#"[data-testid="hs"]"#;
const HS_READY: &str = r#"[data-testid="hs"][data-rendered]"#;

/// The handshake steps, in the order the MCP Apps spec requires.
const HS_LABELS: [&str; 5] = [
    "initialize",
    "init-response",
    "initialized",
    "tool-input",
    "tool-result",
];

/// The (label, seq) of each handshake step present in the CURRENT widget
/// document's host bridge log, in [`HS_LABELS`] order. Only entries from the
/// document's own `preview/document-start` stamp onward count: a message the
/// previous document posted while it was being torn down is logged under the
/// new epoch (seen in the 130-32 gate: the old App's initialized at seq 5,
/// after the teardown at 4 and before the new stamp at 6), and the host's
/// gate ignores it the same way. The steps are the widget's first
/// `ui/initialize` request, the host's first response to it, the widget's
/// first `ui/notifications/initialized` that carries no document-epoch stamp
/// (the App's own), and the host's first tool-input and tool-result.
async fn handshake_order(driver: &ChromeUiDriver) -> Vec<(String, u64)> {
    let js = "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
        const all = a.since(0).entries; \
        const stamped = (e) => !!(e.raw && e.raw.params && e.raw.params._meta \
          && e.raw.params._meta['pmcp-preview/document-epoch'] !== undefined); \
        const start = all.find((e) => e.incoming && e.method === 'preview/document-start' \
          && stamped(e) && e.raw.params._meta['pmcp-preview/document-epoch'] === ep); \
        const es = start ? all.filter((e) => e.epoch === ep && e.seq >= start.seq) : []; \
        const first = (p) => { const e = es.find(p); return e ? e.seq : null; }; \
        const marks = [ \
          ['initialize', first((e) => e.incoming && e.kind === 'request' && e.method === 'ui/initialize')], \
          ['init-response', first((e) => !e.incoming && e.kind === 'response' && e.method === 'ui/initialize')], \
          ['initialized', first((e) => e.incoming && e.method === 'ui/notifications/initialized' && !stamped(e))], \
          ['tool-input', first((e) => !e.incoming && e.method === 'ui/notifications/tool-input')], \
          ['tool-result', first((e) => !e.incoming && e.method === 'ui/notifications/tool-result')], \
        ]; \
        return marks.filter((m) => m[1] !== null); })()";
    let marks = driver
        .host_eval(js)
        .await
        .expect("read the handshake order");
    marks
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            (
                m[0].as_str().unwrap_or_default().to_string(),
                m[1].as_u64().unwrap_or(0),
            )
        })
        .collect()
}

/// The seq of every host-to-widget tool-data message (`ui/toolInput`,
/// `ui/notifications/tool-input`, `ui/toolResult`,
/// `ui/notifications/tool-result`) in the CURRENT widget document.
async fn tool_data_seqs(driver: &ChromeUiDriver) -> Vec<u64> {
    let js = "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
        const data = ['ui/toolInput', 'ui/notifications/tool-input', 'ui/toolResult', 'ui/notifications/tool-result']; \
        return a.since(0).entries.filter((e) => e.epoch === ep && !e.incoming && data.includes(e.method)) \
          .map((e) => e.seq); })()";
    let seqs = driver.host_eval(js).await.expect("read the tool-data seqs");
    seqs.as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_u64)
        .collect()
}

/// Fail unless the current document's bridge log shows the spec's order
/// (initialize < response < initialized < tool-input < tool-result), every
/// tool-data message follows the App's initialized, and the widget itself saw
/// the init response before the tool input and the tool result.
async fn assert_handshake_order(driver: &mut ChromeUiDriver, case: &str) {
    let order = handshake_order(driver).await;
    let labels: Vec<&str> = order.iter().map(|(l, _)| l.as_str()).collect();
    let increasing = order.windows(2).all(|w| w[0].1 < w[1].1);
    assert!(
        labels == HS_LABELS && increasing,
        "{case}: the host bridge log must show {HS_LABELS:?} in strictly increasing seq, found {order:?}"
    );
    let initialized = order[2].1;
    let data = tool_data_seqs(driver).await;
    assert!(
        !data.is_empty() && data.iter().all(|s| *s > initialized),
        "{case}: every tool-data message must follow the App's initialized (seq {initialized}): {data:?}"
    );
    let seen = driver
        .attr(HS_ROOT, "data-order")
        .await
        .expect("read the widget's data-order");
    let seen = seen.as_str().unwrap_or_default();
    assert!(
        seen.starts_with("init-response tool-input tool-result"),
        "{case}: the widget saw the host's messages in the order {seen:?}"
    );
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

/// A server-less preview (a dead MCP URL) serving `widget` as `ui://app/hs`
/// from a temporary `widgets_dir`, and a Chrome driver with the host page
/// open. The directory lives as long as the returned guard.
async fn hs_serverless_preview(widget: &str) -> Option<(tempfile::TempDir, ChromeUiDriver)> {
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("hs.html"), widget).expect("write the widget");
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

/// The synthetic open every handshake test renders.
fn hs_synthetic_open() -> SyntheticOpen {
    synthetic(
        "ui://app/hs",
        json!({"q": 1}),
        SyntheticDelivery::Result(json!({"structuredContent": {"ok": true}})),
    )
}

/// Render `widget` synthetically with no server and assert the handshake order.
async fn hs_synthetic_case(widget: &str, case: &str) {
    let Some((_dir, mut driver)) = hs_serverless_preview(widget).await else {
        return;
    };
    driver
        .open_synthetic(&hs_synthetic_open(), HS_READY)
        .await
        .expect("render the handshake probe");
    assert_handshake_order(&mut driver, case).await;
    close_checked(driver).await;
}

/// Wait until the epoch has moved past `before` and the live widget matches
/// [`HS_READY`]; a read that fails while the page swaps documents is retried.
async fn wait_hs_ready_after(driver: &mut ChromeUiDriver, before: u64) {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let epoch = host_epoch(driver).await.as_u64().unwrap_or(0);
        let ready = driver.count(HS_READY).await.unwrap_or(0);
        if epoch > before && ready == 1 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the by-hand run never rendered the probe in a new document (epoch {epoch}, before {before}, ready {ready})"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Serve `widget` as the fixture's `ui://app/shortlist`, open it through the
/// real `show_shortlist` call (the tool form), then run the tool again by hand
/// (the Execute flow), asserting the handshake order after each.
async fn hs_server_backed_case(widget: &str, case: &str) {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start a fresh fixture");
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("shortlist.html"), widget).expect("write the widget");
    let Some((_url, mut driver)) = boot_preview_with(PreviewConfig {
        mcp_url: fixture.url.clone(),
        port: 0,
        widgets_dir: Some(dir.path().to_path_buf()),
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await
    else {
        return;
    };
    driver
        .open("show_shortlist", &json!({}), HS_READY)
        .await
        .expect("open the probe through show_shortlist");
    assert_handshake_order(&mut driver, &format!("{case} (tool form)")).await;

    let before = host_epoch(&driver).await.as_u64().unwrap_or(0);
    host_run_tool(&driver, "show_shortlist", "{}").await;
    wait_hs_ready_after(&mut driver, before).await;
    assert_handshake_order(&mut driver, &format!("{case} (by hand)")).await;
    close_checked(driver).await;
}

/// G-130-R4-01 (130-31): on the synthetic path, with the wrapper's App doing
/// the handshake, the widget receives its tool input and result only after
/// the host answered its `ui/initialize` and the App sent
/// `ui/notifications/initialized`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn handshake_precedes_tool_data_synthetic_wrapper_app() {
    hs_synthetic_case(HS_RAW_WIDGET, "synthetic, wrapper App").await;
}

/// G-130-R4-01 (130-31): the synthetic path with the widget's own ext-apps App.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn handshake_precedes_tool_data_synthetic_own_app() {
    hs_synthetic_case(HS_OWN_APP_WIDGET, "synthetic, own App").await;
}

/// G-130-R4-01 (130-31): the server-backed path (a real `show_shortlist` call
/// through the tool form, then the by-hand Execute flow) with the widget's own
/// ext-apps App.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn handshake_precedes_tool_data_server_backed_own_app() {
    hs_server_backed_case(HS_OWN_APP_WIDGET, "server-backed, own App").await;
}

/// G-130-R4-01 (130-31): the server-backed path with the wrapper's App.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn handshake_precedes_tool_data_server_backed_wrapper_app() {
    hs_server_backed_case(HS_RAW_WIDGET, "server-backed, wrapper App").await;
}

/// G-130-R4-01 (130-31), T-130-115: a widget whose App never handshakes is
/// still delivered, late, after the one deadline, and the host logs a
/// `handshakeTimeout` event. The tool result still follows the document's
/// `preview/document-start` stamp.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn handshake_timeout_still_delivers_and_logs() {
    let Some((_dir, mut driver)) = hs_serverless_preview(HS_NO_APP_WIDGET).await else {
        return;
    };
    driver
        .open_synthetic(&hs_synthetic_open(), HS_READY)
        .await
        .expect("the result is still delivered");
    let types = host_event_types(&driver)
        .await
        .expect("read the host events log");
    assert!(
        types.iter().any(|t| t == "handshakeTimeout"),
        "a widget that never handshakes must log handshakeTimeout: {types:?}"
    );
    let seqs = driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const es = a.since(0).entries.filter((e) => e.epoch === ep); \
             const f = (p) => { const e = es.find(p); return e ? e.seq : null; }; \
             return { start: f((e) => e.incoming && e.method === 'preview/document-start'), \
                      result: f((e) => !e.incoming && e.method === 'ui/notifications/tool-result') }; })()",
        )
        .await
        .expect("read the stamp and result seqs");
    let start = seqs["start"].as_u64();
    let result = seqs["result"].as_u64();
    assert!(
        matches!((start, result), (Some(s), Some(r)) if r > s),
        "the tool result must follow the document's preview/document-start: {seqs}"
    );
    // handshake tripwire not applicable: this test causes the timeout
    driver.close().await.expect("close Chrome");
}

/// The current widget document's handshake evidence: the host events log
/// types, and the seq, time, direction and method of each bridge entry of the
/// current epoch from the document's own `preview/document-start` onward (a
/// late message of the previous document is not this document's; see
/// [`handshake_order`]), with whether it carries the document-epoch stamp.
async fn current_document_evidence(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const stamped = (e) => !!(e.raw && e.raw.params && e.raw.params._meta \
               && e.raw.params._meta['pmcp-preview/document-epoch'] !== undefined); \
             return { events: Array.from(document.querySelectorAll('#events-log .event-type'), (e) => e.textContent), \
                      entries: (() => { const all = a.since(0).entries; \
                        const start = all.find((e) => e.incoming && e.method === 'preview/document-start' \
                          && stamped(e) && e.raw.params._meta['pmcp-preview/document-epoch'] === ep); \
                        return start ? all.filter((e) => e.epoch === ep && e.seq >= start.seq) : []; })() \
                        .map((e) => ({ seq: e.seq, t: e.t, incoming: e.incoming, method: e.method, stamped: stamped(e) })) }; })()",
        )
        .await
        .expect("read the current document's handshake evidence")
}

/// Fail, naming `widget`, unless the host logged no `handshakeTimeout`, the
/// App's own (unstamped) `ui/notifications/initialized` precedes the first
/// outgoing tool-input by seq, and delivery took under 3000 ms.
fn assert_fixture_handshake(widget: &str, evidence: &Value, elapsed_ms: u64) {
    let events = evidence["events"].as_array().cloned().unwrap_or_default();
    assert!(
        !events.iter().any(|t| t == "handshakeTimeout"),
        "{widget}: the host fell back on the handshake deadline: {events:?}"
    );
    let entries = evidence["entries"].as_array().cloned().unwrap_or_default();
    let seq_of = |pred: &dyn Fn(&Value) -> bool| {
        entries
            .iter()
            .find(|e| pred(e))
            .and_then(|e| e["seq"].as_u64())
    };
    let initialized = seq_of(&|e| {
        e["incoming"] == json!(true)
            && e["method"] == json!("ui/notifications/initialized")
            && e["stamped"] == json!(false)
    });
    let tool_input = seq_of(&|e| {
        e["incoming"] == json!(false) && e["method"] == json!("ui/notifications/tool-input")
    });
    assert!(
        matches!((initialized, tool_input), (Some(i), Some(t)) if i < t),
        "{widget}: the App's own initialized (seq {initialized:?}) must precede the first \
         tool-input (seq {tool_input:?}): {entries:?}"
    );
    assert!(
        elapsed_ms < 3000,
        "{widget}: delivery took {elapsed_ms} ms, at or past the handshake deadline"
    );
}

/// Milliseconds from the current document's `preview/document-start` stamp to
/// its first outgoing tool-input, from the bridge log's times.
fn stamp_to_tool_input_ms(evidence: &Value) -> u64 {
    let entries = evidence["entries"].as_array().cloned().unwrap_or_default();
    let t_of = |method: &str, incoming: bool| {
        entries
            .iter()
            .find(|e| e["method"] == json!(method) && e["incoming"] == json!(incoming))
            .and_then(|e| e["t"].as_u64())
    };
    match (
        t_of("preview/document-start", true),
        t_of("ui/notifications/tool-input", false),
    ) {
        (Some(start), Some(input)) => input.saturating_sub(start),
        _ => u64::MAX,
    }
}

/// G-130-R4-01 (130-31): no shipped fixture widget relies on the handshake
/// deadline. Every `*.html` under `examples/fixtures/visual/widgets` (so a new
/// fixture is covered without editing this test), rendered synthetically with
/// no server, and the fixture server's real shortlist, opened through
/// `show_shortlist`, complete their handshake before tool data arrives, with
/// no `handshakeTimeout` and in under 3000 ms.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn fixture_widgets_complete_the_handshake() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/fixtures/visual/widgets"
    );
    let mut stems: Vec<String> = std::fs::read_dir(dir)
        .expect("list the fixture widgets")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    stems.sort();
    // Positive control: card-broken, card-fixed, episode and probe at
    // 6d898705. The shortlist is not in this directory (the fixture server
    // serves examples/fixtures/visual/shortlist.html), so it is covered by
    // the server-backed half below.
    assert!(
        stems.len() >= 4,
        "positive control: expected at least 4 fixture widgets in {dir}, found {stems:?}"
    );

    let Some(driver) = probe_preview().await else {
        return;
    };
    for stem in &stems {
        let elapsed = driver
            .host_eval(&format!(
                "(async () => {{ const rt = window.previewRuntime; await rt.initDone; \
                 const a = rt.automation; const t0 = a.now(); \
                 await a.renderSynthetic({{ source: {{ uri: {} }}, arguments: {{}}, delivery: 'result', \
                   result: {{ structuredContent: {{}} }} }}); \
                 return a.now() - t0; }})()",
                json!(format!("ui://app/{stem}"))
            ))
            .await
            .unwrap_or_else(|e| panic!("render {stem}: {e:#}"));
        let evidence = current_document_evidence(&driver).await;
        assert_fixture_handshake(stem, &evidence, elapsed.as_u64().unwrap_or(u64::MAX));
    }
    close_checked(driver).await;

    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start a fresh fixture");
    let Some((_url, mut driver)) = boot_preview(fixture.url.clone(), PreviewMode::Standard).await
    else {
        return;
    };
    driver
        .open("show_shortlist", &json!({}), SHORTLIST_READY)
        .await
        .expect("open the shortlist through show_shortlist");
    let evidence = current_document_evidence(&driver).await;
    assert_fixture_handshake(
        "server-backed shortlist",
        &evidence,
        stamp_to_tool_input_ms(&evidence),
    );
    close_checked(driver).await;
}

// ---------------------------------------------------------------------------
// 130-32 (G-130-R4-02): a frame wider than the preview's visible widget area
// is captured whole, and taking the screenshot never resizes the widget.
// ---------------------------------------------------------------------------

/// A widget that is one solid colour, `rgb(0, 200, 0)`, edge to edge. It keeps
/// its `innerWidth` in `data-width` and counts window `resize` events in
/// `data-resizes`.
const WIDE_WIDGET: &str = r#"<!doctype html><html><head><style>
html, body { margin: 0; height: 100%; background: rgb(0, 200, 0); }
main { height: 100%; }
</style></head><body>
<main data-testid="wide"></main>
<script>
  const root = document.querySelector('[data-testid="wide"]');
  let resizes = 0;
  function note() {
    root.setAttribute('data-width', String(window.innerWidth));
    root.setAttribute('data-resizes', String(resizes));
  }
  window.addEventListener('resize', () => { resizes += 1; note(); });
  note();
  root.setAttribute('data-rendered', '');
</script></body></html>"#;

const WIDE_ROOT: &str = r#"[data-testid="wide"]"#;
const WIDE_READY: &str = r#"[data-testid="wide"][data-rendered]"#;
const WIDE_GREEN: [u8; 3] = [0, 200, 0];

/// The width and height of a PNG, from its IHDR, after checking its
/// signature.
fn png_size(png: &[u8]) -> (u32, u32) {
    assert!(
        png.len() >= 24 && png[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "not a PNG"
    );
    (
        u32::from_be_bytes([png[16], png[17], png[18], png[19]]),
        u32::from_be_bytes([png[20], png[21], png[22], png[23]]),
    )
}

/// The `[r, g, b]` of the pixel at (`x`, `y`) of `png`, decoded by the host
/// page: the bytes become a blob, an image bitmap is drawn on a canvas and
/// one pixel is read back. The result is also left in `window.__pmcpPx`.
async fn png_pixel(driver: &ChromeUiDriver, png: &[u8], x: u32, y: u32) -> [u8; 3] {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let px = driver
        .host_eval(&format!(
            "(async () => {{ const bin = atob({b64}); const bytes = new Uint8Array(bin.length); \
             for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i); \
             const img = await createImageBitmap(new Blob([bytes], {{ type: 'image/png' }})); \
             const c = document.createElement('canvas'); c.width = img.width; c.height = img.height; \
             const g = c.getContext('2d'); g.drawImage(img, 0, 0); \
             const d = g.getImageData({x}, {y}, 1, 1).data; \
             window.__pmcpPx = [d[0], d[1], d[2]]; return window.__pmcpPx; }})()",
            b64 = json!(b64)
        ))
        .await
        .expect("decode the PNG in the host page");
    let channels: Vec<u8> = px
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(channels.len(), 3, "a pixel is three channels: {px}");
    [channels[0], channels[1], channels[2]]
}

/// A server-less preview (a dead MCP URL) serving [`WIDE_WIDGET`] as
/// `ui://app/wide`, opened synthetically. The directory lives as long as the
/// returned guard.
async fn wide_preview() -> Option<(tempfile::TempDir, ChromeUiDriver)> {
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("wide.html"), WIDE_WIDGET).expect("write the widget");
    let (_url, mut driver) = boot_preview_with(PreviewConfig {
        mcp_url: "http://127.0.0.1:9/mcp".into(),
        port: 0,
        widgets_dir: Some(dir.path().to_path_buf()),
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await?;
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/wide",
                json!({}),
                SyntheticDelivery::Result(json!({"structuredContent": {}})),
            ),
            WIDE_READY,
        )
        .await
        .expect("open the wide widget");
    Some((dir, driver))
}

/// The widget's `attr` once it equals `want` (or the last value read).
async fn wait_wide(driver: &mut ChromeUiDriver, attr: &str, want: &str) -> Value {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let value = driver
            .attr(WIDE_ROOT, attr)
            .await
            .expect("read a widget attribute");
        if value == json!(want) || Instant::now() >= deadline {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Capture one step's evidence of the wide widget at `width` and check its
/// screenshot is the whole frame, with no resize reaching the widget and the
/// host page back at its size.
async fn check_wide_capture(driver: &mut ChromeUiDriver, width: u32) {
    driver
        .set_environment(&width_env(width))
        .await
        .expect("set the frame width");
    let w = width.to_string();
    assert_eq!(wait_wide(driver, "data-width", &w).await, json!(w));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let resizes = driver
        .attr(WIDE_ROOT, "data-resizes")
        .await
        .expect("resizes");
    let host_width = driver
        .host_eval("window.innerWidth")
        .await
        .expect("innerWidth");

    let dir = tempfile::tempdir().expect("evidence dir");
    driver
        .capture_evidence(dir.path(), None, 0)
        .await
        .expect("capture evidence");
    let png = std::fs::read(dir.path().join("widget.png")).expect("widget.png");
    let (png_w, png_h) = png_size(&png);
    let k = png_w / width;
    assert!(
        k >= 1 && png_w == width * k,
        "{width} px frame: PNG is {png_w} px wide"
    );
    let mid = png_h / 2;
    let right = png_pixel(driver, &png, png_w - 2, mid).await;
    let centre = png_pixel(driver, &png, png_w / 2, mid).await;
    println!(
        "WIDE_{width}_RIGHT_EDGE={},{},{}",
        right[0], right[1], right[2]
    );
    assert_eq!(centre, WIDE_GREEN, "{width} px: the centre is the widget");
    assert_eq!(
        right, WIDE_GREEN,
        "{width} px: the right edge of the PNG is the widget's own pixels, not the host page"
    );

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        driver
            .attr(WIDE_ROOT, "data-resizes")
            .await
            .expect("resizes"),
        resizes,
        "{width} px: the widget saw no resize during the capture"
    );
    assert_eq!(
        driver.attr(WIDE_ROOT, "data-width").await.expect("width"),
        json!(w),
        "{width} px: the frame keeps its width"
    );
    assert_eq!(
        driver
            .host_eval("window.innerWidth")
            .await
            .expect("innerWidth"),
        host_width,
        "{width} px: the host page is back at its size"
    );
}

/// G-130-R4-02 (130-32): a step's screenshot is the whole frame at the
/// width it was checked: at 320 px (inside the preview's visible widget
/// area) and at 700 px (wider than it at the default window), the PNG is
/// width × k wide and its right edge and centre are the widget's colour.
/// Taking it sends the widget no resize and leaves the host page as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn evidence_screenshot_shows_whole_wide_frame() {
    let Some((_dir, mut driver)) = wide_preview().await else {
        return;
    };
    for width in [320, 700] {
        check_wide_capture(&mut driver, width).await;
    }
    close_checked(driver).await;
}
