//! G-130-R5-02 (130-38): every widget load gets a fresh iframe, so a previous widget document can never speak under the next document's epoch. 130-39 (owner addendum): the previous document processes its `ui/teardown` before the swap, bounded by a timeout.

use super::*;

/// Widget A: a `main[data-testid="late-a"]` drawn on a tool result, whose
/// classic script posts a MARKED `ui/notifications/initialized` to the host
/// while it is being replaced: once when a `ui/teardown` arrives from the
/// host, and once from its `pagehide` listener. The marker is
/// `params._meta['test/late'] = 'A'` with the phase in `params._meta.phase`.
/// It has no SDK of its own, so the preview's wrapper App does its handshake.
const LATE_A_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="late-a"></main>
<script>
  (function () {
    const root = document.querySelector('[data-testid="late-a"]');
    function late(phase) {
      try {
        window.parent.postMessage({
          jsonrpc: '2.0',
          method: 'ui/notifications/initialized',
          params: { _meta: { 'test/late': 'A', phase: phase } },
        }, '*');
      } catch (_) { /* a detached frame has no parent to post to */ }
    }
    window.addEventListener('message', (e) => {
      if (e.source !== window.parent) return;
      const m = e.data;
      if (!m || typeof m !== 'object') return;
      if (m.method === 'ui/notifications/tool-result') {
        root.setAttribute('data-rendered', '');
      } else if (m.method === 'ui/teardown') {
        late('teardown');
      }
    });
    window.addEventListener('pagehide', () => late('pagehide'));
  })();
</script></body></html>"#;

/// Widget A's ready selector (a tool result arrived).
const LATE_A_READY: &str = r#"[data-testid="late-a"][data-rendered]"#;

/// Widget B: the same markup as A with `data-testid="late-b"` and no late
/// posts.
const LATE_B_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="late-b"></main>
<script>
  (function () {
    const root = document.querySelector('[data-testid="late-b"]');
    window.addEventListener('message', (e) => {
      if (e.source !== window.parent) return;
      const m = e.data;
      if (m && typeof m === 'object' && m.method === 'ui/notifications/tool-result') {
        root.setAttribute('data-rendered', '');
      }
    });
  })();
</script></body></html>"#;

/// Widget B's ready selector (a tool result arrived).
const LATE_B_READY: &str = r#"[data-testid="late-b"][data-rendered]"#;

/// A server-less preview (a dead MCP URL) serving [`LATE_A_WIDGET`] as
/// `ui://app/late-a` and [`LATE_B_WIDGET`] as `ui://app/late-b` from a
/// temporary `widgets_dir`. The directory lives as long as the returned guard.
async fn late_preview() -> Option<(tempfile::TempDir, ChromeUiDriver)> {
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("late-a.html"), LATE_A_WIDGET).expect("write widget A");
    std::fs::write(dir.path().join("late-b.html"), LATE_B_WIDGET).expect("write widget B");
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

/// The synthetic open of `ui://app/<name>` with a result to draw.
fn late_open(name: &str) -> SyntheticOpen {
    synthetic(
        &format!("ui://app/{name}"),
        json!({}),
        SyntheticDelivery::Result(json!({"structuredContent": {}})),
    )
}

/// Install, once, the positive control: a host `message` listener with NO
/// source check that keeps `{ phase, method }` of every message carrying
/// `params._meta['test/late']` in `window.__rawLate`. It shows widget A did
/// post, whatever the host's own listeners accept.
async fn install_raw_late_recorder(driver: &ChromeUiDriver) {
    driver
        .host_eval(
            "(() => { if (window.__rawLate) return true; window.__rawLate = []; \
             window.addEventListener('message', (e) => { const m = e.data; \
               const meta = m && m.params && m.params._meta; \
               if (meta && meta['test/late'] !== undefined) \
                 window.__rawLate.push({ phase: meta.phase, method: m.method }); }); \
             return true; })()",
        )
        .await
        .expect("install the raw late-message recorder");
}

