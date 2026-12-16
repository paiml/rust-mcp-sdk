//! G-130-R5-01 (130-37): the preview sends tool input and results under the spec names only, so a widget's handlers run once per delivery.

use super::*;

// =============================================================================
// G-130-R5-01 (130-37): one tool-input and one tool-result per delivery
// =============================================================================

/// A widget with its own ext-apps App. The CDN import makes the wrapper skip
/// its App, and the import map redirects the import to the bundled runtime,
/// whose App maps the long and short tool-data names to the same handler.
/// Each `ontoolinput` call increments `data-inputs` and each `ontoolresult`
/// call increments `data-results` (and sets `data-rendered`) on the
/// `[data-testid="count"]` root, so a doubled delivery shows as `2`.
const COUNT_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="count"></main>
<script type="module">
  import { App } from 'https://esm.sh/@modelcontextprotocol/ext-apps@1.7.5';
  const root = document.querySelector('[data-testid="count"]');
  function bump(attr) {
    const n = Number(root.getAttribute(attr) || '0') + 1;
    root.setAttribute(attr, String(n));
  }
  const app = new App({ name: 'count', version: '1.0.0' });
  app.ontoolinput = () => { bump('data-inputs'); };
  app.ontoolresult = () => {
    bump('data-results');
    root.setAttribute('data-rendered', '');
  };
  await app.connect();
</script>
</body></html>"#;

/// The counting widget's root and its ready selector (a result arrived).
const COUNT_ROOT: &str = r#"[data-testid="count"]"#;
const COUNT_READY: &str = r#"[data-testid="count"][data-rendered]"#;

/// A widget with no App of its own that counts ONLY the spec tool-data names
/// it receives from `window.parent`, the way an ext-apps widget's transport
/// filters: `data-inputs` per `ui/notifications/tool-input`, `data-results`
/// (and `data-rendered`) per `ui/notifications/tool-result`. The preview's
/// wrapper App does its handshake.
const SPEC_ONLY_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="spec"></main>
<script>
  (function () {
    const root = document.querySelector('[data-testid="spec"]');
    function bump(attr) {
      const n = Number(root.getAttribute(attr) || '0') + 1;
      root.setAttribute(attr, String(n));
    }
    window.addEventListener('message', (e) => {
      if (e.source !== window.parent) return;
      const m = e.data;
      if (!m || typeof m !== 'object') return;
      if (m.method === 'ui/notifications/tool-input') {
        bump('data-inputs');
      } else if (m.method === 'ui/notifications/tool-result') {
        bump('data-results');
        root.setAttribute('data-rendered', '');
      }
    });
  })();
</script>
</body></html>"#;

/// The spec-only widget's root and its ready selector (a result arrived).
const SPEC_ROOT: &str = r#"[data-testid="spec"]"#;
const SPEC_READY: &str = r#"[data-testid="spec"][data-rendered]"#;

/// The tool-data methods the host may send, spec names first.
const TOOL_DATA_METHODS: [&str; 4] = [
    "ui/notifications/tool-input",
    "ui/notifications/tool-result",
    "ui/toolInput",
    "ui/toolResult",
];

/// How long a second (doubled) delivery may take to land after the first.
const SECOND_DELIVERY_GRACE: Duration = Duration::from_millis(500);

/// The number of outgoing entries per method in the CURRENT widget
/// document's host bridge log, as a JSON object keyed by method.
async fn outgoing_counts(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const c = {}; \
             for (const e of a.since(0).entries) { \
               if (e.incoming || e.epoch !== ep || typeof e.method !== 'string') continue; \
               c[e.method] = (c[e.method] || 0) + 1; } \
             return c; })()",
        )
        .await
        .expect("read the host's outgoing counts")
}

