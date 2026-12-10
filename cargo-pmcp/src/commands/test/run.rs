//! Run tests locally against an MCP server

use anyhow::Result;
use colored::Colorize;
use mcp_tester::run_scenario_with_transport;
use std::path::{Path, PathBuf};

use super::visual_run::{
    discover_scenarios, render_summary, resolve_target_dir, run_discovered, DiscoveredScenario,
    VisualExit, VisualRunOptions,
};
use crate::commands::flags::{AuthFlags, AuthMethod, ServerFlags};
use crate::commands::GlobalFlags;

/// How `test run` reports, and how the visual path runs (D-10, D-14, D-15).
#[derive(Debug, Clone, Copy)]
pub struct RunOutput {
    /// `--format json`: stdout carries exactly one report; decided before any print
    pub json: bool,
    /// `--headed`
    pub headed: bool,
    /// `--artifacts`
    pub artifacts: mcp_tester::visual_core::ArtifactPolicy,
    /// False with `--unsandboxed-widget`
    pub widget_sandbox: bool,
    /// `--chrome-no-sandbox` / `PMCP_CHROME_NO_SANDBOX`
    pub chrome_no_sandbox: bool,
}

/// Run test scenarios against a local or remote MCP server
pub fn execute(
    server_flags: ServerFlags,
    port: u16,
    scenarios: Option<PathBuf>,
    transport: Option<String>,
    auth_flags: &AuthFlags,
    output: RunOutput,
    global_flags: &GlobalFlags,
) -> Result<()> {
    // Warn if auth is configured: run_scenario_with_transport() does not yet support auth passthrough
    let auth_method = auth_flags.resolve();
    if !matches!(auth_method, AuthMethod::None) {
        eprintln!(
            "Warning: Auth flags are accepted but run_scenario_with_transport does not yet \
             support auth passthrough. For authenticated servers, use `cargo pmcp test check` \
             to verify connectivity."
        );
    }

    let detailed = global_flags.verbose;
    let (target_url, server) = server_flags.resolve_url(port)?;

    // Determine the scenarios file or directory
    let scenarios_dir = if let Some(dir) = scenarios {
        dir
    } else if let Some(server) = &server {
        PathBuf::from("scenarios").join(server)
    } else {
        // Try to find scenarios in current directory
        PathBuf::from("scenarios")
    };

    // One discovery-and-parse pass, before any output: it decides the route.
    // Every visual file, and json mode, sends the WHOLE run to the report path.
    let discovered = if scenarios_dir.exists() {
        discover_scenarios(&scenarios_dir)?
    } else {
        Vec::new()
    };
    // Nothing to run is never a pass (D-10, WR-03). json mode reaches the same
    // verdict through the report route: one report with exit_code 2.
    if discovered.is_empty() && !output.json {
        return Err(nothing_discovered(&scenarios_dir, global_flags));
    }
    if output.json || discovered.iter().any(|d| d.visual) {
        let opts = VisualRunOptions {
            url: target_url,
            scenarios: vec![scenarios_dir],
            transport,
            json: output.json,
            headed: output.headed,
            artifacts: output.artifacts,
            widget_sandbox: output.widget_sandbox,
            chrome_no_sandbox: output.chrome_no_sandbox,
            target_dir: resolve_target_dir(),
            verbose: detailed,
        };
        return run_visual_route(&opts, discovered, global_flags);
    }

    print_legacy_banner(server.as_deref(), port, &target_url, global_flags);

    let legacy_files: Vec<PathBuf> = discovered.into_iter().map(|d| d.path).collect();
    let test_result: Result<LegacyTally> = run_scenario_files(
        &scenarios_dir,
        &legacy_files,
        &target_url,
        transport.as_deref(),
        detailed,
        global_flags,
    );

    report_legacy_result(test_result, &scenarios_dir, global_flags)
}