/// The late-message evidence of the document at `epoch`: the bridge-log
/// entries at or above it that carry A's marker, and the first five incoming
/// entries of that epoch (method and document-epoch stamp).
async fn late_evidence(driver: &ChromeUiDriver, epoch: u64) -> Value {
    driver
        .host_eval(&format!(
            "(() => {{ const all = window.previewRuntime.automation.since(0).entries; \
             const meta = (e) => (e.raw && e.raw.params && e.raw.params._meta) || {{}}; \
             return {{ marked: all.filter((e) => e.epoch >= {epoch} && meta(e)['test/late'] !== undefined) \
                         .map((e) => ({{ seq: e.seq, epoch: e.epoch, method: e.method, phase: meta(e).phase }})), \
                       first: all.filter((e) => e.epoch === {epoch} && e.incoming).slice(0, 5) \
                         .map((e) => ({{ seq: e.seq, method: e.method, \
                           stamp: meta(e)['pmcp-preview/document-epoch'] === undefined ? null \
                             : meta(e)['pmcp-preview/document-epoch'] }})) }}; }})()"
        ))
        .await
        .expect("read the late-message evidence")
}

/// The number of `widgetReady` events after the last `widgetLoaded` event.
fn ready_after_last_load(types: &[String]) -> usize {
    let last_load = types.iter().rposition(|t| t == "widgetLoaded");
    last_load.map_or(0, |i| {
        types[i + 1..]
            .iter()
            .filter(|t| *t == "widgetReady")
            .count()
    })
}

/// G-130-R5-02 (130-38): widget A posts a marked `initialized` from its
/// `ui/teardown` handler and its `pagehide` listener while widget B replaces
/// it. The host must log none of it under B's epoch, B's epoch must start with
/// B's own `preview/document-start`, and exactly one `widgetReady` follows
/// B's load. `RAW_LATE=` (stderr, every run) is what A actually posted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn late_message_from_previous_widget_ignored() {
    let Some((_dir, mut driver)) = late_preview().await else {
        return;
    };
    install_raw_late_recorder(&driver).await;
    driver
        .open_synthetic(&late_open("late-a"), LATE_A_READY)
        .await
        .expect("render widget A");
    let epoch_a = host_epoch(&driver).await.as_u64().unwrap_or(0);
    driver
        .open_synthetic(&late_open("late-b"), LATE_B_READY)
        .await
        .expect("render widget B");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let epoch_b = host_epoch(&driver).await.as_u64().unwrap_or(0);

    let raw = driver
        .host_eval("window.__rawLate || []")
        .await
        .expect("read the raw late messages");
    eprintln!("RAW_LATE={raw}");
    let evidence = late_evidence(&driver, epoch_b).await;
    let types = host_event_types(&driver).await;
    close_checked(driver).await;

    assert!(
        epoch_b > epoch_a && epoch_a > 0,
        "widget B must load in a new document (epoch A {epoch_a}, epoch B {epoch_b})"
    );
    let marked = evidence["marked"].as_array().cloned().unwrap_or_default();
    assert!(
        marked.is_empty(),
        "the host logged widget A's late messages under B's epoch {epoch_b}: {marked:?}"
    );
    let first = &evidence["first"][0];
    assert!(
        first["method"] == json!("preview/document-start")
            && first["stamp"].as_u64() == Some(epoch_b),
        "B's epoch {epoch_b} must start with its own preview/document-start; first five \
         incoming entries: {}",
        evidence["first"]
    );
    let types = types.expect("read the host events log");
    assert_eq!(
        ready_after_last_load(&types),
        1,
        "exactly one widgetReady must follow B's widgetLoaded: {types:?}"
    );
}

