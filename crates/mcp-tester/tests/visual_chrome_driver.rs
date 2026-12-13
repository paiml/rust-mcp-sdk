//! Chrome-driven tests of every `ChromeUiDriver` primitive (plan 130-06).
//!
//! The host page is a self-contained stub implementing the mcp-preview host
//! contract: `.tool-item[data-name=...]`, `#args-editor`, `#execute-btn`, a
//! sandboxed `#widget-frame` and `window.previewRuntime.automation` with
//! `since(seq)` and `entries(seq)` (the same slice without message bodies),
//! each `-> { entries, dropped, next_seq }`, plus `epoch()`, `now()`,
//! `lastSeq()` and `hostCallsDone()` (tool runs the host has finished),
//! logging entries in the shared schema. Its tools are `show` and `refresh`,
//! which load the widget into the frame, and `noop`, which loads nothing.
//!
//! Run serialized: `cargo test -p mcp-tester --features visual --test
//! visual_chrome_driver -- --test-threads=1`. A missing Chrome skips with a
//! printed reason unless `CI` or `PMCP_VISUAL_REQUIRE_CHROME` is set.
#![cfg(feature = "visual")]

use std::time::{Duration, Instant};

use base64::Engine as _;
use mcp_tester::visual::{launch_for_tests, ChromeUiDriver};
use mcp_tester::visual_core::{EntryKind, LayoutSpec, SelectorError, SelectorErrorKind, UiDriver};
use serde_json::{json, Value};

const SHORTLIST: &str = "[data-testid=\"shortlist\"]";
const TOGGLE: &str = "[data-testid=\"toggle\"]";

/// The widget: three cards, a save toggle that only honours trusted clicks,
/// a never-answered button, a same-tick burst and an arbitrary attribute.
const WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="shortlist">
  <article data-testid="card"><button data-testid="toggle" data-state="unsaved">Save</button></article>
  <article data-testid="card">Two</article>
  <article data-testid="card">Three</article>
  <p data-testid="status"></p>
  <button data-testid="never">Never</button>
  <button data-testid="burst" data-state="initial">Burst</button>
  <div data-testid="phase" data-phase="idle">Phase</div>
  <button data-testid="phase-btn">Advance</button>
  <span data-testid="label" title="hello">   Label text  </span>
  <button data-testid="view">View</button>
  <button data-testid="dup">Duplicate</button>
