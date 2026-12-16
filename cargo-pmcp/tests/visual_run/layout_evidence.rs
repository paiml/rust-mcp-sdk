//! `ui_layout` under `--strict`, layout evidence at the step's viewport, and server/server-less layout parity.

use super::*;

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