/// G-130-R5-02 (130-38): a widget load replaces the frame ELEMENT. After A
/// then B, at a 320 px host width, exactly one `#widget-frame` exists, it is
/// not A's element (which is disconnected), and it carries the class, the
/// display, the default sandbox and the width; the container keeps
/// `sized-frame`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn widget_load_replaces_frame_element() {
    let Some((_dir, mut driver)) = late_preview().await else {
        return;
    };
    driver
        .set_environment(&width_env(320))
        .await
        .expect("set the frame width");
    driver
        .open_synthetic(&late_open("late-a"), LATE_A_READY)
        .await
        .expect("render widget A");
    driver
        .host_eval(
            "(() => { window.__oldFrame = document.getElementById('widget-frame'); \
             window.__oldFrame.dataset.pmcpGen = 'A'; return true; })()",
        )
        .await
        .expect("keep A's frame element");
    driver
        .open_synthetic(&late_open("late-b"), LATE_B_READY)
        .await
        .expect("render widget B");
    let state = driver
        .host_eval(
            "(() => { const f = document.getElementById('widget-frame'); \
             return { count: document.querySelectorAll('#widget-frame').length, \
                      same: f === window.__oldFrame, \
                      gen: f.getAttribute('data-pmcp-gen'), \
                      oldConnected: window.__oldFrame.isConnected, \
                      cls: f.className, display: f.style.display, \
                      sandbox: f.getAttribute('sandbox'), width: f.style.width, \
                      sized: document.getElementById('widget-container').classList.contains('sized-frame') }; })()",
        )
        .await
        .expect("read the frame state");
    close_checked(driver).await;

    assert_eq!(
        state["count"].as_u64(),
        Some(1),
        "exactly one #widget-frame: {state}"
    );
    let mut rest = state.clone();
    if let Some(fields) = rest.as_object_mut() {
        fields.remove("count");
    }
    let want = json!({
        "same": false,
        "gen": null,
        "oldConnected": false,
        "cls": "widget-frame",
        "display": "block",
        "sandbox": "allow-scripts",
        "width": "320px",
        "sized": true,
    });
    assert_eq!(
        rest, want,
        "widget B must load in a new #widget-frame element"
    );
}

/// The host page's bound on how long a load waits for the previous widget
/// document to finish its teardown (`TEARDOWN_FLUSH_MS` in index.html).
const TEARDOWN_FLUSH_MS: u64 = 250;

/// The host's record of the last teardown flush
/// (`previewRuntime.lastTeardownFlush`: `{ epoch, answered, waitedMs }`, or
/// `null` when no load has waited for one).
async fn last_teardown_flush(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval("window.previewRuntime.lastTeardownFlush ?? null")
        .await
        .expect("read the last teardown flush")
}

/// Where A's teardown answer landed: every bridge-log entry carrying A's
/// marker with phase `teardown` (`{ seq, epoch }`), and the seq of the
/// `preview/document-start` stamped with `epoch_b`.
async fn teardown_evidence(driver: &ChromeUiDriver, epoch_b: u64) -> Value {
    driver
        .host_eval(&format!(
            "(() => {{ const all = window.previewRuntime.automation.since(0).entries; \
             const meta = (e) => (e.raw && e.raw.params && e.raw.params._meta) || {{}}; \
             const stamp = all.find((e) => e.incoming && e.method === 'preview/document-start' \
               && meta(e)['pmcp-preview/document-epoch'] === {epoch_b}); \
             return {{ teardown: all.filter((e) => meta(e)['test/late'] !== undefined \
                         && meta(e).phase === 'teardown').map((e) => ({{ seq: e.seq, epoch: e.epoch }})), \
                       stampB: stamp ? stamp.seq : null }}; }})()"
        ))
        .await
        .expect("read the teardown evidence")
}

