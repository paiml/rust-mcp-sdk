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
    output: &RunOutput,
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

    if global_flags.should_output() {
        println!("\n{}", "Running MCP server tests".bright_cyan().bold());
        println!("{}", "─────────────────────────────────────".bright_cyan());
    }

    if global_flags.should_output() {
        if let Some(server) = &server {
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

    let legacy_files: Vec<PathBuf> = discovered
        .into_iter()
        .map(|d| d.path)
        .filter(|p| is_yaml(p))
        .collect();
    let test_result: Result<bool> = run_scenarios_if_present(
        &scenarios_dir,
        &legacy_files,
        &target_url,
        transport.as_deref(),
        detailed,
        global_flags,
    );

    if global_flags.should_output() {
        println!();
        println!("{}", "═════════════════════════════════════".bright_cyan());
    }

    match test_result {
        Ok(true) => {
            if global_flags.should_output() {
                println!("{} All tests passed!", "✓".green().bold());
                println!("{}", "═════════════════════════════════════".bright_cyan());
            }
            Ok(())
        },
        Ok(false) => {
            println!("{} Some tests failed", "✗".red().bold());
            if global_flags.should_output() {
                println!("{}", "═════════════════════════════════════".bright_cyan());
                println!("\n{}", "Troubleshooting:".bright_white().bold());
                println!("  - Review scenario files in {}", scenarios_dir.display());
                println!("  - Check server logs for errors");
                println!("  - Run with --verbose for more output");
            }
            anyhow::bail!("Tests failed");
        },
        Err(e) => Err(e),
    }
}

/// Run the discovered legacy scenario files via `run_scenario_with_transport`,
/// returning whether all passed. Handles the "no scenarios" / "no directory"
/// cases with user-facing hints. `scenarios_dir` may be a single file.
fn run_scenarios_if_present(
    scenarios_dir: &Path,
    scenarios: &[PathBuf],
    target_url: &str,
    transport: Option<&str>,
    detailed: bool,
    global_flags: &GlobalFlags,
) -> Result<bool> {
    if !scenarios_dir.exists() || is_empty_dir(scenarios_dir)? {
        if global_flags.should_output() {
            println!(
                "  {} No scenarios directory found at {}",
                "⚠".yellow(),
                scenarios_dir.display()
            );
            println!("    Run 'cargo pmcp test generate' to create test scenarios");
        }
        return Ok(true);
    }

    if scenarios.is_empty() {
        if global_flags.should_output() {
            println!(
                "  {} No scenarios found in {}",
                "⚠".yellow(),
                scenarios_dir.display()
            );
            println!("    Run 'cargo pmcp test generate' to create test scenarios");
        }
        return Ok(true);
    }

    if global_flags.should_output() {
        println!(
            "  {} Running {} scenario file(s) from {}",
            "→".blue(),
            scenarios.len(),
            scenarios_dir.display()
        );
    }

    let mut all_passed = true;
    for scenario_path in scenarios {
        if global_flags.should_output() {
            println!("\n  Testing: {}", scenario_path.display());
        }
        if !run_single_scenario(scenario_path, target_url, transport, detailed)? {
            all_passed = false;
        }
    }
    Ok(all_passed)
}

/// True for a directory with no entries (a file is never empty here).
fn is_empty_dir(path: &Path) -> Result<bool> {
    Ok(path.is_dir() && path.read_dir()?.next().is_none())
}

/// The legacy route runs `.yaml`/`.yml` files only, as it always has.
fn is_yaml(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| s == "yaml" || s == "yml")
        .unwrap_or(false)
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

/// Execute a single scenario file and log pass/fail; return whether it passed.
fn run_single_scenario(
    scenario_path: &std::path::Path,
    target_url: &str,
    transport: Option<&str>,
    detailed: bool,
) -> Result<bool> {
    let result = tokio::runtime::Runtime::new()?.block_on(async {
        run_scenario_with_transport(
            scenario_path.to_str().unwrap(),
            target_url,
            detailed,
            transport,
        )
        .await
    });

    match result {
        Ok(_) => {
            println!("  {} Passed", "✓".green());
            Ok(true)
        },
        Err(e) => {
            println!("  {} Failed: {}", "✗".red(), e);
            Ok(false)
        },
    }
}
