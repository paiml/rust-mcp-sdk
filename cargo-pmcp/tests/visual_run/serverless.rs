//! G-130-R3-03 (130-24): server-less `test run` with no URL, widgets from disk.

use super::*;

// ---------------------------------------------------------------------------
// G-130-R3-03 (130-24): server-less runs. No URL, widgets from `--widgets-dir`
// or from an html file next to the scenario, and no MCP server at all.
// ---------------------------------------------------------------------------

/// A widget with no SDK of its own (the preview's wrapper injects the bridge)
/// that draws one `article[data-testid="card"]` per `structuredContent.items`
/// entry of a tool result and then sets `data-rendered`. Text only.
const CARDS_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="list"></main>
<script>
  const root = document.querySelector('[data-testid="list"]');
  window.addEventListener('message', (e) => {
    if (e.source !== window.parent) return;
    const m = e.data;
    if (!m || typeof m !== 'object') return;
    if (m.method !== 'ui/notifications/tool-result' && m.method !== 'ui/toolResult') return;
    const sc = m.params && typeof m.params === 'object' ? m.params.structuredContent : null;
    const items = sc && typeof sc === 'object' && Array.isArray(sc.items) ? sc.items : [];
    root.replaceChildren(...items.map((item) => {
      const card = document.createElement('article');
      card.setAttribute('data-testid', 'card');
      card.textContent = String(item);
      return card;
    }));
    root.setAttribute('data-rendered', '');
  });
</script></body></html>"#;

/// A server-less cards scenario: open `widget` with three items, then read
/// the third card's text.
fn cards_yaml(widget: &str) -> String {
    format!(
        "name: Cards without a server\nselectors:\n  list: '[data-testid=\"list\"][data-rendered]'\n  card: '[data-testid=\"card\"]:nth-of-type({{n}})'\nsetup:\n  - name: open\n    operation:\n      type: ui_open\n      widget: {widget}\n      result:\n        structuredContent:\n          items: [one, two, three]\n      ready: list\nsteps:\n  - name: third card\n    operation: {{ type: ui_observe_text, target: card, with: {{ n: 3 }} }}\n    assertions:\n      - {{ type: contains, path: text, value: three }}\n"
    )
}

/// G-130-R3-03: no URL, `--widgets-dir`: the widget comes from disk, the
/// result is synthetic, and the run passes with no MCP server at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_serverless_widgets_dir_renders() {
    let target = tempfile::tempdir().expect("temp target dir");
    let widgets = tempfile::tempdir().expect("temp widgets dir");
    write_file(widgets.path(), "cards.html", CARDS_WIDGET);
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(
        dir.path(),
        "cards.visual.yaml",
        &cards_yaml("ui://app/cards"),
    );
    let run = run_cli(
        serverless_args(Some(widgets.path()), &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["pass"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 2, "{report:#}");
    assert!(
        !warnings(&report)
            .iter()
            .any(|w| w.contains("runner setup failed")),
        "{report:#}"
    );
}

/// G-130-R3-03, T-130-101: with no URL a scenario that needs a server is
/// refused before any step, naming the step, and the run exits 2.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_serverless_refuses_server_step() {
    let target = tempfile::tempdir().expect("temp target dir");
    let widgets = tempfile::tempdir().expect("temp widgets dir");
    write_file(widgets.path(), "cards.html", CARDS_WIDGET);
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let yaml = format!(
        "{}  - name: call the shortlist tool\n    operation: {{ type: tool_call, tool: show_shortlist, arguments: {{}} }}\n",
        cards_yaml("ui://app/cards")
    );
    let file = write_file(dir.path(), "mixed.visual.yaml", &yaml);
    let run = run_cli(
        serverless_args(Some(widgets.path()), &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["exit_code"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 0, "{report:#}");
    assert!(
        warnings(&report)
            .iter()
            .any(|w| w.contains("needs an MCP server")
                && w.contains("call the shortlist tool")
                && w.contains("tool_call")),
        "{report:#}"
    );
}

/// G-130-R3-03: with no URL and no `--widgets-dir`, a `ui://` widget cannot
/// be served, so its scenario is refused and the run exits 2.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_serverless_uri_needs_widgets_dir() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(
        dir.path(),
        "cards.visual.yaml",
        &cards_yaml("ui://app/cards"),
    );
    let run = run_cli(
        serverless_args(None, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["executed"], 0, "{report:#}");
    assert!(
        warnings(&report)
            .iter()
            .any(|w| w.contains("needs --widgets-dir or a server URL")
                && w.contains("ui://app/cards")),
        "{report:#}"
    );
}

/// G-130-R3-03: with no URL and no server-less scenario, `test run` fails
/// exactly as before 130-24 (E/130-24-baseline-nourl.txt: exit 1, stderr
/// `Error: Either a URL or --server must be specified`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_no_url_without_serverless_scenario_keeps_error() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(
        dir.path(),
        "legacy.yaml",
        "name: Legacy one step\nsteps:\n  - name: call\n    operation:\n      type: tool_call\n      tool: show_shortlist\n      arguments: {}\n",
    );
    let run = run_cli(serverless_args(None, &file, &[]), target.path()).await;
    assert_eq!(run.code, 1, "{}", describe(&run));
    assert_eq!(run.stdout, "", "{}", describe(&run));
    // Only the error line is compared: with RUST_BACKTRACE set (the quality
    // gate sets it) anyhow appends a stack backtrace after it.
    assert_eq!(
        run.stderr.lines().next(),
        Some("Error: Either a URL or --server must be specified"),
        "{}",
        describe(&run)
    );
}

