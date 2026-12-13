//! The layout acceptance pair for MCP App widgets (Phase 130, G-130-R3-04).
//!
//! One scenario shape, two widgets: a card whose Save button is pushed off the
//! card at 320 px (`widgets/card-broken.html`), and the fixed card
//! (`widgets/card-fixed.html`). Each scenario
//! (`examples/fixtures/visual/layout-{broken,fixed}.visual.yaml`) opens its card
//! with a synthetic tool result, so no MCP server runs, then checks the layout
//! with two `ui_layout` steps, at 320 px and at 700 px, with explicit thresholds.
//!
//! The example runs both through the real visual runner, the same `run_visual`
//! that `cargo pmcp test run --widgets-dir ... --strict` uses: mcp-preview on
//! `127.0.0.1:0` with the widget sandboxed, and one headless Chrome. Strict
//! mode turns the broken card's layout finding into a failed step. It prints
//! each run's summary and the findings of each layout step, then
//!
//! ```text
//! broken: exit 1
//! fixed: exit 0
//! ```
//!
//! and exits 0 only when the broken card's run exited 1 and the fixed card's
//! run exited 0; otherwise it exits 1 naming the run that did not.
//!
//! ```text
//! cargo run -p cargo-pmcp --example visual_layout
//! ```
//!
//! The same pair from the command line:
//!
//! ```text
//! cargo pmcp test run --widgets-dir cargo-pmcp/examples/fixtures/visual/widgets \
//!     --scenarios cargo-pmcp/examples/fixtures/visual/layout-broken.visual.yaml --strict
//! ```
//!
//! Chrome runs with its process sandbox unless `PMCP_CHROME_NO_SANDBOX=1`.
//! Evidence (a screenshot, the DOM, the bridge log) for the failing layout step
//! goes under `{target}/pmcp-visual/{run_id}`.

use anyhow::Result;
use cargo_pmcp::visual_run::{render_summary, resolve_target_dir, run_visual, VisualRunOptions};
use mcp_tester::visual_core::{ArtifactPolicy, ScenarioRunReport};
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;

/// The shipped fixtures, relative to this crate.
const FIXTURES: &str = "examples/fixtures/visual";

/// The exit code each fixture's strict run must have.
const EXPECTED: [(&str, i32); 2] = [("broken", 1), ("fixed", 0)];

/// The options for one strict, server-less run of `layout-{variant}`.
fn run_options(variant: &str) -> VisualRunOptions {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURES);
    let chrome_no_sandbox = std::env::var("PMCP_CHROME_NO_SANDBOX").is_ok_and(|v| v == "1");
    VisualRunOptions {
        url: String::new(),
        scenarios: vec![fixtures.join(format!("layout-{variant}.visual.yaml"))],
        transport: None,
        json: false,
        headed: false,
        artifacts: ArtifactPolicy::OnFailure,
        widget_sandbox: true,
        chrome_no_sandbox,
        target_dir: resolve_target_dir(),
        verbose: false,
        widgets_dir: Some(fixtures.join("widgets")),
        strict: true,
    }
}

/// The findings of every layout step of `report`, one line each.
fn layout_lines(report: &ScenarioRunReport) -> Vec<String> {
    let mut lines = Vec::new();
    for step in report.scenarios.iter().flat_map(|s| &s.step_results) {
        let Some(findings) = step
            .response
            .as_ref()
            .and_then(|r| r.get("findings"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        lines.push(format!(
            "  {}: {} finding(s)",
            step.step_name,
            findings.len()
        ));
        lines.extend(findings.iter().map(finding_line));
    }
    lines
}

/// One finding as `    check element: detail`.
fn finding_line(finding: &Value) -> String {
    let field = |key: &str| finding.get(key).and_then(Value::as_str).unwrap_or("?");
    format!(
        "    {} {}: {}",
        field("check"),
        field("element"),
        field("detail")
    )
}

/// Run `layout-{variant}` strict and print what it found; returns its exit code.
async fn run_variant(variant: &str) -> Result<i32> {
    println!("== layout-{variant} (--strict, no server) ==");
    let report = run_visual(run_options(variant)).await?;
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    print!("{}", render_summary(&report));
    for line in layout_lines(&report) {
        println!("{line}");
    }
    Ok(report.exit_code)
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    let mut wrong = Vec::new();
    let mut codes = Vec::new();
    for (variant, expected) in EXPECTED {
        let code = run_variant(variant).await?;
        codes.push((variant, code));
        if code != expected {
            wrong.push(format!("{variant} exited {code}, expected {expected}"));
        }
    }
    for (variant, code) in codes {
        println!("{variant}: exit {code}");
    }
    std::io::stdout().flush()?;
    if wrong.is_empty() {
        return Ok(());
    }
    eprintln!("visual_layout: {}", wrong.join("; "));
    std::process::exit(1);
}