/// The legacy route's banner: the heading, the prerequisites when a named
/// server is targeted, and the target URL.
fn print_legacy_banner(
    server: Option<&str>,
    port: u16,
    target_url: &str,
    global_flags: &GlobalFlags,
) {
    if !global_flags.should_output() {
        return;
    }
    println!("\n{}", "Running MCP server tests".bright_cyan().bold());
    println!("{}", "─────────────────────────────────────".bright_cyan());
    if let Some(server) = server {
        println!("\n{}", "Prerequisites:".bright_white().bold());
        println!("  {} Server must be running on port {}", "→".blue(), port);
        println!(
            "  {} Run in another terminal: {}",
            "→".blue(),
            format!("cargo pmcp dev --server {}", server).bright_cyan()
        );
    }

    // Run tests
    println!("\n{}", "Running tests".bright_white().bold());
    println!("  {} Target: {}", "→".blue(), target_url);
}

/// How one legacy scenario file ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegacyOutcome {
    /// It ran and passed
    Passed,
    /// It failed (or could not be run)
    Failed,
    /// It succeeded while none of its main steps ran on preview
    /// ([`mcp_tester::NothingRan`])
    NothingRan,
}

/// The legacy route's per-run count of scenario outcomes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LegacyTally {
    /// Scenario files run
    scenarios: usize,
    /// Scenarios that failed
    failed: usize,
    /// Scenarios that ran no main step on preview
    nothing_ran: usize,
}

impl LegacyTally {
    fn add(&mut self, outcome: LegacyOutcome) {
        self.scenarios += 1;
        match outcome {
            LegacyOutcome::Passed => {},
            LegacyOutcome::Failed => self.failed += 1,
            LegacyOutcome::NothingRan => self.nothing_ran += 1,
        }
    }
}

/// Print the legacy route's closing lines and turn its outcome into the
/// command result (D-10, D-16):
///
/// - no scenario ran a main step on preview: exit 2 through [`VisualExit`]
///   (2 dominates 1, as in the report route's `exit_code`);
/// - any scenario failed: "Tests failed";
/// - else `Ok`, with a line counting the scenarios that ran nothing.
fn report_legacy_result(
    test_result: Result<LegacyTally>,
    scenarios_dir: &Path,
    global_flags: &GlobalFlags,
) -> Result<()> {
    if global_flags.should_output() {
        println!();
        println!("{}", "═════════════════════════════════════".bright_cyan());
    }
    let tally = test_result?;
    if tally.nothing_ran == tally.scenarios {
        return Err(nothing_ran_anywhere(tally.scenarios, global_flags));
    }
    if tally.failed > 0 {
        print_legacy_failed(scenarios_dir, global_flags);
        anyhow::bail!("Tests failed");
    }
    print_legacy_passed(tally.nothing_ran, global_flags);
    Ok(())
}

/// The closing line and the exit-2 error for a legacy run in which no
/// scenario ran a main step on preview (review-2 WR-02).
fn nothing_ran_anywhere(scenarios: usize, global_flags: &GlobalFlags) -> anyhow::Error {
    if global_flags.should_output() {
        println!(
            "{} Nothing ran on preview: every main step needs a real host",
            "✗".red().bold()
        );
        println!("{}", "═════════════════════════════════════".bright_cyan());
    }
    VisualExit {
        code: 2,
        message: format!(
            "nothing ran: no scenario ran a main step on preview ({scenarios} scenario(s); \
             every main step needs a real host)"
        ),
    }
    .into()
}

/// The closing lines of a legacy run with a failed scenario.
fn print_legacy_failed(scenarios_dir: &Path, global_flags: &GlobalFlags) {
    println!("{} Some tests failed", "✗".red().bold());
    if global_flags.should_output() {
        println!("{}", "═════════════════════════════════════".bright_cyan());
        println!("\n{}", "Troubleshooting:".bright_white().bold());
        println!("  - Review scenario files in {}", scenarios_dir.display());
        println!("  - Check server logs for errors");
        println!("  - Run with --verbose for more output");
    }
}

/// The closing lines of a passing legacy run, counting the scenarios that
/// ran no main step on preview (reported, not failing: D-16).
fn print_legacy_passed(nothing_ran: usize, global_flags: &GlobalFlags) {
    if !global_flags.should_output() {
        return;
    }
    println!("{} All tests passed!", "✓".green().bold());
    if nothing_ran > 0 {
        println!(
            "  {nothing_ran} scenario(s) ran no main step on preview (every main step needs a real host)"
        );
    }
    println!("{}", "═════════════════════════════════════".bright_cyan());
}