/// G-130-R5-05: a legacy scenario of only `wait` and `set_variable` steps
/// needs no server but has no UI step either, so with no URL `test run`
/// fails exactly as before Phase 130, for the file and for a folder holding
/// only that file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_no_url_legacy_wait_scenario_keeps_error() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(
        dir.path(),
        "legacy-wait.yaml",
        "name: Legacy wait only\nsteps:\n  - name: pause\n    operation: { type: wait, seconds: 0.01 }\n  - name: set x\n    operation: { type: set_variable, name: x, value: 1 }\n",
    );
    for scenarios in [file.as_path(), dir.path()] {
        let run = run_cli(serverless_args(None, scenarios, &[]), target.path()).await;
        assert_eq!(run.code, 1, "{}", describe(&run));
        assert_eq!(run.stdout, "", "{}", describe(&run));
        // Only the first line: RUST_BACKTRACE may append a backtrace.
        assert_eq!(
            run.stderr.lines().next(),
            Some("Error: Either a URL or --server must be specified"),
            "{}",
            describe(&run)
        );
    }
}

/// G-130-R3-03: a `widget` may be an html file next to the scenario; with no
/// URL and no `--widgets-dir` it renders from that file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_widget_path_form_renders() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    std::fs::create_dir(dir.path().join("widgets")).expect("mkdir widgets");
    write_file(&dir.path().join("widgets"), "cards.html", CARDS_WIDGET);
    let file = write_file(
        dir.path(),
        "cards.visual.yaml",
        &cards_yaml("widgets/cards.html"),
    );
    let run = run_cli(
        serverless_args(None, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["pass"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 2, "{report:#}");
}

/// G-130-R3-03: a widget file that does not exist makes the scenario
/// unusable (exit 2), naming the resolved path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_widget_path_missing_exits_2() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(
        dir.path(),
        "cards.visual.yaml",
        &cards_yaml("widgets/cards.html"),
    );
    let run = run_cli(
        serverless_args(None, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["executed"], 0, "{report:#}");
    let resolved = dir.path().join("widgets/cards.html").display().to_string();
    assert!(
        warnings(&report)
            .iter()
            .any(|w| w.contains("could not be used") && w.contains(&resolved)),
        "{report:#}"
    );
}

/// G-130-R3-03: the Podcast Coach harness states, shipped as a fixture,
/// render and pass in real Chrome from one scenario file and one widget file,
/// with no MCP server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_episode_states_serverless() {
    let target = tempfile::tempdir().expect("temp target dir");
    let fixtures = manifest_dir().join("examples/fixtures/visual");
    let run = run_cli(
        serverless_args(
            Some(&fixtures.join("widgets")),
            &fixtures.join("episode-states.visual.yaml"),
            &["--format", "json"],
        ),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["pass"], 22, "{report:#}");
    assert_eq!(report["totals"]["fail"], 0, "{report:#}");
    assert_eq!(report["totals"]["selector_error"], 0, "{report:#}");
    assert_eq!(report["totals"]["executed"], 22, "{report:#}");
    let steps = statuses(&report);
    assert_eq!(steps.len(), 22, "{report:#}");
    assert!(
        steps.iter().all(|(_, status)| status == "pass"),
        "{steps:?}"
    );
    assert!(
        !warnings(&report).iter().any(|w| w.contains("data-testid")),
        "{report:#}"
    );
}

/// A server-less scenario at 320 px, dark and right to left, that opens the
/// shipped probe widget and reads what it sees.
const PROBE_ENV_YAML: &str = r#"name: Probe environment
viewport: { width: 320 }
theme: dark
dir: rtl
selectors:
  probe: '[data-testid="probe"][data-rendered]'
steps:
  - name: open the probe
    operation:
      type: ui_open
      widget: ui://app/probe
      result: { structuredContent: {} }
      ready: probe
  - name: width
    operation: { type: ui_observe_attr, target: probe, attr: data-width }
    assertions:
      - { type: equals, path: value, value: "320" }
  - name: theme
    operation: { type: ui_observe_attr, target: probe, attr: data-theme }
    assertions:
      - { type: equals, path: value, value: dark }
  - name: direction
    operation: { type: ui_observe_attr, target: probe, attr: data-dir }
    assertions:
      - { type: equals, path: value, value: rtl }
"#;

/// G-130-R3-01/02 (130-25): a scenario's `viewport`, `theme` and `dir` reach
/// the widget in real Chrome with no MCP server: the probe widget sees a
/// 320 px frame, the dark theme and right-to-left text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_scenario_environment_serverless() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "probe.visual.yaml", PROBE_ENV_YAML);
    let widgets = manifest_dir().join("examples/fixtures/visual/widgets");
    let run = run_cli(
        serverless_args(Some(&widgets), &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["pass"], 4, "{report:#}");
    assert_eq!(report["totals"]["executed"], 4, "{report:#}");
}
