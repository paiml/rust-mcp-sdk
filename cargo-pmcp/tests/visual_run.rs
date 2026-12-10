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

use fixture_server::{start_fixture, Fixture};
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
