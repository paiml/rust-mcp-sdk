//! 130-29: the synthetic-result panel, the server-less preview page and the URL path's session start.

use super::*;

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