/// Wait until the current document's host bridge log holds an outgoing
/// `ui/notifications/tool-result`, failing after [`POLL_TIMEOUT`].
async fn wait_tool_result_sent(driver: &ChromeUiDriver) {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let counts = outgoing_counts(driver).await;
        if counts["ui/notifications/tool-result"].as_u64().unwrap_or(0) >= 1 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the host never sent ui/notifications/tool-result in this document: {counts}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A widget attribute read as a count; absent reads as `0`.
async fn attr_count(driver: &mut ChromeUiDriver, root: &str, attr: &str) -> u64 {
    let value = driver
        .attr(root, attr)
        .await
        .unwrap_or_else(|e| panic!("read {attr} on {root}: {e:#}"));
    value
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or_default()
}

/// The host counts of each tool-data method in [`TOOL_DATA_METHODS`] order.
fn tool_data_counts(counts: &Value) -> [u64; 4] {
    TOOL_DATA_METHODS.map(|m| counts[m].as_u64().unwrap_or(0))
}

/// Fail unless, in the current widget document, the host sent exactly one
/// `ui/notifications/tool-input`, one `ui/notifications/tool-result` and no
/// short legacy tool-data name, and the widget rooted at `root` counted one
/// tool input and one tool result. A second delivery gets
/// [`SECOND_DELIVERY_GRACE`] to land before anything is counted.
async fn assert_delivered_once(driver: &mut ChromeUiDriver, root: &str, case: &str) {
    wait_tool_result_sent(driver).await;
    tokio::time::sleep(SECOND_DELIVERY_GRACE).await;
    let counts = outgoing_counts(driver).await;
    let host = tool_data_counts(&counts);
    let inputs = attr_count(driver, root, "data-inputs").await;
    let results = attr_count(driver, root, "data-results").await;
    assert!(
        host == [1, 1, 0, 0] && inputs == 1 && results == 1,
        "{case}: expected one spec tool-input and tool-result and no legacy name, and one \
         call of each widget handler; host {:?} = {host:?}, widget inputs={inputs} results={results}",
        TOOL_DATA_METHODS
    );
}

/// A server-less preview (a dead MCP URL) serving `widget` from a temporary
/// `widgets_dir` as `ui://app/<name>`, and a Chrome driver with the host page
/// open. The directory lives as long as the returned guard.
async fn serverless_preview(
    name: &str,
    widget: &str,
) -> Option<(tempfile::TempDir, ChromeUiDriver)> {
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join(format!("{name}.html")), widget).expect("write the widget");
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

/// A fresh fixture and a `mode` preview for it whose `widgets_dir` serves
/// `widget` as the fixture's `ui://app/shortlist`. The fixture and directory
/// live as long as the returned guards.
async fn server_backed_preview(
    widget: &str,
    mode: PreviewMode,
) -> Option<(Fixture, tempfile::TempDir, ChromeUiDriver)> {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start a fresh fixture");
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("shortlist.html"), widget).expect("write the widget");
    let (_url, driver) = boot_preview_with(PreviewConfig {
        mcp_url: fixture.url.clone(),
        port: 0,
        mode,
        widgets_dir: Some(dir.path().to_path_buf()),
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await?;
    Some((fixture, dir, driver))
}

/// The synthetic open the server-less tests render.
fn tool_data_synthetic(name: &str) -> SyntheticOpen {
    synthetic(
        &format!("ui://app/{name}"),
        json!({"q": 1}),
        SyntheticDelivery::Result(json!({"structuredContent": {"ok": true}})),
    )
}

/// Wait until the epoch has moved past `before` and the live widget matches
/// `ready`; a read that fails while the page swaps documents is retried.
async fn wait_ready_after(driver: &mut ChromeUiDriver, ready: &str, before: u64) {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let epoch = host_epoch(driver).await.as_u64().unwrap_or(0);
        let count = driver.count(ready).await.unwrap_or(0);
        if epoch > before && count == 1 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the by-hand run never rendered {ready} in a new document (epoch {epoch}, before {before})"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Run `show_shortlist` by hand (the Execute flow) and wait for `ready` in the
/// new widget document.
async fn run_by_hand(driver: &mut ChromeUiDriver, ready: &str) {
    let before = host_epoch(driver).await.as_u64().unwrap_or(0);
    host_run_tool(driver, "show_shortlist", "{}").await;
    wait_ready_after(driver, ready, before).await;
}

/// Open [`COUNT_WIDGET`] through the real `show_shortlist` call (the tool
/// form), then run the tool by hand (the Execute flow), asserting one
/// delivery after each. Returns the driver for any mode-specific check.
async fn count_server_backed_case(mode: PreviewMode, case: &str) -> Option<ChromeUiDriver> {
    let (_fixture, _dir, mut driver) = server_backed_preview(COUNT_WIDGET, mode).await?;
    driver
        .open("show_shortlist", &json!({}), COUNT_READY)
        .await
        .expect("open the counting widget through show_shortlist");
    assert_delivered_once(&mut driver, COUNT_ROOT, &format!("{case} (tool form)")).await;

    run_by_hand(&mut driver, COUNT_READY).await;
    assert_delivered_once(&mut driver, COUNT_ROOT, &format!("{case} (by hand)")).await;
    Some(driver)
}

/// G-130-R5-01 (130-37): on the synthetic path a bundled-runtime widget's
/// `ontoolinput` and `ontoolresult` each run once per delivery, and the host
/// sends each tool-data message once, under its spec name only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn tool_data_delivered_once_synthetic() {
    let Some((_dir, mut driver)) = serverless_preview("count", COUNT_WIDGET).await else {
        return;
    };
    driver
        .open_synthetic(&tool_data_synthetic("count"), COUNT_READY)
        .await
        .expect("render the counting widget synthetically");
    assert_delivered_once(&mut driver, COUNT_ROOT, "synthetic").await;
    close_checked(driver).await;
}

/// G-130-R5-01 (130-37): the server-backed path, through the tool form and
/// then the by-hand Execute flow.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn tool_data_delivered_once_server_backed() {
    let Some(driver) = count_server_backed_case(PreviewMode::Standard, "server-backed").await
    else {
        return;
    };
    close_checked(driver).await;
}

/// G-130-R5-01 (130-37): the server-backed path in ChatGPT mode, which also
/// posts exactly one preview-internal `preview/openai-tool-output` (for the
/// wrapper's `window.openai` stub) per delivery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn tool_data_delivered_once_chatgpt_mode() {
    let Some(driver) = count_server_backed_case(PreviewMode::ChatGpt, "ChatGPT mode").await else {
        return;
    };
    let counts = outgoing_counts(&driver).await;
    let openai = counts["preview/openai-tool-output"].as_u64().unwrap_or(0);
    close_checked(driver).await;
    assert_eq!(
        openai, 1,
        "ChatGPT mode must post one preview/openai-tool-output per delivery: {counts}"
    );
}