</main>
<script>
let n = 0;
const waiting = new Map();
function request(method, params) {
  n += 1;
  const id = 'w-' + n;
  parent.postMessage({ jsonrpc: '2.0', id, method, params }, '*');
  return new Promise((resolve) => waiting.set(id, resolve));
}
window.addEventListener('message', (e) => {
  const m = e.data;
  if (m && m.id !== undefined && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
});
const $ = (id) => document.querySelector('[data-testid="' + id + '"]');
$('toggle').addEventListener('click', async (ev) => {
  if (!ev.isTrusted) return;
  $('toggle').dataset.state = 'saving';
  await request('tools/call', { name: 'save_episode', arguments: { id: 1 } });
  $('toggle').dataset.state = 'saved';
  $('status').textContent = 'Saved to your queue.';
});
$('never').addEventListener('click', () => { request('ui/never-answered', {}); });
$('burst').addEventListener('click', () => {
  const b = $('burst');
  b.dataset.state = 'a'; b.dataset.state = 'b'; b.dataset.state = 'c';
});
$('view').addEventListener('click', (ev) => {
  if (!ev.isTrusted) return;
  document.querySelector('main').dataset.testid = 'confirmation';
});
$('dup').addEventListener('click', (ev) => {
  if (!ev.isTrusted) return;
  const extra = document.createElement('section');
  extra.dataset.testid = 'shortlist';
  document.body.appendChild(extra);
});
$('phase-btn').addEventListener('click', () => {
  $('phase').dataset.phase = 'busy';
  setTimeout(() => { $('phase').dataset.phase = 'done'; }, 30);
});
</script></body></html>"#;

/// The stub host page as a `data:` URL. With `evict`, every widget request
/// makes the host pretend its log evicted everything up to that request.
fn stub_host_html(evict: bool) -> String {
    stub_host_with(WIDGET, evict)
}

/// [`stub_host_html`] serving `widget` instead of [`WIDGET`].
fn stub_host_with(widget: &str, evict: bool) -> String {
    let widget = serde_json::to_string(widget).unwrap().replace("</", "<\\/");
    let html = format!(
        r#"<!doctype html><html><body>
<div id="tools"></div>
<textarea id="args-editor">{{}}</textarea>
<button id="execute-btn" disabled>Run</button>
<iframe id="widget-frame" style="width:640px;height:480px;border:3px solid #999"></iframe>
<script>
const EVICT = {evict};
const WIDGET = {widget};
let selected = null, epoch = 0, seq = 0, droppedThrough = 0, calls = 0;
const log = [];
const requestMethods = new Map();
const frame = document.getElementById('widget-frame');
function kindOf(m) {{
  const hasId = m.id !== undefined && m.id !== null;
  if (hasId && m.method) return 'request';
  if (hasId) return 'response';
  return 'notification';
}}
function add(incoming, msg) {{
  seq += 1;
  const kind = kindOf(msg);
  const id = msg.id === undefined ? null : msg.id;
  const key = epoch + ':' + JSON.stringify(id);
  let method = msg.method || null;
  if (incoming && kind === 'request') requestMethods.set(key, method);
  if (!incoming && kind === 'response') method = requestMethods.get(key) || null;
  log.push({{ seq, t: Date.now(), epoch, incoming, kind, id, method, label: method, raw: msg }});
}}
function send(msg) {{ add(false, msg); frame.contentWindow.postMessage(msg, '*'); }}
window.addEventListener('message', (e) => {{
  if (e.source !== frame.contentWindow) return;
  const msg = e.data;
  if (!msg || typeof msg !== 'object') return;
  add(true, msg);
  if (EVICT && kindOf(msg) === 'request') droppedThrough = seq;
  if (msg.method === 'tools/call') {{
    setTimeout(() => send({{ jsonrpc: '2.0', id: msg.id, result: {{ content: [{{ type: 'text', text: 'ok' }}] }} }}), 120);
  }}
}});
window.previewRuntime = {{ automation: Object.freeze({{
  since(s) {{
    const from = Number(s) || 0;
    return {{
      entries: log.filter((e) => e.seq > from && e.seq > droppedThrough),
      dropped: Math.max(0, droppedThrough - from),
      next_seq: seq + 1,
    }};
  }},
  entries(s) {{
    const r = this.since(s);
    return {{ ...r, entries: r.entries.map(({{ raw, ...rest }}) => rest) }};
  }},
  epoch: () => epoch,
  now: () => Date.now(),
  lastSeq: () => seq,
  hostCallsDone: () => calls,
}}) }};
for (const name of ['show', 'refresh', 'noop']) {{
  const item = document.createElement('div');
  item.className = 'tool-item'; item.dataset.name = name; item.textContent = name;
  item.addEventListener('click', () => {{ selected = name; document.getElementById('execute-btn').disabled = false; }});
  document.getElementById('tools').appendChild(item);
}}
frame.addEventListener('load', () => {{
  send({{ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: {{ tool: selected }} }});
}});
document.getElementById('execute-btn').addEventListener('click', () => {{
  if (!selected) return;
  if (selected !== 'noop') {{
    frame.setAttribute('sandbox', 'allow-scripts');
    epoch += 1;
    frame.srcdoc = WIDGET;
  }}
  calls += 1;
}});
</script></body></html>"#
    );
    format!(
        "data:text/html;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(html)
    )
}

/// Launch, open the stub host and open the widget; `None` when skipped.
async fn opened(evict: bool) -> Option<ChromeUiDriver> {
    let mut d = launch_for_tests().await?;
    d.open_host(&stub_host_html(evict)).await.unwrap();
    d.open("show", &json!({"limit": 3}), SHORTLIST)
        .await
        .unwrap();
    Some(d)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_tap_settles_and_records_states() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    d.tap(TOGGLE).await.unwrap();
    let states = d.states(TOGGLE, "data-state").await.unwrap();
    assert_eq!(
        states,
        vec![json!("unsaved"), json!("saving"), json!("saved")]
    );
    assert_eq!(
        d.text("[data-testid=\"status\"]").await.unwrap(),
        "Saved to your queue."
    );
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_text_and_attr() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    let label = "[data-testid=\"label\"]";
    assert_eq!(d.text(label).await.unwrap(), "Label text");
    assert_eq!(d.attr(label, "title").await.unwrap(), json!("hello"));
    assert_eq!(d.attr(label, "data-missing").await.unwrap(), Value::Null);
    assert_eq!(d.count("[data-testid=\"card\"]").await.unwrap(), 3);
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_bridge_log_pairs_request_and_response() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    let mark = d.begin_step().await.unwrap();
    d.tap(TOGGLE).await.unwrap();
    let slice = d.bridge_log(mark).await.unwrap();
    assert_eq!(slice.dropped, 0);
    let req = slice
        .entries
        .iter()
        .find(|e| e.incoming && e.kind == EntryKind::Request)
        .expect("widget request logged");
    assert_eq!(req.method.as_deref(), Some("tools/call"));
    assert_eq!(req.id, Some(json!("w-1")));
    let resp = slice
        .entries
        .iter()
        .find(|e| !e.incoming && e.kind == EntryKind::Response)
        .expect("host response logged");
    assert_eq!(resp.id, req.id);
    assert_eq!(resp.method.as_deref(), Some("tools/call"));
    assert!(resp.seq > req.seq);
    assert!(slice.entries.iter().all(|e| e.seq > mark));
    let all = d.bridge_log(0).await.unwrap();
    assert!(
        all.entries.len() > slice.entries.len(),
        "the open's notification precedes the mark"
    );
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_capture_evidence_writes_four_files() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    d.tap(TOGGLE).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = d
        .capture_evidence(dir.path(), Some(TOGGLE), 0)
        .await
        .unwrap();
    for name in ["widget.png", "widget.html", "bridge.json", "states.json"] {
        let p = dir.path().join(name);
        assert!(paths.contains(&p), "{name} not returned: {paths:?}");
        assert!(std::fs::metadata(&p).unwrap().len() > 0, "{name} is empty");
    }
    let png = std::fs::read(dir.path().join("widget.png")).unwrap();
    assert_eq!(&png[..4], b"\x89PNG");
    let html = std::fs::read_to_string(dir.path().join("widget.html")).unwrap();
    assert!(html.contains("data-testid=\"shortlist\""));
    let bridge: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("bridge.json")).unwrap()).unwrap();
    assert!(bridge["entries"].as_array().is_some_and(|e| !e.is_empty()));
    let states: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("states.json")).unwrap()).unwrap();
    assert!(states.to_string().contains("saving"), "{states}");
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_unanswered_request_times_out() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    let started = Instant::now();
    let err = d.tap("[data-testid=\"never\"]").await.unwrap_err();
    assert!(err.to_string().contains("ui/never-answered"), "{err}");
    assert!(
        started.elapsed() >= Duration::from_secs(4),
        "settled too early"
    );
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_same_tick_transitions_recorded() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    let burst = "[data-testid=\"burst\"]";
    d.tap(burst).await.unwrap();
    let states = d.states(burst, "data-state").await.unwrap();
    assert_eq!(
        states,
        vec![json!("initial"), json!("a"), json!("b"), json!("c")]
    );
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_records_arbitrary_attribute() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    d.tap("[data-testid=\"phase-btn\"]").await.unwrap();
    let states = d
        .states("[data-testid=\"phase\"]", "data-phase")
        .await
        .unwrap();
    assert_eq!(states, vec![json!("idle"), json!("busy"), json!("done")]);
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_truncated_log_fails_tap() {
    let Some(mut d) = opened(true).await else {
        return;
    };
    let started = Instant::now();
    let err = d.tap(TOGGLE).await.unwrap_err();
    assert!(err.to_string().contains("bridge log truncated"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "truncation must fail at once"
    );
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_invalid_css_is_syntax_error() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    let err = d.count("[data-testid=").await.unwrap_err();
    let sel = err
        .downcast_ref::<SelectorError>()
        .expect("a SelectorError");
    assert_eq!(sel.kind, SelectorErrorKind::Syntax);
    d.close().await.unwrap();
}

/// H1 (130-18): a host call that loads no widget document returns promptly,
/// and the widget already open stays usable for every later step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_host_call_without_new_document_keeps_widget() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    let started = Instant::now();
    d.host_call("noop", &json!({})).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "a host call that loads no widget took {:?}",
        started.elapsed()
    );
    assert_eq!(d.count("[data-testid=\"card\"]").await.unwrap(), 3);
    d.tap(TOGGLE).await.unwrap();
    assert_eq!(
        d.states(TOGGLE, "data-state").await.unwrap(),
        vec![json!("unsaved"), json!("saving"), json!("saved")]
    );
    d.close().await.unwrap();
}

