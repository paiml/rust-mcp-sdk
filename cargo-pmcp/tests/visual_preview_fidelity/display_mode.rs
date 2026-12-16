//! G-130-R5-08 (130-39): full screen can be left by a visible exit control, by Escape in the host page and by Escape inside the widget, each exactly as choosing Inline in the display-mode select does.

use super::*;

/// A plain widget (the preview's wrapper App does its handshake): a
/// `main[data-testid="dm"]` present at load.
const DM_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="dm">display mode</main>
</body></html>"#;

/// The plain widget's ready selector.
const DM_READY: &str = r#"[data-testid="dm"]"#;

/// A plain widget that handles Escape itself: its document `keydown`
/// handler calls `preventDefault()` on Escape and counts each one in
/// `data-escaped` on its root.
const DM_ESC_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="dm-esc">handles escape</main>
<script>
  (function () {
    const root = document.querySelector('[data-testid="dm-esc"]');
    document.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      root.setAttribute('data-escaped', String(Number(root.getAttribute('data-escaped') || '0') + 1));
    });
  })();
</script>
</body></html>"#;

/// The Escape-handling widget's root and ready selector.
const DM_ESC_ROOT: &str = r#"[data-testid="dm-esc"]"#;

/// A widget that brings its own ext-apps App (the 130-31 own-App pattern):
/// the CDN import makes the wrapper skip its own App (`bridgeScript` is
/// empty) and the import map redirects the import to the bundled runtime.
/// `data-rendered` is set once its App has connected.
const DM_OWN_APP_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="dm-own">own app</main>
<script type="module">
  import { App } from 'https://esm.sh/@modelcontextprotocol/ext-apps@1.7.5';
  const app = new App({ name: 'dm-own', version: '1.0.0' });
  await app.connect();
  document.querySelector('[data-testid="dm-own"]').setAttribute('data-rendered', '');
</script>
</body></html>"#;

/// The own-App widget's ready selector (its App connected).
const DM_OWN_READY: &str = r#"[data-testid="dm-own"][data-rendered]"#;

