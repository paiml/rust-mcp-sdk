//! `test run` against a live MCP server: reports, exit codes, evidence, legacy and mixed scenarios.

use super::*;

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