/// G-130-R5-01 (130-37), a guard of a non-change: a widget that listens only
/// for the spec tool-data names, as an ext-apps widget's transport does,
/// still receives one tool input and one tool result on the synthetic and on
/// the server-backed path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn spec_only_widget_receives_tool_data() {
    let Some((_dir, mut driver)) = serverless_preview("spec", SPEC_ONLY_WIDGET).await else {
        return;
    };
    driver
        .open_synthetic(&tool_data_synthetic("spec"), SPEC_READY)
        .await
        .expect("render the spec-only widget synthetically");
    let synthetic_counts = (
        attr_count(&mut driver, SPEC_ROOT, "data-inputs").await,
        attr_count(&mut driver, SPEC_ROOT, "data-results").await,
    );
    close_checked(driver).await;
    assert_eq!(
        synthetic_counts,
        (1, 1),
        "synthetic: the spec-only widget must see one tool input and one tool result"
    );

    let Some((_fixture, _dir, mut driver)) =
        server_backed_preview(SPEC_ONLY_WIDGET, PreviewMode::Standard).await
    else {
        return;
    };
    driver
        .open("show_shortlist", &json!({}), SPEC_READY)
        .await
        .expect("open the spec-only widget through show_shortlist");
    let server_counts = (
        attr_count(&mut driver, SPEC_ROOT, "data-inputs").await,
        attr_count(&mut driver, SPEC_ROOT, "data-results").await,
    );
    close_checked(driver).await;
    assert_eq!(
        server_counts,
        (1, 1),
        "server-backed: the spec-only widget must see one tool input and one tool result"
    );
}