/// A server-less `mode` preview (a dead MCP URL) serving [`DM_WIDGET`] as
/// `ui://app/dm`, [`DM_ESC_WIDGET`] as `ui://app/dm-esc` and
/// [`DM_OWN_APP_WIDGET`] as `ui://app/dm-own` from a temporary
/// `widgets_dir`. The directory lives as long as the returned guard.
async fn dm_preview(mode: PreviewMode) -> Option<(tempfile::TempDir, ChromeUiDriver)> {
    let dir = tempfile::tempdir().expect("temp widgets dir");
    for (name, html) in [
        ("dm", DM_WIDGET),
        ("dm-esc", DM_ESC_WIDGET),
        ("dm-own", DM_OWN_APP_WIDGET),
    ] {
        std::fs::write(dir.path().join(format!("{name}.html")), html).expect("write a widget");
    }
    let (_url, driver) = boot_preview_with(PreviewConfig {
        mcp_url: "http://127.0.0.1:9/mcp".into(),
        port: 0,
        mode,
        widgets_dir: Some(dir.path().to_path_buf()),
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await?;
    Some((dir, driver))
}

/// Render `ui://app/<name>` with an empty synthetic result.
async fn open_dm(driver: &mut ChromeUiDriver, name: &str, ready: &str) {
    driver
        .open_synthetic(
            &synthetic(
                &format!("ui://app/{name}"),
                json!({}),
                SyntheticDelivery::Result(json!({"structuredContent": {}})),
            ),
            ready,
        )
        .await
        .unwrap_or_else(|e| panic!("open ui://app/{name}: {e:#}"));
}

/// The JS that finds the element at the centre of `css`'s bounding
/// rectangle (`hit`, or `null` when `css` matches nothing) and describes it:
/// the hit's tag and id, then every ancestor with an id, innermost first,
/// e.g. `iframe#widget-frame < #widget-container`.
fn centre_hit_js(css: &str) -> String {
    format!(
        "const el = document.querySelector({}); \
         const r = el ? el.getBoundingClientRect() : null; \
         const hit = r ? document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) : null; \
         const describe = (n) => {{ if (!n) return 'none'; \
           const parts = [n.tagName.toLowerCase() + (n.id ? '#' + n.id : '')]; \
           for (let p = n.parentElement; p; p = p.parentElement) if (p.id) parts.push('#' + p.id); \
           return parts.join(' < '); }};",
        json!(css)
    )
}

/// What `document.elementFromPoint` returns at the centre of `css`.
async fn centre_hit(driver: &ChromeUiDriver, css: &str) -> String {
    let js = format!(
        "(() => {{ {} return describe(hit); }})()",
        centre_hit_js(css)
    );
    let v = driver
        .host_eval(&js)
        .await
        .expect("hit-test a host element");
    v.as_str().unwrap_or_default().to_string()
}

/// Click the element `document.elementFromPoint` returns at the centre of
/// `css` (what a user's click there reaches) and return its description.
async fn click_at_centre(driver: &ChromeUiDriver, css: &str) -> String {
    let js = format!(
        "(() => {{ {} if (hit) hit.click(); return describe(hit); }})()",
        centre_hit_js(css)
    );
    let v = driver
        .host_eval(&js)
        .await
        .expect("click at a centre point");
    v.as_str().unwrap_or_default().to_string()
}

/// Choose `mode` in the display-mode select the way a user does: set its
/// value and dispatch `change`.
async fn choose_display_mode(driver: &ChromeUiDriver, mode: &str) {
    driver
        .host_eval(&format!(
            "(() => {{ const s = document.getElementById('display-mode'); s.value = {}; \
             s.dispatchEvent(new Event('change', {{ bubbles: true }})); return true; }})()",
            json!(mode)
        ))
        .await
        .expect("choose a display mode");
}

/// The JS of an untrusted Escape keydown dispatched on the focused element
/// (the body when nothing is focused); answers `{ target, prevented }`.
const ESCAPE_JS: &str = "(() => { const t = document.activeElement || document.body; \
     const ev = new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true, cancelable: true }); \
     t.dispatchEvent(ev); return { target: t.tagName, prevented: ev.defaultPrevented }; })()";

/// The bridge log's current last seq.
async fn last_seq(driver: &ChromeUiDriver) -> u64 {
    driver
        .host_eval("window.previewRuntime.automation.lastSeq()")
        .await
        .expect("read the last seq")
        .as_u64()
        .unwrap_or(0)
}

/// Every outgoing (host-to-widget) message logged after `seq`, as
/// `{ method, displayMode }` (`displayMode` from the globals or the params,
/// `null` when neither carries one).
async fn display_messages_since(driver: &ChromeUiDriver, seq: u64) -> Vec<Value> {
    let v = driver
        .host_eval(&format!(
            "window.previewRuntime.automation.since({seq}).entries.filter((e) => !e.incoming) \
             .map((e) => {{ const r = e.raw || {{}}; \
               const g = (r.globals && r.globals.displayMode) ?? (r.params && r.params.displayMode); \
               return {{ method: e.method, displayMode: g ?? null }}; }})"
        ))
        .await
        .expect("read the outgoing messages");
    v.as_array().cloned().unwrap_or_default()
}

/// The number of `displayModeChange` events in the host events log.
async fn display_mode_changes(driver: &ChromeUiDriver) -> usize {
    host_event_types(driver)
        .await
        .expect("read the host events log")
        .iter()
        .filter(|t| *t == "displayModeChange")
        .count()
}

/// The host's display-mode state: the container's `fullscreen` class, the
/// select's value and the runtime's mode.
async fn display_state(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "({ fullscreen: document.getElementById('widget-container').classList.contains('fullscreen'), \
                select: document.getElementById('display-mode').value, \
                runtime: window.previewRuntime.displayMode })",
        )
        .await
        .expect("read the display-mode state")
}

/// Wait until the host's runtime display mode is `mode` (or the timeout).
async fn wait_display_mode(driver: &ChromeUiDriver, mode: &str) -> Value {
    wait_host(driver, "window.previewRuntime.displayMode", |v| v == mode).await
}

/// Fail unless the host is back in Inline: no `fullscreen` class, the select
/// reads `inline`, the runtime's mode is `inline`, the point at the select's
/// centre is the select itself, and the exit control is not rendered.
async fn assert_inline(driver: &ChromeUiDriver, case: &str) {
    let state = display_state(driver).await;
    assert_eq!(
        state,
        json!({ "fullscreen": false, "select": "inline", "runtime": "inline" }),
        "{case}: the preview did not return to Inline"
    );
    let hit = centre_hit(driver, "#display-mode").await;
    assert!(
        hit.starts_with("select#display-mode"),
        "{case}: the display-mode select is not hit-testable at its centre: {hit}"
    );
    let shown = driver
        .host_eval(
            "(() => { const b = document.getElementById('fullscreen-exit'); \
             return !!b && b.getClientRects().length > 0; })()",
        )
        .await
        .expect("read the exit control");
    assert_eq!(
        shown,
        json!(false),
        "{case}: the exit control is still shown in Inline"
    );
}

/// From Inline, go to Fullscreen and back with the select, and return the
/// outgoing messages the select's Inline produced: the reference every
/// other way out must match.
async fn inline_reference(driver: &ChromeUiDriver) -> Vec<Value> {
    choose_display_mode(driver, "fullscreen").await;
    let seq = last_seq(driver).await;
    choose_display_mode(driver, "inline").await;
    let reference = display_messages_since(driver, seq).await;
    assert!(
        !reference.is_empty()
            && reference
                .iter()
                .all(|m| m["displayMode"] == json!("inline")),
        "positive control: choosing Inline in the select must tell the widget displayMode \
         inline: {reference:?}"
    );
    reference
}

/// Choose Fullscreen in the select and assert the trap this gap is about:
/// the point at the select's centre is now inside `#widget-container`.
async fn enter_fullscreen(driver: &ChromeUiDriver, case: &str) {
    choose_display_mode(driver, "fullscreen").await;
    let state = display_state(driver).await;
    assert_eq!(
        state,
        json!({ "fullscreen": true, "select": "fullscreen", "runtime": "fullscreen" }),
        "{case}: the select did not enter Fullscreen"
    );
    let hit = centre_hit(driver, "#display-mode").await;
    assert!(
        hit.contains("#widget-container"),
        "{case}: precondition: in Fullscreen the select's centre must be covered by the \
         full-screen container, found {hit}"
    );
}

/// Fail unless the outgoing messages after `seq` equal `reference` (the
/// select's Inline) and one more `displayModeChange` was logged than
/// `changes_before`.
async fn assert_same_as_select(
    driver: &ChromeUiDriver,
    seq: u64,
    reference: &[Value],
    changes_before: usize,
    case: &str,
) {
    let sent = display_messages_since(driver, seq).await;
    assert_eq!(
        sent, reference,
        "{case}: leaving full screen must send what choosing Inline in the select sends"
    );
    assert_eq!(
        display_mode_changes(driver).await,
        changes_before + 1,
        "{case}: one displayModeChange event must be logged"
    );
}

/// G-130-R5-08 (130-39): in Fullscreen the select is covered; the exit
/// control is shown above the frame (never over it) and is what a click at
/// its centre reaches; clicking it returns to Inline exactly as the select
/// does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn fullscreen_exit_control_returns_inline() {
    let Some((_dir, mut driver)) = dm_preview(PreviewMode::Standard).await else {
        return;
    };
    open_dm(&mut driver, "dm", DM_READY).await;
    let reference = inline_reference(&driver).await;
    enter_fullscreen(&driver, "exit control").await;

    let layout = driver
        .host_eval(
            "(() => { const b = document.getElementById('fullscreen-exit'); \
             const bar = document.getElementById('fullscreen-bar'); \
             const f = document.getElementById('widget-frame').getBoundingClientRect(); \
             if (!b || !bar) return { exists: false }; \
             const br = bar.getBoundingClientRect(); const xr = b.getBoundingClientRect(); \
             const overlap = br.left < f.right && f.left < br.right && br.top < f.bottom && f.top < br.bottom; \
             return { exists: true, visible: xr.width > 0 && xr.height > 0 \
                        && getComputedStyle(b).visibility === 'visible', \
                      overlap, frameHeight: f.height }; })()",
        )
        .await
        .expect("read the full-screen layout");
    assert_eq!(
        layout["exists"],
        json!(true),
        "Fullscreen has no #fullscreen-bar / #fullscreen-exit: the user is trapped"
    );
    assert!(
        layout["visible"] == json!(true)
            && layout["overlap"] == json!(false)
            && layout["frameHeight"].as_f64().unwrap_or(0.0) > 0.0,
        "the exit control must be visible, outside the frame, and leave the frame a height: \
         {layout}"
    );
    let hit = centre_hit(&driver, "#fullscreen-exit").await;
    assert!(
        hit.starts_with("button#fullscreen-exit"),
        "the exit control is not the element at its own centre: {hit}"
    );

    let changes = display_mode_changes(&driver).await;
    let seq = last_seq(&driver).await;
    let clicked = click_at_centre(&driver, "#fullscreen-exit").await;
    assert!(clicked.starts_with("button#fullscreen-exit"), "{clicked}");
    assert_inline(&driver, "exit control").await;
    assert_same_as_select(&driver, seq, &reference, changes, "exit control").await;
    close_checked(driver).await;
}

