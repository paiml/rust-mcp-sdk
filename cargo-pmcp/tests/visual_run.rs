//! Binary-level tests of `cargo pmcp test run` on the visual path (Phase 130, plan 07).
//!
//! Each test starts its OWN shortlist fixture in-process on a free port, then
//! spawns the real `cargo-pmcp` binary against it from a blocking task. The
//! binary boots mcp-preview in-process and launches Chrome itself.
//!
//! Chrome gating (130-06): when the binary reports that Chrome could not be
//! launched, a test prints `SKIP: no Chrome` and returns, unless `CI` or
//! `PMCP_VISUAL_REQUIRE_CHROME` is set, in which case it fails.

// Why: the fixture module is shared with the visual_shortlist example, and each
// mount site uses a different subset of its items.
#[allow(dead_code)]
#[path = "../examples/fixtures/visual/fixture_server.rs"]
mod fixture_server;

use std::path::{Path, PathBuf};
use std::process::Command;

use fixture_server::{start_fixture, FailMode, Fixture, SAVE_FAILURE_TEXT};
use serde_json::Value;

/// What one run of the binary produced.
struct CliRun {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Save delay for the fixture, long enough for the widget's `saving` state.
const SAVE_DELAY_MS: u64 = 250;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The canonical W6-W8 scenario shipped with the fixture.
fn w6_w8() -> PathBuf {
    manifest_dir().join("examples/fixtures/visual/shortlist-w6-w8.visual.yaml")
}

/// Run the binary with `args`, with `target_dir` as `CARGO_TARGET_DIR`.
async fn run_cli(args: Vec<String>, target_dir: &Path) -> CliRun {
    let target = target_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_cargo-pmcp"))
            .args(&args)
            .env("CARGO_TARGET_DIR", &target)
            .output()
            .expect("spawn cargo-pmcp");
        CliRun {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    })
    .await
    .expect("join the cargo-pmcp run")
}

/// `test run {fixture url} --scenarios {path}` plus `extra`.
fn run_args(fixture: &Fixture, scenarios: &Path, extra: &[&str]) -> Vec<String> {
    url_args(&fixture.url, scenarios, extra)
}

/// `test run {url} --scenarios {path}` plus `extra`.
fn url_args(url: &str, scenarios: &Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "test".to_string(),
        "run".to_string(),
        url.to_string(),
        "--scenarios".to_string(),
        scenarios.display().to_string(),
    ];
    args.extend(extra.iter().map(|s| (*s).to_string()));
    args
}

/// True (after printing SKIP) when the run could not launch Chrome and Chrome
/// is not required; panics when it is required.
fn skipped_without_chrome(run: &CliRun) -> bool {
    let all = format!("{}{}", run.stdout, run.stderr);
    if !all.contains("runner setup failed: chrome") {
        return false;
    }
    if mcp_tester::visual::chrome_required() {
        panic!("Chrome is required but could not be launched:\n{all}");
    }
    println!("SKIP: no Chrome; set PMCP_VISUAL_REQUIRE_CHROME=1 to fail instead");
    true
}

/// Every JSON value on stdout; json mode must produce exactly one.
fn json_values(stdout: &str) -> Vec<Value> {
    serde_json::Deserializer::from_str(stdout)
        .into_iter::<Value>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|e| panic!("stdout is not a JSON stream ({e}):\n{stdout}"))
}

/// The one JSON report on stdout.
fn single_report(run: &CliRun) -> Value {
    let values = json_values(&run.stdout);
    assert_eq!(
        values.len(),
        1,
        "expected ONE JSON document\n{}",
        describe(run)
    );
    values.into_iter().next().unwrap()
}

/// Write `body` to `dir/name`.
fn write_file(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write scenario");
    path
}