/// H1 (130-18): a host call that loads a new widget document checks `ready`
/// in it, and later steps read the NEW document, not the replaced one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_host_call_with_new_document_rechecks_ready() {
    let Some(mut d) = opened(false).await else {
        return;
    };
    d.tap(TOGGLE).await.unwrap();
    assert_eq!(
        d.states(TOGGLE, "data-state").await.unwrap().last(),
        Some(&json!("saved"))
    );
    d.host_call("refresh", &json!({})).await.unwrap();
    assert_eq!(
        d.states(TOGGLE, "data-state").await.unwrap(),
        vec![json!("unsaved")],
        "the driver is still reading the replaced document"
    );
    d.close().await.unwrap();
}

/// WR-05 (130-18): steps after `open` act on the live widget document and
/// never re-check `ready`, so a widget that drops (`view`) or duplicates
/// (`dup`) its ready element keeps working.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_later_ops_do_not_require_ready() {
    let label = "[data-testid=\"label\"]";
    let cards = "[data-testid=\"card\"]";
    let Some(mut d) = opened(false).await else {
        return;
    };
    d.tap("[data-testid=\"view\"]").await.unwrap();
    let started = Instant::now();
    assert_eq!(d.text(label).await.unwrap(), "Label text");
    assert_eq!(d.count(cards).await.unwrap(), 3);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "steps after a view change took {:?}",
        started.elapsed()
    );
    d.close().await.unwrap();

    let Some(mut d) = opened(false).await else {
        return;
    };
    d.tap("[data-testid=\"dup\"]").await.unwrap();
    let started = Instant::now();
    assert_eq!(d.count(cards).await.unwrap(), 3);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "a step after a duplicated ready element took {:?}",
        started.elapsed()
    );
    d.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_three_scenarios_leave_one_page() {
    let Some(mut d) = launch_for_tests().await else {
        return;
    };
    for _ in 0..3 {
        d.open_host(&stub_host_html(false)).await.unwrap();
        d.open("show", &json!({}), SHORTLIST).await.unwrap();
    }
    assert_eq!(d.open_page_count().await.unwrap(), 1);
    let started = Instant::now();
    d.close().await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
}

