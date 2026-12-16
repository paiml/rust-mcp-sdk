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

#[path = "visual_run/artifact_paths.rs"]
mod artifact_paths;
#[path = "visual_run/layout_evidence.rs"]
mod layout_evidence;
#[path = "visual_run/report_keys.rs"]
mod report_keys;
#[path = "visual_run/server_backed.rs"]
mod server_backed;
#[path = "visual_run/serverless.rs"]
mod serverless;