/// The step directories under a run dir: `{run_dir}/{SS}-*/{NN}-*`.
fn step_dirs(run_dir: &Path) -> Vec<PathBuf> {
    let Ok(scenarios) = std::fs::read_dir(run_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = scenarios
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .flat_map(|p| std::fs::read_dir(p).into_iter().flatten())
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// The W6-W8 selectors, for derived scenarios.
const SELECTORS: &str = r#"selectors:
  shortlist: '[data-testid="shortlist"][data-rendered]'
  title: '[data-testid="card"]:nth-of-type({n}) [data-testid="card-title"]'
  toggle: '[data-testid="card"]:nth-of-type({n}) [data-testid="save-toggle"]'
  status: '[data-testid="card"]:nth-of-type({n}) [data-testid="card-status"]'
"#;

/// The control-A scenario: open, tap toggle 1, and the status text names the
/// server's failure.
fn control_a_yaml() -> String {
    format!(
        "name: Control A\n{SELECTORS}setup:\n  - name: open\n    operation: {{ type: ui_open, tool: show_shortlist, arguments: {{}}, ready: shortlist }}\nsteps:\n  - name: tap toggle 1\n    operation: {{ type: ui_tap, target: toggle, with: {{ n: 1 }} }}\n  - name: status 1\n    operation: {{ type: ui_observe_text, target: status, with: {{ n: 1 }} }}\n    assertions:\n      - {{ type: contains, path: text, value: \"{SAVE_FAILURE_TEXT}\" }}\n"
    )
}

/// The W6-W8 file with its `toggle` selector line replaced.
fn w6_w8_with_toggle(css: &str) -> String {
    let original = std::fs::read_to_string(w6_w8()).expect("read W6-W8");
    let line = r#"  toggle: '[data-testid="card"]:nth-of-type({n}) [data-testid="save-toggle"]'"#;
    assert_eq!(
        original.matches(line).count(),
        1,
        "the W6-W8 toggle line moved"
    );
    original.replace(line, &format!("  toggle: '{css}'"))
}

/// Step statuses of the first scenario in a report, by step name.
fn statuses(report: &Value) -> Vec<(String, String)> {
    report["scenarios"][0]["step_results"]
        .as_array()
        .expect("step_results")
        .iter()
        .map(|s| {
            (
                s["step_name"].as_str().unwrap_or_default().to_string(),
                s["status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Run `yaml` (written as `name` in a temp dir) against `fixture` in json mode.
async fn run_json(fixture: &Fixture, name: &str, yaml: &str) -> Option<(CliRun, Value)> {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), name, yaml);
    let run = run_cli(
        run_args(fixture, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return None;
    }
    let report = single_report(&run);
    Some((run, report))
}

async fn control_a(mode: FailMode) {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    fixture.state.set_fail_mode(mode);
    let Some((run, report)) = run_json(&fixture, "control-a.visual.yaml", &control_a_yaml()).await
    else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(report["totals"]["pass"], 3, "{report:#}");
    assert_eq!(report["totals"]["executed"], 3);
    assert_eq!(fixture.state.calls_to("save_episode").len(), 1);
}

fn describe(run: &CliRun) -> String {
    format!(
        "exit {}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        run.code, run.stdout, run.stderr
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_w6_w8_passes() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let run = run_cli(run_args(&fixture, &w6_w8(), &[]), target.path()).await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert!(
        run.stdout.contains("totals: 11 passed, 0 failed, 0 selector errors, 0 blocked, 4 real-host-only, 11 executed"),
        "{}",
        describe(&run)
    );
    assert!(
        run.stdout.contains("4 steps need a real host"),
        "{}",
        describe(&run)
    );
    let saves = fixture.state.calls_to("save_episode");
    let ids: Vec<&str> = saves
        .iter()
        .filter_map(|c| c.args.get("id").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(
        ids,
        ["ep-1", "ep-2"],
        "one save from the widget tap (ep-1) and one from the model_turn preview_script (ep-2)"
    );
}

/// G-130-R3-03 (130-23): a `ui_open` with `widget` and a synthetic `result`
/// renders the fixture's widget with that result and calls no tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_synthetic_result_renders_without_tool_call() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = format!(
        "name: Synthetic shortlist\n{SELECTORS}setup:\n  - name: open\n    operation:\n      type: ui_open\n      widget: ui://app/shortlist\n      result:\n        structuredContent:\n          episodes:\n            - {{ id: s-1, title: Synthetic One }}\n            - {{ id: s-2, title: Synthetic Two }}\n      ready: shortlist\nsteps:\n  - name: title 2\n    operation: {{ type: ui_observe_text, target: title, with: {{ n: 2 }} }}\n    assertions:\n      - {{ type: contains, path: text, value: Synthetic Two }}\n"
    );
    let Some((run, report)) = run_json(&fixture, "synthetic.visual.yaml", &yaml).await else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(report["totals"]["pass"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 2, "{report:#}");
    assert_eq!(
        statuses(&report),
        [
            ("open".to_string(), "pass".to_string()),
            ("title 2".to_string(), "pass".to_string())
        ],
        "{report:#}"
    );
    let shows = fixture.state.calls_to("show_shortlist");
    assert!(
        shows.is_empty(),
        "a synthetic result must not call the tool: {shows:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_json_stdout_is_single_document() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let args = run_args(&fixture, &w6_w8(), &["--format", "json"]);
    let run = run_cli(args, target.path()).await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["schema_version"], "1");
    assert_eq!(report["totals"]["pass"], 11, "{report:#}");
    assert_eq!(report["totals"]["real_host_only"], 4);
    assert_eq!(report["totals"]["executed"], 11);
    assert_eq!(report["exit_code"], 0);
    assert!(!run.stdout.contains("Running MCP server tests"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_artifacts_on_failure_only() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");

    let healthy = run_cli(
        run_args(&fixture, &w6_w8(), &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&healthy) {
        return;
    }
    assert_eq!(healthy.code, 0, "{}", describe(&healthy));
    let report = single_report(&healthy);
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    assert!(
        run_dir.starts_with(target.path().join("pmcp-visual")),
        "{run_dir:?}"
    );
    assert!(
        step_dirs(&run_dir).is_empty(),
        "a passing run wrote evidence: {:?}",
        step_dirs(&run_dir)
    );

    // A fresh fixture: the first run saved episodes, and server state persists
    // across runs (the runner never restarts the server, D-08).
    let fresh = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let always = run_cli(
        run_args(
            &fresh,
            &w6_w8(),
            &["--format", "json", "--artifacts", "always"],
        ),
        target.path(),
    )
    .await;
    assert_eq!(always.code, 0, "{}", describe(&always));
    let report = single_report(&always);
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    let dirs = step_dirs(&run_dir);
    assert_eq!(
        dirs.len(),
        11,
        "one evidence directory per executed step: {dirs:?}"
    );
    for dir in &dirs {
        for file in ["widget.png", "widget.html", "bridge.json", "states.json"] {
            assert!(dir.join(file).is_file(), "{} lacks {file}", dir.display());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_parse_error_exits_2() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let bad = write_file(
        dir.path(),
        "unknown-op.yaml",
        "name: unknown op\nsteps:\n  - name: swipe\n    operation: { type: ui_swipe }\n",
    );
    let run = run_cli(
        run_args(&fixture, &bad, &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["exit_code"], 2);
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("unknown-op.yaml"), "{warnings}");
    assert!(run.stderr.contains("unknown-op.yaml"), "{}", describe(&run));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_help_lists_flags() {
    let target = tempfile::tempdir().expect("temp target dir");
    let run = run_cli(
        vec!["test".into(), "run".into(), "--help".into()],
        target.path(),
    )
    .await;
    assert_eq!(run.code, 0, "{}", describe(&run));
    for flag in [
        "--format",
        "--headed",
        "--artifacts",
        "--unsandboxed-widget",
        "--chrome-no-sandbox",
        "--widgets-dir",
        "--strict",
    ] {
        assert!(
            run.stdout.contains(flag),
            "help lacks {flag}\n{}",
            run.stdout
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_malformed_visual_file_pretty_exits_2() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let broken = write_file(
        dir.path(),
        "broken.visual.yaml",
        "name: [unclosed\nsteps: {\n",
    );
    let run = run_cli(run_args(&fixture, &broken, &[]), target.path()).await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    assert!(
        run.stderr.contains("broken.visual.yaml"),
        "{}",
        describe(&run)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_verbose_json_stdout_is_single_document() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let args = run_args(&fixture, &w6_w8(), &["--verbose", "--format", "json"]);
    let run = run_cli(args, target.path()).await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["totals"]["pass"], 11);
    assert!(!run.stdout.contains("Running MCP server tests"));
    assert!(
        run.stderr.contains("W6.1 tap save on the first card"),
        "verbose progress belongs on stderr\n{}",
        describe(&run)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_unreachable_server_reports_exit_2() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a probe port");
    let port = listener.local_addr().expect("probe addr").port();
    drop(listener);
    let target = tempfile::tempdir().expect("temp target dir");
    let url = format!("http://127.0.0.1:{port}/mcp");
    let run = run_cli(
        url_args(&url, &w6_w8(), &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["exit_code"], 2);
    let first = report["warnings"][0].as_str().unwrap_or_default();
    assert!(
        first.starts_with("runner setup failed: server initialize"),
        "{report:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_control_a_tool_error_text_reaches_widget() {
    control_a(FailMode::ToolError).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_control_a_is_error_result_text_reaches_widget() {
    control_a(FailMode::IsErrorResult).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_control_b_selector_typo_exit_2() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml =
        w6_w8_with_toggle(r#"[data-testid="card"]:nth-of-type({n}) [data-testid="save-togle"]"#);
    let Some((run, report)) = run_json(&fixture, "control-b.visual.yaml", &yaml).await else {
        return;
    };
    assert_eq!(run.code, 2, "{}", describe(&run));
    let steps = statuses(&report);
    let at = steps
        .iter()
        .position(|(name, _)| name == "W6.1 tap save on the first card")
        .expect("W6.1 present");
    assert_eq!(steps[at].1, "selector_error", "{steps:?}");
    for (name, status) in &steps[..at] {
        assert_eq!(status, "pass", "setup step {name}");
    }
    for (name, status) in &steps[at + 1..] {
        assert!(
            status == "blocked" || status == "real_host_only",
            "{name} is {status} after the selector error"
        );
    }
    let t = &report["totals"];
    assert_eq!(
        (t["pass"].as_u64(), t["selector_error"].as_u64()),
        (Some(2), Some(1)),
        "{t}"
    );
    assert_eq!(t["blocked"], 8, "{t}");
    assert_eq!(t["real_host_only"], 4, "{t}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_control_c_overbroad_selector() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = w6_w8_with_toggle(r#"[data-testid="save-toggle"]"#);
    let Some((run, report)) = run_json(&fixture, "control-c.visual.yaml", &yaml).await else {
        return;
    };
    assert_eq!(run.code, 2, "{}", describe(&run));
    let w61 = report["scenarios"][0]["step_results"]
        .as_array()
        .expect("step_results")
        .iter()
        .find(|s| s["step_name"] == "W6.1 tap save on the first card")
        .expect("W6.1 present");
    assert_eq!(w61["status"], "selector_error", "{w61:#}");
    let error = w61["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("matched 3 elements, expected exactly 1"),
        "{error}"
    );
}

/// WR-04 (130-18): a `ui_open` whose `ready` matches every card fails as a
/// selector error, and the step still gets its evidence, including a DOM
/// snapshot the author can fix the selector from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_failed_open_writes_evidence() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = format!(
        "name: ambiguous ready\n{SELECTORS}  cards: '[data-testid=\"card\"]'\nsetup:\n  - name: open\n    operation: {{ type: ui_open, tool: show_shortlist, arguments: {{}}, ready: cards }}\nsteps:\n  - name: title 1\n    operation: {{ type: ui_observe_text, target: title, with: {{ n: 1 }} }}\n"
    );
    // Not `run_json`: the evidence lives under the target dir, which must
    // outlive the run so the test can read widget.html.
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "ambiguous-ready.visual.yaml", &yaml);
    let run = run_cli(
        run_args(&fixture, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return;
    }
    let report = single_report(&run);
    assert_eq!(run.code, 2, "{}", describe(&run));
    let open = report["scenarios"][0]["step_results"]
        .as_array()
        .expect("step_results")
        .iter()
        .find(|s| s["step_name"] == "open")
        .expect("the open step is reported");
    assert_eq!(open["status"], "selector_error", "{open:#}");
    let artifacts: Vec<&str> = open["artifacts"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let html = artifacts
        .iter()
        .find(|a| a.ends_with("widget.html"))
        .unwrap_or_else(|| panic!("no widget.html among the artifacts: {open:#}"));
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    let dom = std::fs::read_to_string(run_dir.join(html)).expect("read widget.html");
    assert!(dom.contains("data-testid=\"card\""), "{dom}");
    let no_frame = "failed before any widget frame existed";
    assert!(!run.stderr.contains(no_frame), "{}", describe(&run));
    assert!(
        !report["warnings"].to_string().contains(no_frame),
        "{report:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_warns_on_non_testid_selector() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = format!(
        "name: fragile selector\n{SELECTORS}  cards: '.card'\nsetup:\n  - name: open\n    operation: {{ type: ui_open, tool: show_shortlist, arguments: {{}}, ready: shortlist }}\nsteps:\n  - name: title 1\n    operation: {{ type: ui_observe_text, target: title, with: {{ n: 1 }} }}\n"
    );
    let Some((run, report)) = run_json(&fixture, "fragile.visual.yaml", &yaml).await else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    let warning = "selector `cards` = .card does not use data-testid";
    assert!(run.stderr.contains(warning), "{}", describe(&run));
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains(warning), "{warnings}");
    assert!(
        !warnings.contains("`shortlist`"),
        "a data-testid selector was flagged: {warnings}"
    );
}

/// A run in which no step executed exits 2 (D-10): every step is real_host_only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_zero_executed_exits_2() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = "name: real hosts only\nsteps:\n  - name: ask\n    hosts: [chatgpt]\n    operation: { type: judge, question: \"Did the host confirm?\" }\n";
    let Some((run, report)) = run_json(&fixture, "hosts-only.visual.yaml", yaml).await else {
        return;
    };
    assert_eq!(run.code, 2, "{}", describe(&run));
    assert_eq!(report["exit_code"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 0, "{report:#}");
    assert_eq!(report["totals"]["real_host_only"], 1);
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("no step ran on preview"), "{warnings}");
    assert!(run.stderr.contains("no step ran on preview"));
}

/// The URL of a server no test run contacts (nothing is discovered, so no
/// scenario connects).
const UNCONTACTED_URL: &str = "http://127.0.0.1:9/mcp";

/// An empty scenario directory in json mode: one report, exit 2 (D-10).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_empty_dir_json_exits_2() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let run = run_cli(
        url_args(UNCONTACTED_URL, dir.path(), &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["exit_code"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 0, "{report:#}");
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("no scenario files found"), "{warnings}");
}

/// A legacy scenario (YAML) with one `show_shortlist` tool call asserting `assertion`.
fn legacy_yaml(assertion: &str) -> String {
    format!(
        "name: legacy check\nsteps:\n  - name: show over JSON-RPC\n    operation: {{ type: tool_call, tool: show_shortlist, arguments: {{}} }}\n    assertions:\n      - {{ type: {assertion} }}\n"
    )
}

/// The same legacy scenario written as JSON.
fn legacy_json(assertion: &str) -> String {
    serde_json::json!({
        "name": "legacy json check",
        "steps": [{
            "name": "show over JSON-RPC",
            "operation": { "type": "tool_call", "tool": "show_shortlist", "arguments": {} },
            "assertions": [{ "type": assertion }]
        }]
    })
    .to_string()
}

/// A file named explicitly with `--scenarios` is run whatever its extension:
/// a legacy scenario in `legacy.json` runs on the legacy route, and a failing
/// assertion proves it actually ran (WR-03).
///
/// `--transport jsonrpc`: the legacy route (`run_scenario_with_transport`)
/// never initializes a Streamable HTTP client, so a `tool_call` over the
/// default transport fails with "Client not initialized" whatever the
/// assertion. That predates this test and is recorded in the phase's
/// deferred items; direct JSON-RPC needs no session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_explicit_json_file_runs() {
    for (assertion, passes) in [("success", true), ("failure", false)] {
        let fixture = start_fixture(0, SAVE_DELAY_MS)
            .await
            .expect("start fixture");
        let target = tempfile::tempdir().expect("temp target dir");
        let dir = tempfile::tempdir().expect("temp scenario dir");
        let file = write_file(dir.path(), "legacy.json", &legacy_json(assertion));
        let run = run_cli(
            run_args(&fixture, &file, &["--transport", "jsonrpc"]),
            target.path(),
        )
        .await;
        if passes {
            assert_eq!(run.code, 0, "{assertion}: {}", describe(&run));
        } else {
            assert_ne!(run.code, 0, "{assertion}: {}", describe(&run));
        }
        assert!(
            run.stdout.contains("Testing:") && run.stdout.contains("legacy.json"),
            "{assertion}: the explicit file was not tested\n{}",
            describe(&run)
        );
        assert_eq!(
            fixture.state.calls_to("show_shortlist").len(),
            1,
            "{assertion}: the scenario did not reach the server\n{}",
            describe(&run)
        );
    }
}

/// A directory contributes only its `.yaml`/`.yml` files: a stray
/// `package.json` beside a passing legacy scenario is ignored (WR-03).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_dir_ignores_stray_json() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    write_file(dir.path(), "a.yaml", &legacy_yaml("success"));
    write_file(dir.path(), "package.json", r#"{"name": "x"}"#);
    let run = run_cli(
        run_args(&fixture, dir.path(), &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    assert_eq!(report["exit_code"], 0, "{report:#}");
    assert_eq!(
        report["scenarios"].as_array().map(Vec::len),
        Some(1),
        "{report:#}"
    );
    let warnings = report["warnings"].to_string();
    assert!(!warnings.contains("package.json"), "{warnings}");
}

/// `--scenarios` naming a path that does not exist exits 2, pretty and json.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_missing_path_exits_2() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let missing = dir.path().join("no-such-scenarios");
    let pretty = run_cli(url_args(UNCONTACTED_URL, &missing, &[]), target.path()).await;
    assert_eq!(pretty.code, 2, "{}", describe(&pretty));
    let named = missing.display().to_string();
    assert!(
        pretty.stdout.contains(&named) || pretty.stderr.contains(&named),
        "{}",
        describe(&pretty)
    );
    assert!(
        !pretty.stdout.contains("All tests passed!"),
        "{}",
        describe(&pretty)
    );
    let json = run_cli(
        url_args(UNCONTACTED_URL, &missing, &["--format", "json"]),
        target.path(),
    )
    .await;
    assert_eq!(json.code, 2, "{}", describe(&json));
    let report = single_report(&json);
    assert_eq!(report["exit_code"], 2, "{report:#}");
}

/// An empty directory in pretty mode exits 2 and keeps the generate hint.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_legacy_empty_dir_pretty_exits_2() {
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let run = run_cli(url_args(UNCONTACTED_URL, dir.path(), &[]), target.path()).await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    assert!(
        run.stdout.contains("cargo pmcp test generate"),
        "{}",
        describe(&run)
    );
    assert!(
        !run.stdout.contains("All tests passed!"),
        "{}",
        describe(&run)
    );
}

/// A legacy step that fails with `continue_on_failure` is tolerated: the
/// scenario succeeds, the report counts it in `totals.tolerated` (not `fail`),
/// and the run exits 0, so `success` and `exit_code` agree (WR-02, D-14, D-16).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_tolerated_legacy_failure_exits_0() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = "name: tolerated failure\nsteps:\n  - name: expect a failure\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    continue_on_failure: true\n    assertions:\n      - { type: failure }\n  - name: show again\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n";
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "tolerated.yaml", yaml);
    let run = run_cli(
        run_args(&fixture, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    let report = single_report(&run);
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(report["exit_code"], 0, "{report:#}");
    assert_eq!(report["scenarios"][0]["success"], true, "{report:#}");
    let t = &report["totals"];
    assert_eq!(
        (
            t["tolerated"].as_u64(),
            t["fail"].as_u64(),
            t["pass"].as_u64()
        ),
        (Some(1), Some(0), Some(1)),
        "{t}"
    );
    assert_eq!(t["executed"], 2, "{t}");
}

/// H6: on the legacy route a step whose `hosts` excludes preview is reported,
/// not dropped. `--verbose` labels it `REAL HOST ONLY` and the summary counts
/// it; it never reaches the server and the run still passes. No Chrome.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_legacy_host_only_step_reported() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = "name: host-only legacy\nsteps:\n  - name: show over JSON-RPC\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n  - name: chatgpt only\n    hosts: [chatgpt]\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n";
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "host-only.yaml", yaml);
    let run = run_cli(
        run_args(&fixture, &file, &["--transport", "jsonrpc", "--verbose"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert!(run.stdout.contains("REAL HOST ONLY"), "{}", describe(&run));
    assert!(
        run.stdout.contains("Real host only: 1"),
        "{}",
        describe(&run)
    );
    assert_eq!(
        fixture.state.calls_to("show_shortlist").len(),
        1,
        "the host-only step must not run\n{}",
        describe(&run)
    );
}

/// A legacy scenario whose two main steps both name `hosts: [chatgpt]`: on
/// preview it can run nothing.
const ALL_HOST_ONLY_YAML: &str = "name: chatgpt only\nsteps:\n  - name: first on chatgpt\n    hosts: [chatgpt]\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n  - name: second on chatgpt\n    hosts: [chatgpt]\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n";

/// Review-2 WR-02 (130-21): a legacy run in which no scenario ran a main step
/// on preview exits 2, says why without `--verbose`, and never prints "All
/// tests passed!". The report route agrees on the same file (D-10, D-16).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_legacy_all_host_only_exits_2() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "chatgpt-only.yaml", ALL_HOST_ONLY_YAML);
    let run = run_cli(
        run_args(&fixture, &file, &["--transport", "jsonrpc"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 2, "{}", describe(&run));
    for line in [
        "2 step(s) need a real host and were not run",
        "no main step of scenario",
    ] {
        assert!(run.stdout.contains(line), "{line}\n{}", describe(&run));
    }
    assert!(
        run.stderr
            .contains("nothing ran: no scenario ran a main step on preview"),
        "{}",
        describe(&run)
    );
    assert!(
        !run.stdout.contains("All tests passed!"),
        "{}",
        describe(&run)
    );
    assert_eq!(
        fixture.state.calls_to("show_shortlist").len(),
        0,
        "a host-only step reached the server\n{}",
        describe(&run)
    );
    let json = run_cli(
        run_args(&fixture, &file, &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&json) {
        return;
    }
    assert_eq!(json.code, 2, "{}", describe(&json));
    let report = single_report(&json);
    assert_eq!(report["exit_code"], 2, "{report:#}");
    assert_eq!(report["totals"]["executed"], 0, "{report:#}");
    assert_eq!(report["totals"]["real_host_only"], 2, "{report:#}");
}

/// Review-2 WR-02 (130-21): the host-only count prints without `--verbose`;
/// the verbose-only `REAL HOST ONLY` label does not, and the run still passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_legacy_host_only_step_printed_without_verbose() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = "name: host-only legacy\nsteps:\n  - name: show over JSON-RPC\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n  - name: chatgpt only\n    hosts: [chatgpt]\n    operation: { type: tool_call, tool: show_shortlist, arguments: {} }\n    assertions:\n      - { type: success }\n";
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "host-only.yaml", yaml);
    let run = run_cli(
        run_args(&fixture, &file, &["--transport", "jsonrpc"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 0, "{}", describe(&run));
    for line in [
        "1 step(s) need a real host and were not run",
        "All tests passed!",
    ] {
        assert!(run.stdout.contains(line), "{line}\n{}", describe(&run));
    }
    assert!(
        !run.stdout.contains("REAL HOST ONLY"),
        "the verbose-only label printed without --verbose\n{}",
        describe(&run)
    );
    assert_eq!(
        fixture.state.calls_to("show_shortlist").len(),
        1,
        "the host-only step must not run\n{}",
        describe(&run)
    );
}

/// Review-2 WR-02 (130-21): in a directory where another scenario executed, a
/// nothing-ran scenario is reported and does not change the exit (D-16); the
/// report route agrees.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_legacy_dir_host_only_scenario_does_not_fail_run() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let dir = tempfile::tempdir().expect("temp scenario dir");
    write_file(dir.path(), "a.yaml", &legacy_yaml("success"));
    write_file(dir.path(), "b.yaml", ALL_HOST_ONLY_YAML);
    let run = run_cli(
        run_args(&fixture, dir.path(), &["--transport", "jsonrpc"]),
        target.path(),
    )
    .await;
    assert_eq!(run.code, 0, "{}", describe(&run));
    for line in [
        "no main step of scenario",
        "1 scenario(s) ran no main step on preview",
        "All tests passed!",
    ] {
        assert!(run.stdout.contains(line), "{line}\n{}", describe(&run));
    }
    assert_eq!(
        fixture.state.calls_to("show_shortlist").len(),
        1,
        "only a.yaml's step reaches the server\n{}",
        describe(&run)
    );
    let json = run_cli(
        run_args(&fixture, dir.path(), &["--format", "json"]),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&json) {
        return;
    }
    assert_eq!(json.code, 0, "{}", describe(&json));
    let report = single_report(&json);
    assert_eq!(report["exit_code"], 0, "{report:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_mixed_tool_call_and_ui() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let yaml = format!(
        "name: mixed tool call and UI\n{SELECTORS}setup:\n  - name: open\n    operation: {{ type: ui_open, tool: show_shortlist, arguments: {{}}, ready: shortlist }}\nsteps:\n  - name: save over JSON-RPC\n    operation: {{ type: tool_call, tool: save_episode, arguments: {{ id: ep-2 }} }}\n    assertions:\n      - {{ type: success }}\n  - name: title 1\n    operation: {{ type: ui_observe_text, target: title, with: {{ n: 1 }} }}\n    assertions:\n      - {{ type: contains, path: text, value: Lighthouse }}\n"
    );
    let Some((run, report)) = run_json(&fixture, "mixed.visual.yaml", &yaml).await else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(report["totals"]["pass"], 3, "{report:#}");
    let saves = fixture.state.calls_to("save_episode");
    assert_eq!(saves.len(), 1, "{saves:?}");
    assert_eq!(saves[0].args["id"], "ep-2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_mixed_dir_one_report() {
    let visual = format!(
        "name: visual half\n{SELECTORS}setup:\n  - name: open\n    operation: {{ type: ui_open, tool: show_shortlist, arguments: {{}}, ready: shortlist }}\nsteps:\n  - name: title 1\n    operation: {{ type: ui_observe_text, target: title, with: {{ n: 1 }} }}\n"
    );
    let legacy = |assertion: &str| {
        format!(
            "name: legacy half\nsteps:\n  - name: show over JSON-RPC\n    operation: {{ type: tool_call, tool: show_shortlist, arguments: {{}} }}\n    assertions:\n      - {{ type: {assertion} }}\n"
        )
    };
    for (assertion, expected) in [("success", 0), ("failure", 1)] {
        let fixture = start_fixture(0, SAVE_DELAY_MS)
            .await
            .expect("start fixture");
        let target = tempfile::tempdir().expect("temp target dir");
        let dir = tempfile::tempdir().expect("temp scenario dir");
        write_file(dir.path(), "a-legacy.yaml", &legacy(assertion));
        write_file(dir.path(), "b-shortlist.visual.yaml", &visual);
        let run = run_cli(run_args(&fixture, dir.path(), &[]), target.path()).await;
        if skipped_without_chrome(&run) {
            return;
        }
        assert_eq!(run.code, expected, "{assertion}: {}", describe(&run));
        assert!(run.stdout.contains("legacy half:"), "{}", describe(&run));
        assert!(run.stdout.contains("visual half:"), "{}", describe(&run));
        assert_eq!(
            run.stdout.matches("totals:").count(),
            1,
            "one summary for the whole directory\n{}",
            describe(&run)
        );
    }
}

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

/// `test run --scenarios {path}` with NO server URL, plus `--widgets-dir`
/// when given, plus `extra`.
fn serverless_args(widgets: Option<&Path>, scenarios: &Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "test".to_string(),
        "run".to_string(),
        "--scenarios".to_string(),
        scenarios.display().to_string(),
    ];
    if let Some(dir) = widgets {
        args.push("--widgets-dir".to_string());
        args.push(dir.display().to_string());
    }
    args.extend(extra.iter().map(|s| (*s).to_string()));
    args
}

/// A server-less cards scenario: open `widget` with three items, then read
/// the third card's text.
fn cards_yaml(widget: &str) -> String {
    format!(
        "name: Cards without a server\nselectors:\n  list: '[data-testid=\"list\"][data-rendered]'\n  card: '[data-testid=\"card\"]:nth-of-type({{n}})'\nsetup:\n  - name: open\n    operation:\n      type: ui_open\n      widget: {widget}\n      result:\n        structuredContent:\n          items: [one, two, three]\n      ready: list\nsteps:\n  - name: third card\n    operation: {{ type: ui_observe_text, target: card, with: {{ n: 3 }} }}\n    assertions:\n      - {{ type: contains, path: text, value: three }}\n"
    )
}

/// Every warning of a json report, as strings.
fn warnings(report: &Value) -> Vec<String> {
    report["warnings"]
        .as_array()
        .map(|w| {
            w.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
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

// ---------------------------------------------------------------------------
// 130-28 (G-130-R3-04): `test run --strict` turns `ui_layout` findings into
// failed steps; without it a finding is a run warning.
// ---------------------------------------------------------------------------

/// A widget whose root holds a block 2000 px wide: one `root_overflow`
/// finding at any frame width the runner allows. Static, so it is ready as
/// soon as it loads.
const OVERFLOW_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="root" data-rendered><div data-testid="wide" style="width:2000px">wide</div></main>
</body></html>"#;

/// Open the overflow widget server-less, check its layout, then read an
/// attribute: three steps, so a strict failure has one step to block.
const OVERFLOW_YAML: &str = r#"name: Overflow layout
selectors:
  root: '[data-testid="root"][data-rendered]'
steps:
  - name: open the overflow widget
    operation:
      type: ui_open
      widget: ui://app/overflow
      result: { structuredContent: {} }
      ready: root
  - name: layout
    operation:
      type: ui_layout
      checks:
        - { check: root_overflow }
  - name: still rendered
    operation: { type: ui_observe_attr, target: root, attr: data-rendered }
    assertions:
      - { type: exists, path: value }
"#;

/// Run the overflow scenario server-less in json mode, plus `extra`.
async fn run_overflow(extra: &[&str]) -> Option<(CliRun, Value)> {
    let target = tempfile::tempdir().expect("temp target dir");
    let widgets = tempfile::tempdir().expect("temp widgets dir");
    write_file(widgets.path(), "overflow.html", OVERFLOW_WIDGET);
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(dir.path(), "overflow.visual.yaml", OVERFLOW_YAML);
    let mut args = vec!["--format", "json"];
    args.extend_from_slice(extra);
    let run = run_cli(
        serverless_args(Some(widgets.path()), &file, &args),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return None;
    }
    let report = single_report(&run);
    Some((run, report))
}

/// The statuses of the first scenario's steps, in order.
fn status_list(report: &Value) -> Vec<String> {
    statuses(report).into_iter().map(|(_, s)| s).collect()
}

/// `--strict`: the layout step fails with the strict assertion, the step
/// after it is blocked, and the run exits 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_strict_layout_finding_fails() {
    let Some((run, report)) = run_overflow(&["--strict"]).await else {
        return;
    };
    assert_eq!(run.code, 1, "{}", describe(&run));
    assert_eq!(report["exit_code"], 1, "{report:#}");
    assert_eq!(
        status_list(&report),
        ["pass", "fail", "blocked"],
        "{report:#}"
    );
    let layout = &report["scenarios"][0]["step_results"][1];
    let failed: Vec<&str> = layout["assertion_results"]
        .as_array()
        .expect("assertion_results")
        .iter()
        .filter(|a| a["passed"] == false)
        .filter_map(|a| a["assertion"].as_str())
        .collect();
    assert_eq!(failed, ["layout findings (--strict)"], "{report:#}");
    assert!(
        layout["response"]["count"].as_u64().unwrap_or(0) >= 1,
        "{report:#}"
    );
}

/// Without `--strict` the same finding is a warning: every step passes and
/// the run exits 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_finding_warns_without_strict() {
    let Some((run, report)) = run_overflow(&[]).await else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(status_list(&report), ["pass", "pass", "pass"], "{report:#}");
    assert!(
        warnings(&report)
            .iter()
            .any(|w| w.starts_with("layout: step 'layout'") && w.contains("root_overflow")),
        "{report:#}"
    );
}

/// `--strict` on a run with no `ui_layout` step changes nothing: W6-W8
/// against the fixture prints the same totals line and exits 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_strict_without_layout_changes_nothing() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let target = tempfile::tempdir().expect("temp target dir");
    let run = run_cli(run_args(&fixture, &w6_w8(), &["--strict"]), target.path()).await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert!(
        run.stdout.contains("totals: 11 passed, 0 failed, 0 selector errors, 0 blocked, 4 real-host-only, 11 executed"),
        "{}",
        describe(&run)
    );
}

// ---------------------------------------------------------------------------
// 130-28 (G-130-R3-04 acceptance): the shipped card whose Save button is
// pushed off its card at 320 px fails in strict mode; the fixed card passes.
// ---------------------------------------------------------------------------

/// Run a shipped layout fixture (`layout-broken` or `layout-fixed`)
/// server-less in json mode, plus `extra`. The target dir is returned so the
/// evidence under it outlives the run.
async fn run_layout(fixture: &str, extra: &[&str]) -> Option<(CliRun, Value, tempfile::TempDir)> {
    let target = tempfile::tempdir().expect("temp target dir");
    let fixtures = manifest_dir().join("examples/fixtures/visual");
    let mut args = vec!["--format", "json"];
    args.extend_from_slice(extra);
    let run = run_cli(
        serverless_args(
            Some(&fixtures.join("widgets")),
            &fixtures.join(format!("{fixture}.visual.yaml")),
            &args,
        ),
        target.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return None;
    }
    let report = single_report(&run);
    Some((run, report, target))
}

/// The first scenario's step named `name`.
fn step_named<'r>(report: &'r Value, name: &str) -> &'r Value {
    report["scenarios"][0]["step_results"]
        .as_array()
        .expect("step_results")
        .iter()
        .find(|s| s["step_name"] == name)
        .unwrap_or_else(|| panic!("no step `{name}`: {report:#}"))
}

/// The artifact paths of one step.
fn artifacts_of(step: &Value) -> Vec<String> {
    step["artifacts"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

const LAYOUT_320: &str = "layout at 320";
const LAYOUT_700: &str = "layout at 700";

/// The broken card, strict: the 320 px layout step fails with an
/// `interactive_visible` finding naming the Save button, the two steps after
/// it are blocked, and the run exits 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_broken_strict_fails() {
    let Some((run, report, _target)) = run_layout("layout-broken", &["--strict"]).await else {
        return;
    };
    assert_eq!(run.code, 1, "{}", describe(&run));
    let totals = &report["totals"];
    assert_eq!(totals["pass"], 1, "{report:#}");
    assert_eq!(totals["fail"], 1, "{report:#}");
    assert_eq!(totals["blocked"], 2, "{report:#}");
    assert_eq!(totals["executed"], 2, "{report:#}");
    assert_eq!(
        status_list(&report),
        ["pass", "fail", "blocked", "blocked"],
        "{report:#}"
    );
    let failed = step_named(&report, LAYOUT_320);
    assert_eq!(failed["status"], "fail", "{failed:#}");
    let findings = failed["response"]["findings"].as_array().expect("findings");
    assert!(
        findings.iter().any(|f| f["check"] == "interactive_visible"
            && f["element"]
                .as_str()
                .is_some_and(|e| e.contains("data-testid=\"save\""))),
        "{failed:#}"
    );
}

/// The fixed card, strict: every step passes and both layout steps find
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_fixed_strict_passes() {
    let Some((run, report, _target)) = run_layout("layout-fixed", &["--strict"]).await else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(report["totals"]["pass"], 4, "{report:#}");
    assert_eq!(report["totals"]["executed"], 4, "{report:#}");
    for name in [LAYOUT_320, LAYOUT_700] {
        let step = step_named(&report, name);
        assert_eq!(step["response"]["count"], 0, "{step:#}");
    }
}

/// The broken card without `--strict`: the run passes and warns about the
/// 320 px step only; at 700 px the button fits, so the finding depends on
/// the width.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_broken_warns_without_strict() {
    let Some((run, report, _target)) = run_layout("layout-broken", &[]).await else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    assert_eq!(report["totals"]["pass"], 4, "{report:#}");
    let all = warnings(&report);
    assert!(
        all.iter()
            .any(|w| w.starts_with(&format!("layout: step '{LAYOUT_320}'"))),
        "{report:#}"
    );
    assert!(!all.iter().any(|w| w.contains(LAYOUT_700)), "{report:#}");
}

/// The failing layout step gets screenshot evidence through the existing
/// policy (D-15): by default only the failed step, with `--artifacts always`
/// every executed step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_failure_writes_evidence() {
    let Some((run, report, _target)) = run_layout("layout-broken", &["--strict"]).await else {
        return;
    };
    assert_eq!(run.code, 1, "{}", describe(&run));
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    let failed = step_named(&report, LAYOUT_320);
    let artifacts = artifacts_of(failed);
    let png = artifacts
        .iter()
        .find(|a| a.ends_with(".png"))
        .unwrap_or_else(|| panic!("no .png among the artifacts: {failed:#}"));
    assert!(run_dir.join(png).is_file(), "{} is missing", png);
    let open = step_named(&report, "open the card");
    assert!(artifacts_of(open).is_empty(), "{open:#}");

    let Some((run, report, _target)) =
        run_layout("layout-broken", &["--strict", "--artifacts", "always"]).await
    else {
        return;
    };
    assert_eq!(run.code, 1, "{}", describe(&run));
    let executed: Vec<&Value> = report["scenarios"][0]["step_results"]
        .as_array()
        .expect("step_results")
        .iter()
        .filter(|s| s["status"] == "pass" || s["status"] == "fail")
        .collect();
    assert_eq!(executed.len(), 2, "{report:#}");
    for step in executed {
        assert!(!artifacts_of(step).is_empty(), "{step:#}");
    }
}

// ---------------------------------------------------------------------------
// 130-32 (G-130-R4-02): a layout step's evidence shows the width it checked.
// ---------------------------------------------------------------------------

/// The width of the PNG at `path`, read from its IHDR (bytes 16..20,
/// big-endian) after checking the 8-byte PNG signature.
fn png_width(path: &Path) -> u32 {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(
        bytes.len() >= 24 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "{} is not a PNG",
        path.display()
    );
    u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]])
}

/// The width of the `widget.png` of the first scenario's step `name`.
fn step_png_width(report: &Value, name: &str) -> u32 {
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    let step = step_named(report, name);
    let png = artifacts_of(step)
        .into_iter()
        .find(|a| a.ends_with("widget.png"))
        .unwrap_or_else(|| panic!("no widget.png for `{name}`: {step:#}"));
    png_width(&run_dir.join(png))
}

/// A server-less scenario with no scenario viewport: open the fixed card,
/// check its layout at 320 px and at 390 px, then read Save.
const EVIDENCE_WIDTHS_YAML: &str = r#"name: Evidence widths
selectors:
  root: '[data-testid="root"][data-rendered]'
  card: '[data-testid="card"]'
  title: '[data-testid="title"]'
  save: '[data-testid="save"]'
steps:
  - name: open the card
    operation:
      type: ui_open
      widget: ui://app/card-fixed
      result:
        structuredContent:
          title: "Episode 42: Async Rust runtimes compared in depth!"
      ready: root
  - name: layout at 320
    operation:
      type: ui_layout
      viewport: { width: 320 }
      checks: [{ check: root_overflow }]
  - name: layout at 390
    operation:
      type: ui_layout
      viewport: { width: 390 }
      checks: [{ check: root_overflow }]
  - name: Save is there
    operation: { type: ui_observe_text, target: save }
"#;

/// G-130-R4-02: the screenshot of a `ui_layout` step with its own viewport
/// is as wide as that viewport (times the device pixel ratio), not as wide as
/// the scenario's frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_evidence_at_step_viewport() {
    let dir = tempfile::tempdir().expect("temp dir");
    let scenario = write_file(dir.path(), "widths.visual.yaml", EVIDENCE_WIDTHS_YAML);
    let widgets = manifest_dir().join("examples/fixtures/visual/widgets");
    let run = run_cli(
        serverless_args(
            Some(&widgets),
            &scenario,
            &["--format", "json", "--artifacts", "always"],
        ),
        dir.path(),
    )
    .await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    let open = step_png_width(&report, "open the card");
    let at_320 = step_png_width(&report, LAYOUT_320);
    let at_390 = step_png_width(&report, "layout at 390");
    println!("PNG_OPEN={open} PNG_320={at_320} PNG_390={at_390}");
    let k = at_320 / 320;
    assert!(
        k >= 1,
        "BASE_PNG_OPEN={open} BASE_PNG_320={at_320} BASE_PNG_390={at_390}"
    );
    assert_eq!(
        at_320,
        320 * k,
        "BASE_PNG_OPEN={open} BASE_PNG_320={at_320} BASE_PNG_390={at_390}"
    );
    assert_eq!(
        at_390,
        390 * k,
        "BASE_PNG_OPEN={open} BASE_PNG_320={at_320} BASE_PNG_390={at_390}"
    );
    assert_ne!(
        open, at_320,
        "the unsized frame is a different width: BASE_PNG_OPEN={open} BASE_PNG_320={at_320}"
    );

    // layout-fixed: the scenario frame is 320 px and `layout at 700` is wider
    // than the preview's visible widget area at the default window; its
    // screenshot is still the whole 700 px frame.
    let Some((run, report, _target)) = run_layout("layout-fixed", &["--artifacts", "always"]).await
    else {
        return;
    };
    assert_eq!(run.code, 0, "{}", describe(&run));
    let fixed_320 = step_png_width(&report, LAYOUT_320);
    let fixed_700 = step_png_width(&report, LAYOUT_700);
    println!("FIXED_PNG_320={fixed_320} FIXED_PNG_700={fixed_700}");
    assert_eq!(fixed_320, 320 * k, "layout-fixed `{LAYOUT_320}`");
    assert_eq!(fixed_700, 700 * k, "layout-fixed `{LAYOUT_700}`");
}

// ---------------------------------------------------------------------------
// 130-33 (G-130-R4-04): one widget given one tool result yields the same
// `ui_layout` findings whether its HTML came through the MCP server (the
// preview's proxy) or from `--widgets-dir`, and whether its result came from a
// tool call or a synthetic `result`.
// ---------------------------------------------------------------------------

/// The layout checks of both consistency steps. `min_tap_px: 200` is the
/// positive control: every button of the shortlist is below it, so each step
/// has at least one finding to compare.
const CONSISTENCY_CHECKS: &str = "[{ check: root_overflow }, { check: interactive_visible }, { check: tap_targets, min_tap_px: 200 }, { check: accessible_names }]";

/// The two consistency layout steps, in order.
const CONSISTENCY_STEPS: [&str; 2] = ["layout default", "layout at 320"];

/// The consistency scenario with `open` as its setup `ui_open` operation
/// (block-mapping lines at six spaces of indent).
fn consistency_yaml(open: &str) -> String {
    format!(
        "name: Layout consistency\nselectors:\n  shortlist: '[data-testid=\"shortlist\"][data-rendered]'\nsetup:\n  - name: open\n    operation:\n      type: ui_open\n{open}      ready: shortlist\nsteps:\n  - name: layout default\n    operation: {{ type: ui_layout, checks: {CONSISTENCY_CHECKS} }}\n  - name: layout at 320\n    operation: {{ type: ui_layout, viewport: {{ width: 320 }}, checks: {CONSISTENCY_CHECKS} }}\n"
    )
}

/// The params of the last outgoing `ui/notifications/tool-result` in the
/// `bridge.json` of the first scenario's step `name`.
fn last_tool_result_params(report: &Value, name: &str) -> Value {
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    let step = step_named(report, name);
    let bridge = artifacts_of(step)
        .into_iter()
        .find(|a| a.ends_with("bridge.json"))
        .unwrap_or_else(|| panic!("no bridge.json for `{name}`: {step:#}"));
    let text = std::fs::read_to_string(run_dir.join(&bridge)).expect("read bridge.json");
    let log: Value = serde_json::from_str(&text).expect("bridge.json is JSON");
    log["entries"]
        .as_array()
        .expect("bridge entries")
        .iter()
        .rev()
        .find(|e| e["incoming"] == false && e["method"] == "ui/notifications/tool-result")
        .map(|e| e["raw"]["params"].clone())
        .unwrap_or_else(|| panic!("no outgoing tool-result in {bridge}"))
}

/// The `(findings, count, width)` of each consistency step of a report.
fn layout_responses(report: &Value) -> Vec<(Value, Value, Value)> {
    CONSISTENCY_STEPS
        .iter()
        .map(|name| {
            let response = &step_named(report, name)["response"];
            (
                response["findings"].clone(),
                response["count"].clone(),
                response["width"].clone(),
            )
        })
        .collect()
}

/// G-130-R4-04: the shortlist widget, server-backed (its HTML read through
/// the preview's proxy, its result from a real `show_shortlist` call) and
/// server-less (the same HTML from `--widgets-dir`, which also injects the
/// bridge script tag, and the server's own result as a synthetic `result`),
/// yields byte-identical layout findings, counts and widths at the default
/// frame and at 320 px.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_layout_findings_match_server_and_serverless() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start fixture");
    let dir = tempfile::tempdir().expect("temp dir");
    let server_file = write_file(
        dir.path(),
        "server.visual.yaml",
        &consistency_yaml("      tool: show_shortlist\n      arguments: {}\n"),
    );
    let server = run_cli(
        run_args(
            &fixture,
            &server_file,
            &["--format", "json", "--artifacts", "always"],
        ),
        dir.path(),
    )
    .await;
    if skipped_without_chrome(&server) {
        return;
    }
    assert_eq!(server.code, 0, "server-backed: {}", describe(&server));
    let server_report = single_report(&server);
    assert_eq!(fixture.state.calls_to("show_shortlist").len(), 1);
    let result = last_tool_result_params(&server_report, "open");
    let result_json = serde_json::to_string(&result).expect("serialize result");

    let widgets = tempfile::tempdir().expect("temp widgets dir");
    write_file(
        widgets.path(),
        "shortlist.html",
        fixture_server::WIDGET_HTML,
    );
    let serverless_file = write_file(
        dir.path(),
        "serverless.visual.yaml",
        &consistency_yaml(&format!(
            "      widget: ui://app/shortlist\n      result: {result_json}\n"
        )),
    );
    let serverless = run_cli(
        serverless_args(
            Some(widgets.path()),
            &serverless_file,
            &["--format", "json"],
        ),
        dir.path(),
    )
    .await;
    assert_eq!(serverless.code, 0, "server-less: {}", describe(&serverless));
    let serverless_report = single_report(&serverless);
    assert_eq!(fixture.state.calls_to("show_shortlist").len(), 1);

    let on_server = layout_responses(&server_report);
    let without_server = layout_responses(&serverless_report);
    for (i, name) in CONSISTENCY_STEPS.iter().enumerate() {
        let (findings, count, width) = &on_server[i];
        println!("SERVER `{name}`: count={count} width={width} findings={findings}");
        let (s_findings, s_count, s_width) = &without_server[i];
        println!("SERVERLESS `{name}`: count={s_count} width={s_width} findings={s_findings}");
        assert!(
            count.as_u64().unwrap_or(0) >= 1,
            "positive control: `{name}` has no finding on the server path"
        );
        assert_eq!(findings, s_findings, "`{name}` findings differ");
        assert_eq!(count, s_count, "`{name}` counts differ");
        assert_eq!(width, s_width, "`{name}` widths differ");
    }
}

// ---- G-130-R4-05 (130-34): the JSON report's keys are the GUIDE's keys ----

/// The sorted key set of a JSON object.
fn object_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("a JSON object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// `words`, split on whitespace and sorted.
fn sorted_words(words: &str) -> Vec<String> {
    let mut keys: Vec<String> = words.split_whitespace().map(str::to_string).collect();
    keys.sort();
    keys
}

/// The GUIDE's `### Running it` section, from its heading to the next `### `.
fn guide_running_it() -> String {
    let guide = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../src/server/mcp_apps/GUIDE.md"
    ))
    .expect("read src/server/mcp_apps/GUIDE.md");
    let start = guide
        .find("### Running it")
        .expect("a `### Running it` section");
    let rest = &guide[start + "### Running it".len()..];
    let end = rest.find("\n### ").unwrap_or(rest.len());
    rest[..end].to_string()
}

/// G-130-R4-05: the serialized report keys are pinned, and the GUIDE's
/// `### Running it` section names every one of them. A renamed field, a new
/// one, or a GUIDE that drops one fails here (no Chrome needed).
#[test]
fn visual_report_keys_match_guide() {
    use mcp_tester::scenario::{AssertionResult, ScenarioResult, StepResult};
    use mcp_tester::visual_core::{RunTotals, ScenarioRunReport, StepStatus};
    use std::time::Duration;

    // Every optional field set, so every key that can appear does.
    let step = StepResult {
        step_name: "open".to_string(),
        success: false,
        duration: Duration::from_millis(5),
        response: Some(serde_json::json!({ "rendered": true })),
        assertion_results: vec![AssertionResult {
            assertion: "equals".to_string(),
            passed: false,
            actual_value: Some(serde_json::json!(1)),
            expected_value: Some(serde_json::json!(2)),
            message: Some("differs".to_string()),
        }],
        error: Some("failed".to_string()),
        status: Some(StepStatus::Fail),
        intent: Some("open the widget".to_string()),
        hosts: vec!["preview".to_string()],
        artifacts: vec!["01-s/01-open/widget.png".to_string()],
    };
    let scenario = ScenarioResult {
        scenario_name: "s".to_string(),
        success: false,
        duration: Duration::from_millis(9),
        steps_completed: 1,
        steps_total: 1,
        step_results: vec![step],
        error: Some("failed".to_string()),
    };
    let report = ScenarioRunReport::from_results(
        "run",
        Some("/tmp/run".to_string()),
        vec![scenario],
        vec!["a warning".to_string()],
        false,
    );
    let json = serde_json::to_value(&report).expect("serialize the report");
    let scenario_json = &json["scenarios"][0];
    let step_json = &scenario_json["step_results"][0];

    let levels: [(&str, &Value, &str); 5] = [
        (
            "report",
            &json,
            "schema_version run_id run_dir scenarios totals exit_code warnings",
        ),
        (
            "scenario",
            scenario_json,
            "scenario_name success duration steps_completed steps_total step_results error",
        ),
        (
            "step",
            step_json,
            "step_name success duration response assertion_results error status intent hosts artifacts",
        ),
        (
            "assertion",
            &step_json["assertion_results"][0],
            "assertion passed actual_value expected_value message",
        ),
        (
            "totals",
            &json["totals"],
            "pass fail selector_error blocked real_host_only tolerated executed",
        ),
    ];
    // The totals are the RunTotals fields, read from the type itself.
    let totals_from_type = object_keys(&serde_json::to_value(RunTotals::default()).unwrap());

    let section = guide_running_it();
    // Positive control: the slice is the right section and not empty.
    assert!(
        section.contains("--format json"),
        "the GUIDE's Running it section was not found (or lost `--format json`)"
    );

    let mut missing = Vec::new();
    for (level, value, pinned) in levels {
        let keys = object_keys(value);
        assert_eq!(keys, sorted_words(pinned), "{level} keys changed");
        if level == "totals" {
            assert_eq!(
                keys, totals_from_type,
                "totals keys are not RunTotals' fields"
            );
        }
        for key in keys {
            if !section.contains(&format!("`{key}`")) {
                missing.push(format!("{level}.{key}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the GUIDE's Running it section does not name these report keys: {missing:?}"
    );
}