// ---------------------------------------------------------------------------
// 130-27: the ui_layout checks in real Chrome (G-130-R3-04). The stub frame is
// 640x480 with a 3 px border; each widget is opened with `show` and checked
// through `UiDriver::layout`.
// ---------------------------------------------------------------------------

/// Launch, open the stub host serving `widget` and open it with `ready`.
async fn opened_with(widget: &str, ready: &str) -> Option<ChromeUiDriver> {
    let mut d = launch_for_tests().await?;
    d.open_host(&stub_host_with(widget, false)).await.unwrap();
    d.open("show", &json!({}), ready).await.unwrap();
    Some(d)
}

/// The layout observation for `checks` over the whole widget document.
async fn layout_of(d: &mut ChromeUiDriver, checks: Vec<Value>) -> Value {
    let observed = d
        .layout(None, &LayoutSpec { checks })
        .await
        .expect("layout");
    assert!(observed["findings"].is_array(), "{observed}");
    observed
}

/// The findings of `observed` whose element names `needle`.
fn findings_naming<'v>(observed: &'v Value, needle: &str) -> Vec<&'v Value> {
    observed["findings"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter(|f| f["element"].as_str().unwrap_or("").contains(needle))
                .collect()
        })
        .unwrap_or_default()
}

const LAYOUT_ROOT: &str = "[data-testid=\"root\"]";

/// A button pushed 80 px past an `overflow: hidden` card, the same button in
/// an `overflow-x: auto` scroller, and a button 200 px left of the frame.
const CLIPPED_WIDGET: &str = r#"<!doctype html><html><body style="margin:8px">
<main data-testid="root">
  <div data-testid="card" style="width:200px;overflow:hidden">
    <div style="width:400px"><button data-testid="clipped" style="margin-left:160px;width:120px;box-sizing:border-box">Clipped</button></div>
  </div>
  <div data-testid="scroller" style="width:200px;overflow-x:auto">
    <div style="width:400px"><button data-testid="scrolled" style="margin-left:160px;width:120px;box-sizing:border-box">Scrolled</button></div>
  </div>
  <button data-testid="left" style="margin-left:-200px;width:120px;box-sizing:border-box">Left</button>
</main></body></html>"#;