/// G-130-R5-08 (130-39): with focus in the host page, Escape returns from
/// Fullscreen to Inline exactly as the select does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn fullscreen_escape_returns_inline() {
    let Some((_dir, mut driver)) = dm_preview(PreviewMode::Standard).await else {
        return;
    };
    open_dm(&mut driver, "dm", DM_READY).await;
    let reference = inline_reference(&driver).await;
    enter_fullscreen(&driver, "host Escape").await;

    let changes = display_mode_changes(&driver).await;
    let seq = last_seq(&driver).await;
    let esc = driver
        .host_eval(ESCAPE_JS)
        .await
        .expect("press Escape in the host");
    wait_display_mode(&driver, "inline").await;
    assert_inline(&driver, &format!("host Escape ({esc})")).await;
    assert_same_as_select(&driver, seq, &reference, changes, "host Escape").await;
    close_checked(driver).await;
}

/// Press Escape inside the widget document and return `{ target, prevented }`.
async fn widget_escape(driver: &mut ChromeUiDriver) -> Value {
    driver
        .widget_eval(ESCAPE_JS)
        .await
        .expect("press Escape in the widget")
}

/// G-130-R5-08 (130-39): Escape inside a plain widget returns from
/// Fullscreen to Inline exactly as the select does. A widget that handles
/// Escape itself (`preventDefault`) keeps Fullscreen, and the exit control
/// still works afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn fullscreen_escape_from_widget_returns_inline() {
    let Some((_dir, mut driver)) = dm_preview(PreviewMode::Standard).await else {
        return;
    };
    open_dm(&mut driver, "dm", DM_READY).await;
    let reference = inline_reference(&driver).await;
    enter_fullscreen(&driver, "widget Escape").await;
    let changes = display_mode_changes(&driver).await;
    let seq = last_seq(&driver).await;
    let esc = widget_escape(&mut driver).await;
    wait_display_mode(&driver, "inline").await;
    assert_inline(&driver, &format!("widget Escape ({esc})")).await;
    assert_same_as_select(&driver, seq, &reference, changes, "widget Escape").await;

    // A widget that handles Escape keeps full screen.
    open_dm(&mut driver, "dm-esc", DM_ESC_ROOT).await;
    enter_fullscreen(&driver, "handled Escape").await;
    let esc = widget_escape(&mut driver).await;
    assert_eq!(
        esc["prevented"],
        json!(true),
        "positive control: the widget's own handler must prevent Escape"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let escaped = driver
        .attr(DM_ESC_ROOT, "data-escaped")
        .await
        .expect("read data-escaped");
    assert_eq!(escaped, json!("1"), "the widget's Escape handler ran once");
    assert_eq!(
        display_state(&driver).await,
        json!({ "fullscreen": true, "select": "fullscreen", "runtime": "fullscreen" }),
        "a widget that handles Escape itself must keep Fullscreen"
    );
    let clicked = click_at_centre(&driver, "#fullscreen-exit").await;
    assert!(clicked.starts_with("button#fullscreen-exit"), "{clicked}");
    assert_inline(&driver, "exit control after a handled Escape").await;
    close_checked(driver).await;
}

