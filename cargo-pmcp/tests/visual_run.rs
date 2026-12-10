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

/// `test run {url} --scenarios {path}` plus `extra`.
fn run_args(fixture: &Fixture, scenarios: &Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "test".to_string(),
        "run".to_string(),
        fixture.url.clone(),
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