/// G-130-R3-04 (130-27): `interactive_visible` finds the button an
/// `overflow: hidden` card cuts 80 px off and the one left of the frame, and
/// not the one inside an intentional scroller.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_layout_interactive_clipped() {
    let Some(mut d) = opened_with(CLIPPED_WIDGET, LAYOUT_ROOT).await else {
        return;
    };
    let observed = layout_of(&mut d, vec![json!({"check": "interactive_visible"})]).await;
    println!("chrome_driver_layout_interactive_clipped: {observed}");
    assert_eq!(observed["count"], 2, "{observed}");
    let clipped = findings_naming(&observed, "clipped");
    assert_eq!(clipped.len(), 1, "{observed}");
    assert_eq!(clipped[0]["check"], "interactive_visible");
    assert_eq!(clipped[0]["measured"], 80, "{observed}");
    assert_eq!(clipped[0]["limit"], 0, "{observed}");
    assert!(
        clipped[0]["detail"].as_str().unwrap_or("").contains("card"),
        "the detail names the clipping card: {observed}"
    );
    let left = findings_naming(&observed, "left");
    assert_eq!(left.len(), 1, "{observed}");
    assert_eq!(
        left[0]["measured"], 192,
        "8 px body margin - 200 px: {observed}"
    );
    assert!(
        findings_naming(&observed, "scrolled").is_empty(),
        "{observed}"
    );
    d.close().await.unwrap();
}

/// A 16x16 and a 48x48 button.
const TAP_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="root">
  <button data-testid="small" style="width:16px;height:16px;padding:0;border:0">s</button>
  <button data-testid="big" style="width:48px;height:48px;padding:0;border:0">Big</button>
</main></body></html>"#;

/// G-130-R3-04 (130-27): `tap_targets` reports only what is below the step's
/// own `min_tap_px`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_layout_tap_targets_threshold_is_explicit() {
    let Some(mut d) = opened_with(TAP_WIDGET, LAYOUT_ROOT).await else {
        return;
    };
    let observed = layout_of(
        &mut d,
        vec![json!({"check": "tap_targets", "min_tap_px": 24})],
    )
    .await;
    println!("chrome_driver_layout_tap_targets_threshold_is_explicit (24): {observed}");
    assert_eq!(observed["count"], 1, "{observed}");
    let small = &observed["findings"][0];
    assert!(
        small["element"].as_str().unwrap_or("").contains("small"),
        "{observed}"
    );
    assert_eq!(small["measured"], 16, "{observed}");
    assert_eq!(small["limit"], 24, "{observed}");
    let observed = layout_of(
        &mut d,
        vec![json!({"check": "tap_targets", "min_tap_px": 10})],
    )
    .await;
    println!("chrome_driver_layout_tap_targets_threshold_is_explicit (10): {observed}");
    assert_eq!(observed["count"], 0, "{observed}");
    d.close().await.unwrap();
}

/// A title of four 20 px lines, and the same text clamped to two lines.
const CLAMP_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="root">
  <p data-testid="title" style="line-height:20px;margin:0">one<br>two<br>three<br>four</p>
  <p data-testid="clamped" style="line-height:20px;margin:0;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden">one<br>two<br>three<br>four</p>
</main></body></html>"#;

/// G-130-R3-04 (130-27): `clamp` counts line boxes against the step's
/// `max_lines`, and a CSS line clamp keeps a title within it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_layout_clamp_max_lines() {
    let Some(mut d) = opened_with(CLAMP_WIDGET, LAYOUT_ROOT).await else {
        return;
    };
    let title = "[data-testid=\"title\"]";
    let clamped = "[data-testid=\"clamped\"]";
    let observed = layout_of(
        &mut d,
        vec![json!({"check": "clamp", "css": title, "max_lines": 2})],
    )
    .await;
    println!("chrome_driver_layout_clamp_max_lines (title, 2): {observed}");
    assert_eq!(observed["count"], 1, "{observed}");
    assert_eq!(observed["findings"][0]["check"], "clamp");
    assert_eq!(observed["findings"][0]["measured"], 4, "{observed}");
    assert_eq!(observed["findings"][0]["limit"], 2, "{observed}");
    let observed = layout_of(
        &mut d,
        vec![json!({"check": "clamp", "css": title, "max_lines": 4})],
    )
    .await;
    assert_eq!(observed["count"], 0, "max_lines 4: {observed}");
    let observed = layout_of(
        &mut d,
        vec![json!({"check": "clamp", "css": clamped, "max_lines": 2})],
    )
    .await;
    println!("chrome_driver_layout_clamp_max_lines (clamped, 2): {observed}");
    assert_eq!(observed["count"], 0, "a line-clamped title: {observed}");
    d.close().await.unwrap();
}

