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
use mcp_tester::visual_core::{EntryKind, SelectorError, SelectorErrorKind, UiDriver};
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
    let widget = serde_json::to_string(WIDGET).unwrap().replace("</", "<\\/");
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