/// G-130-R5-02 follow-up (130-39, owner addendum): the host lets the old
/// widget document process `ui/teardown` BEFORE it swaps in the next frame,
/// as real hosts ask first and then tear down. Widget A posts a marked
/// message from its `ui/teardown` handler: the raw recorder (positive
/// control, no source check) must see it, the host must log it under A's
/// epoch before B's `preview/document-start`, and the flush must have been
/// answered (not timed out).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn teardown_reaches_previous_widget_before_swap() {
    let Some((_dir, mut driver)) = late_preview().await else {
        return;
    };
    install_raw_late_recorder(&driver).await;
    driver
        .open_synthetic(&late_open("late-a"), LATE_A_READY)
        .await
        .expect("render widget A");
    let epoch_a = host_epoch(&driver).await.as_u64().unwrap_or(0);
    driver
        .open_synthetic(&late_open("late-b"), LATE_B_READY)
        .await
        .expect("render widget B");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let epoch_b = host_epoch(&driver).await.as_u64().unwrap_or(0);
    let raw = driver
        .host_eval("window.__rawLate || []")
        .await
        .expect("read the raw late messages");
    eprintln!("RAW_LATE_TEARDOWN_FIX={raw}");
    let evidence = teardown_evidence(&driver, epoch_b).await;
    let flush = last_teardown_flush(&driver).await;
    close_checked(driver).await;

    let phases: Vec<&str> = raw
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["phase"].as_str()).collect())
        .unwrap_or_default();
    assert!(
        phases.contains(&"teardown"),
        "widget A never processed ui/teardown before it was replaced: raw phases {phases:?}"
    );
    let stamp_b = evidence["stampB"].as_u64().unwrap_or(0);
    // The server-less start auto-loads late-a too, so an earlier A document
    // (epoch below A's) may have answered its own teardown: only A's epoch
    // and later are checked.
    let teardown = evidence["teardown"].as_array().cloned().unwrap_or_default();
    let epoch_of = |e: &Value| e["epoch"].as_u64().unwrap_or(0);
    let of_a: Vec<&Value> = teardown.iter().filter(|e| epoch_of(e) == epoch_a).collect();
    assert!(
        !of_a.is_empty()
            && stamp_b > 0
            && of_a
                .iter()
                .all(|e| e["seq"].as_u64().unwrap_or(u64::MAX) < stamp_b)
            && teardown.iter().all(|e| epoch_of(e) <= epoch_a),
        "A's teardown answer must be logged under A's epoch {epoch_a}, before B's stamp \
         (seq {stamp_b}, epoch {epoch_b}), and nothing of it under a later epoch: {evidence}"
    );
    assert!(
        flush["epoch"].as_u64() == Some(epoch_a)
            && flush["answered"] == json!(true)
            && flush["waitedMs"].as_u64().unwrap_or(u64::MAX) < TEARDOWN_FLUSH_MS,
        "A's document must answer the teardown flush within {TEARDOWN_FLUSH_MS} ms: {flush}"
    );
}

/// The number of `pagehide` posts the raw recorder has seen.
const PAGEHIDES_JS: &str = "window.__rawLate.filter((m) => m.phase === 'pagehide').length";

/// G-130-R5-02 follow-up (130-39): a previous document that never answers
/// the teardown flush costs at most the bound. Widget A's frame is navigated
/// to `about:blank` by the host (a blank document has no wrapper, so nothing
/// answers; A's `pagehide` in the raw recorder is the positive control that
/// A's document is gone). The next widget still loads, and the host records
/// an unanswered flush that waited about [`TEARDOWN_FLUSH_MS`].
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn unanswered_teardown_flush_swaps_after_timeout() {
    let Some((_dir, mut driver)) = late_preview().await else {
        return;
    };
    install_raw_late_recorder(&driver).await;
    driver
        .open_synthetic(&late_open("late-a"), LATE_A_READY)
        .await
        .expect("render widget A");
    let epoch_a = host_epoch(&driver).await.as_u64().unwrap_or(0);
    let before = driver
        .host_eval(PAGEHIDES_JS)
        .await
        .expect("count A's pagehide posts")
        .as_u64()
        .unwrap_or(0);
    driver
        .host_eval(
            "(() => { document.getElementById('widget-frame').contentWindow.location.replace('about:blank'); \
             return true; })()",
        )
        .await
        .expect("blank widget A's frame");
    let gone = wait_host(&driver, PAGEHIDES_JS, |v| v.as_u64().unwrap_or(0) > before).await;
    driver
        .open_synthetic(&late_open("late-b"), LATE_B_READY)
        .await
        .expect("render widget B after an unanswered flush");
    let epoch_b = host_epoch(&driver).await.as_u64().unwrap_or(0);
    let flush = last_teardown_flush(&driver).await;
    close_checked(driver).await;

    assert!(
        gone.as_u64().unwrap_or(0) > before,
        "positive control: widget A's document must be unloaded by the blanking navigation \
         (pagehide posts before it: {before}, after: {gone})"
    );
    assert!(epoch_b > epoch_a, "widget B must load in a new document");
    let waited = flush["waitedMs"].as_u64().unwrap_or(0);
    assert!(
        flush["epoch"].as_u64() == Some(epoch_a)
            && flush["answered"] == json!(false)
            && waited + 5 >= TEARDOWN_FLUSH_MS
            && waited < TEARDOWN_FLUSH_MS + 1000,
        "an unanswered flush must be bounded by {TEARDOWN_FLUSH_MS} ms: {flush}"
    );
}