/// G-130-R5-08 (130-39, plan-check W2): the Escape forwarder is in every
/// widget document, so Escape inside a widget that brings its own App (the
/// wrapper's App, `bridgeScript`, is skipped) also leaves full screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn fullscreen_escape_from_own_app_widget_returns_inline() {
    let Some((_dir, mut driver)) = dm_preview(PreviewMode::Standard).await else {
        return;
    };
    open_dm(&mut driver, "dm-own", DM_OWN_READY).await;
    let doc = driver
        .host_eval(
            "(() => { const s = document.getElementById('widget-frame').srcdoc || ''; \
             return { wrapperApp: s.includes(\"name: 'PreviewWidget'\"), \
                      forwarder: s.includes('preview/escape-key'), \
                      ownApp: s.includes('dm-own') }; })()",
        )
        .await
        .expect("read the widget document");
    assert_eq!(
        doc,
        json!({ "wrapperApp": false, "forwarder": true, "ownApp": true }),
        "positive control: an own-App widget document has no wrapper App but has the \
         Escape forwarder"
    );
    enter_fullscreen(&driver, "own-App widget Escape").await;
    let esc = widget_escape(&mut driver).await;
    wait_display_mode(&driver, "inline").await;
    assert_inline(&driver, &format!("own-App widget Escape ({esc})")).await;
    close_checked(driver).await;
}

/// G-130-R5-08 (130-39, plan-check W2): Escape inside a widget in ChatGPT
/// mode (the `window.openai` stub in force) leaves full screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn fullscreen_escape_from_widget_chatgpt_mode_returns_inline() {
    let Some((_dir, mut driver)) = dm_preview(PreviewMode::ChatGpt).await else {
        return;
    };
    open_dm(&mut driver, "dm", DM_READY).await;
    let stub = driver
        .widget_eval("typeof window.openai")
        .await
        .expect("read window.openai");
    assert_eq!(
        stub,
        json!("object"),
        "positive control: ChatGPT mode installs the openai stub"
    );
    enter_fullscreen(&driver, "ChatGPT-mode widget Escape").await;
    let esc = widget_escape(&mut driver).await;
    wait_display_mode(&driver, "inline").await;
    assert_inline(&driver, &format!("ChatGPT-mode widget Escape ({esc})")).await;
    close_checked(driver).await;
}
