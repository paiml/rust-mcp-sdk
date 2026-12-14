//! G-130-R5-03 (130-40): every artifact path in a JSON report resolves under
//! an absolute run directory, from outside a Cargo project and with a
//! relative `CARGO_TARGET_DIR`.

use super::*;

/// Run the binary with `args` in `cwd`. `Some(t)` sets `CARGO_TARGET_DIR=t`
/// (relative values resolve against `cwd`); `None` removes the variable, so
/// the binary falls back to cargo metadata, then to `./target`.
async fn run_cli_in(args: Vec<String>, cwd: &Path, target: Option<&str>) -> CliRun {
    let cwd = cwd.to_path_buf();
    let target = target.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-pmcp"));
        cmd.args(&args).current_dir(&cwd);
        match &target {
            Some(t) => cmd.env("CARGO_TARGET_DIR", t),
            None => cmd.env_remove("CARGO_TARGET_DIR"),
        };
        let out = cmd.output().expect("spawn cargo-pmcp");
        CliRun {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    })
    .await
    .expect("join the cargo-pmcp run")
}

/// Every `artifacts` string of every step of every scenario in `report`.
fn all_artifacts(report: &Value) -> Vec<String> {
    report["scenarios"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|s| s["step_results"].as_array().into_iter().flatten())
        .flat_map(|step| step["artifacts"].as_array().into_iter().flatten())
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect()
}

/// Run the server-less cards scenario from a temp directory outside any
/// Cargo project, with `target` as `CARGO_TARGET_DIR`, and check that the
/// report's run directory is absolute, lies under `{cwd}/{expected}` and that
/// every recorded artifact resolves to an existing file under it.
async fn assert_artifact_paths_resolve(target: Option<&str>, expected: &str) {
    let cwd = tempfile::tempdir().expect("temp working dir");
    let widgets = tempfile::tempdir().expect("temp widgets dir");
    write_file(widgets.path(), "cards.html", CARDS_WIDGET);
    let dir = tempfile::tempdir().expect("temp scenario dir");
    let file = write_file(
        dir.path(),
        "cards.visual.yaml",
        &cards_yaml("ui://app/cards"),
    );
    let args = serverless_args(
        Some(widgets.path()),
        &file,
        &["--artifacts", "always", "--format", "json"],
    );
    let run = run_cli_in(args, cwd.path(), target).await;
    if skipped_without_chrome(&run) {
        return;
    }
    assert_eq!(run.code, 0, "{}", describe(&run));
    let report = single_report(&run);
    let run_dir = PathBuf::from(report["run_dir"].as_str().expect("run_dir"));
    assert!(run_dir.is_absolute(), "run_dir not absolute: {report:#}");
    // macOS tempdirs sit behind /var -> /private/var: compare resolved forms.
    let resolved = std::fs::canonicalize(&run_dir).expect("run_dir exists");
    let root = std::fs::canonicalize(cwd.path().join(expected)).expect("expected root exists");
    assert!(
        resolved.starts_with(&root),
        "{} not under {}",
        resolved.display(),
        root.display()
    );
    let artifacts = all_artifacts(&report);
    assert!(!artifacts.is_empty(), "no artifacts recorded: {report:#}");
    for artifact in &artifacts {
        assert!(
            !artifact.contains("pmcp-visual"),
            "artifact path repeats the run directory: {artifact}"
        );
        let path = run_dir.join(artifact);
        assert!(path.is_file(), "{} does not exist", path.display());
    }
}

/// G-130-R5-03: a relative `CARGO_TARGET_DIR` resolves against the working
/// directory, and every artifact path resolves under the absolute run dir.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_relative_target_dir_artifact_paths_resolve() {
    assert_artifact_paths_resolve(Some("rel-target"), "rel-target/pmcp-visual").await;
}

/// G-130-R5-03: outside any Cargo project with no `CARGO_TARGET_DIR`, the
/// run falls back to `./target` and the report still resolves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_run_outside_cargo_project_artifact_paths_resolve() {
    assert_artifact_paths_resolve(None, "target/pmcp-visual").await;
}
