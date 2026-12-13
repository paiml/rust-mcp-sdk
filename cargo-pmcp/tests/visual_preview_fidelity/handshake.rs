//! G-130-R4-01 (130-31): tool data only after the widget's handshake; G-130-R4-02 (130-32): whole-frame screenshots.

use super::*;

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
/// gate ignores it the same way. Since G-130-R5-02 (130-38) every load gets a
/// fresh frame, so no previous document can post under the new epoch; the
/// scoping stays as defence in depth, and
/// [`assert_epoch_starts_with_document_start`] shows nothing precedes the
/// stamp. The steps are the widget's first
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

/// Fail unless the CURRENT epoch's first incoming bridge-log entry is the
/// document's own `preview/document-start`, stamped with that epoch
/// (G-130-R5-02, 130-38). With a fresh frame per load nothing of the previous
/// document can be logged ahead of the stamp, so [`handshake_order`]'s
/// scoping from the stamp onward is no longer load-bearing. The failure lists
/// the epoch's first five incoming entries.
async fn assert_epoch_starts_with_document_start(driver: &ChromeUiDriver, case: &str) {
    let head = driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const stamp = (e) => { const m = e.raw && e.raw.params && e.raw.params._meta; \
               return m && m['pmcp-preview/document-epoch'] !== undefined \
                 ? m['pmcp-preview/document-epoch'] : null; }; \
             return { epoch: ep, first: a.since(0).entries \
               .filter((e) => e.epoch === ep && e.incoming).slice(0, 5) \
               .map((e) => ({ seq: e.seq, method: e.method, stamp: stamp(e) })) }; })()",
        )
        .await
        .expect("read the epoch's first incoming entries");
    let epoch = head["epoch"].as_u64();
    let first = &head["first"][0];
    assert!(
        epoch.is_some_and(|ep| ep > 0)
            && first["method"] == json!("preview/document-start")
            && first["stamp"].as_u64() == epoch,
        "{case}: epoch {epoch:?} must start with its own preview/document-start; first five \
         incoming entries: {}",
        head["first"]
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
    assert_epoch_starts_with_document_start(&driver, case).await;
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
    assert_epoch_starts_with_document_start(&driver, &format!("{case} (tool form)")).await;

    let before = host_epoch(&driver).await.as_u64().unwrap_or(0);
    host_run_tool(&driver, "show_shortlist", "{}").await;
    wait_hs_ready_after(&mut driver, before).await;
    assert_handshake_order(&mut driver, &format!("{case} (by hand)")).await;
    assert_epoch_starts_with_document_start(&driver, &format!("{case} (by hand)")).await;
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
    assert_epoch_starts_with_document_start(&driver, "no App, deadline delivery").await;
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
        assert_epoch_starts_with_document_start(&driver, stem).await;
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