/// The hint and the exit-2 error for a `--scenarios` path that gave no
/// scenario file: the path does not exist, or a directory holds no `.yaml` /
/// `.yml` file. `main` exits with the [`VisualExit`] code.
fn nothing_discovered(scenarios_dir: &Path, global_flags: &GlobalFlags) -> anyhow::Error {
    if global_flags.should_output() {
        if scenarios_dir.exists() {
            println!(
                "  {} No scenarios found in {}",
                "⚠".yellow(),
                scenarios_dir.display()
            );
        } else {
            println!(
                "  {} No scenarios directory found at {}",
                "⚠".yellow(),
                scenarios_dir.display()
            );
        }
        println!("    Run 'cargo pmcp test generate' to create test scenarios");
    }
    VisualExit {
        code: 2,
        message: format!(
            "no scenario ran: no scenario files at {}",
            scenarios_dir.display()
        ),
    }
    .into()
}

/// Run the discovered legacy scenario files via `run_scenario_with_transport`,
/// returning how each ended. `scenarios_dir` may be a single file.
fn run_scenario_files(
    scenarios_dir: &Path,
    scenarios: &[PathBuf],
    target_url: &str,
    transport: Option<&str>,
    detailed: bool,
    global_flags: &GlobalFlags,
) -> Result<LegacyTally> {
    if global_flags.should_output() {
        println!(
            "  {} Running {} scenario file(s) from {}",
            "→".blue(),
            scenarios.len(),
            scenarios_dir.display()
        );
    }

    let mut tally = LegacyTally::default();
    for scenario_path in scenarios {
        if global_flags.should_output() {
            println!("\n  Testing: {}", scenario_path.display());
        }
        tally.add(run_single_scenario(
            scenario_path,
            target_url,
            transport,
            detailed,
        )?);
    }
    Ok(tally)
}

/// Run every discovered file through the visual runner on ONE multi-thread
/// runtime (never one per file: Chrome's handler task lives in it), and
/// report. In json mode stdout carries only the report and every other line
/// goes to stderr. A non-zero report exit code returns [`VisualExit`], which
/// `main` turns into the process exit code (D-16).
fn run_visual_route(
    opts: &VisualRunOptions,
    discovered: Vec<DiscoveredScenario>,
    global_flags: &GlobalFlags,
) -> Result<()> {
    if !opts.json && global_flags.should_output() {
        println!("\n{}", "Running MCP server tests".bright_cyan().bold());
        println!("{}", "─────────────────────────────────────".bright_cyan());
        println!("  {} Target: {}", "→".blue(), opts.url);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let report = runtime.block_on(run_discovered(opts, discovered))?;
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render_summary(&report));
    }
    VisualExit::check(&report)
}

/// Execute a single scenario file and log how it ended: passed, failed, or
/// nothing ran (a [`mcp_tester::NothingRan`] from `run_scenario_with_transport`).
fn run_single_scenario(
    scenario_path: &std::path::Path,
    target_url: &str,
    transport: Option<&str>,
    detailed: bool,
) -> Result<LegacyOutcome> {
    let result = tokio::runtime::Runtime::new()?.block_on(async {
        run_scenario_with_transport(
            scenario_path.to_str().unwrap(),
            target_url,
            detailed,
            transport,
        )
        .await
    });

    Ok(legacy_outcome(result))
}

/// Log a scenario's result and classify it.
fn legacy_outcome(result: Result<()>) -> LegacyOutcome {
    match result {
        Ok(()) => {
            println!("  {} Passed", "✓".green());
            LegacyOutcome::Passed
        },
        Err(e) if e.downcast_ref::<mcp_tester::NothingRan>().is_some() => {
            println!("  {} {}", "⚠".yellow(), e);
            LegacyOutcome::NothingRan
        },
        Err(e) => {
            println!("  {} Failed: {}", "✗".red(), e);
            LegacyOutcome::Failed
        },
    }
}