/// One icon-only button without a name, and controls named each other way.
const NAMES_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="root">
  <button data-testid="icon"><svg width="16" height="16"></svg></button>
  <button data-testid="text">Save</button>
  <button data-testid="aria" aria-label="Close"><svg width="16" height="16"></svg></button>
  <span id="lbl">Delete</span><button data-testid="labelledby" aria-labelledby="lbl"><svg width="16" height="16"></svg></button>
  <button data-testid="titled" title="Help"><svg width="16" height="16"></svg></button>
  <button data-testid="img"><img alt="Search" width="16" height="16" src="data:image/gif;base64,R0lGODlhAQABAAAAACw="></button>
  <label for="q">Query</label><input id="q" data-testid="labelled-input">
</main></body></html>"#;

/// G-130-R3-04 (130-27): `accessible_names` finds the unnamed icon button
/// and none of the controls named by text, aria-label, aria-labelledby,
/// title, an image's alt or a label.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_layout_accessible_names() {
    let Some(mut d) = opened_with(NAMES_WIDGET, LAYOUT_ROOT).await else {
        return;
    };
    let observed = layout_of(&mut d, vec![json!({"check": "accessible_names"})]).await;
    println!("chrome_driver_layout_accessible_names: {observed}");
    assert_eq!(observed["count"], 1, "{observed}");
    let icon = &observed["findings"][0];
    assert_eq!(icon["check"], "accessible_names");
    assert!(
        icon["element"].as_str().unwrap_or("").contains("icon"),
        "{observed}"
    );
    d.close().await.unwrap();
}

/// Every problem at once, a scrolled document and a widget script, for the
/// read-only check.
const EVERYTHING_WIDGET: &str = r#"<!doctype html><html><body style="margin:8px">
<main data-testid="root" style="height:1400px">
  <div data-testid="wide" style="width:900px;height:20px">wide</div>
  <div style="width:200px;overflow:hidden"><div style="width:400px"><button data-testid="clipped" style="margin-left:160px;width:120px">Clipped</button></div></div>
  <button data-testid="small" style="width:16px;height:16px;padding:0;border:0"><svg width="8" height="8"></svg></button>
  <p data-testid="title" style="line-height:20px;margin:0">one<br>two<br>three<br>four</p>
</main>
<script>window.scrollTo(37, 120);</script>
</body></html>"#;

/// G-130-R3-04 (130-27, T-130-108): a layout step with all five checks
/// leaves the widget document and its scroll position exactly as they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_driver_layout_leaves_widget_unchanged() {
    let Some(mut d) = opened_with(EVERYTHING_WIDGET, LAYOUT_ROOT).await else {
        return;
    };
    let snapshot = "[document.documentElement.outerHTML, window.scrollX, window.scrollY, \
                    document.activeElement ? document.activeElement.tagName : null, \
                    typeof window.pmcpLayout, typeof window.rootOverflow]";
    let before = d.widget_eval(snapshot).await.expect("snapshot before");
    assert_eq!(
        before[1], 37,
        "positive control: the widget scrolled: {before}"
    );
    assert_eq!(
        before[2], 120,
        "positive control: the widget scrolled: {before}"
    );
    assert_eq!(before[4], "undefined", "{before}");
    let observed = layout_of(
        &mut d,
        vec![
            json!({"check": "root_overflow"}),
            json!({"check": "interactive_visible"}),
            json!({"check": "tap_targets", "min_tap_px": 24}),
            json!({"check": "clamp", "css": "[data-testid=\"title\"]", "max_lines": 2}),
            json!({"check": "accessible_names"}),
        ],
    )
    .await;
    println!("chrome_driver_layout_leaves_widget_unchanged: {observed}");
    for check in [
        "root_overflow",
        "interactive_visible",
        "tap_targets",
        "clamp",
        "accessible_names",
    ] {
        assert!(
            observed["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["check"] == check),
            "positive control: {check} found something: {observed}"
        );
    }
    let wide = findings_naming(&observed, "wide");
    assert_eq!(
        wide.first().map(|f| f["check"].clone()),
        Some(json!("root_overflow")),
        "the scrolled document still names the wide block: {observed}"
    );
    assert_eq!(wide[0]["measured"], 908, "8 px margin + 900 px: {observed}");
    assert!(
        findings_naming(&observed, "body").is_empty(),
        "a scroll offset is not an overflow: {observed}"
    );
    let after = d.widget_eval(snapshot).await.expect("snapshot after");
    assert_eq!(before, after, "the layout step changed the widget");
    d.close().await.unwrap();
}
