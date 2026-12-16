//! The shortlist MCP App fixture for visual scenario testing (Phase 130, D-20).
//!
//! The fixture is a two-tool MCP App server: `show_shortlist` renders episode cards,
//! and `save_episode` saves one. Both tools link to the `ui://app/shortlist` widget,
//! whose model-context update uses a STRING JSON-RPC id.
//!
//! # Modes
//!
//! `--serve` starts the fixture on `127.0.0.1`, prints exactly one line
//! `FIXTURE_URL=http://127.0.0.1:{port}` and serves until Ctrl-C. The visual runner
//! never manages the server under test (D-08), so this is how an agent or CI starts
//! it:
//!
//! ```text
//! cargo run -p cargo-pmcp --example visual_shortlist -- --serve
//! # FIXTURE_URL=http://127.0.0.1:53017
//! cargo pmcp test run http://127.0.0.1:53017 \
//!     --scenarios cargo-pmcp/examples/fixtures/visual/shortlist-w6-w8.visual.yaml
//! ```
//!
//! `--serve` options:
//! - `--port N` listens on port N (default 0, any free port).
//! - `--save-delay-ms N` is how long each save takes (default 300).
//! - `--fail-saves tool-error` makes every save return a JSON-RPC error.
//! - `--fail-saves is-error` makes every save return a result with `isError: true`.
//!
//! With no arguments the example runs the whole visual pipeline in-process
//! (D-20). It starts the fixture on a free port, then runs the canonical W6-W8
//! scenario (`examples/fixtures/visual/shortlist-w6-w8.visual.yaml`) through the
//! real visual runner, the same `run_visual` that `cargo pmcp test run` uses.
//! That runner binds mcp-preview on `127.0.0.1:0` with the widget sandboxed,
//! launches one headless Chrome, and taps the widget with CDP input events. The
//! example prints the run summary and exits with the report's D-16 exit code: 0
//! when every step passed, 1 when a step failed, 2 for a selector, parse or
//! setup error. A healthy run ends with:
//!
//! ```text
//! totals: 11 passed, 0 failed, 0 selector errors, 0 blocked, 4 real-host-only, 11 executed
//! 4 steps need a real host
//! ```
//!
//! Chrome runs with its process sandbox unless `PMCP_CHROME_NO_SANDBOX=1`. Evidence
//! for a failing step goes under `{target}/pmcp-visual/{run_id}`.
//!
//! `--check` starts the fixture on a free port, connects to it with `mcp-tester`,
//! lists the tools, reads the widget and prints a three-line summary. It needs no
//! browser, and exits 0 when everything answers.
//!
//! An unknown flag prints usage to stderr and exits 2.

// Why: the fixture module is shared with tests/visual_fixture.rs, and each mount
// site uses a different subset of its items.
#[allow(dead_code)]
#[path = "fixtures/visual/fixture_server.rs"]
mod fixture_server;

use anyhow::{bail, Context, Result};
use cargo_pmcp::visual_run::{render_summary, resolve_target_dir, run_visual, VisualRunOptions};
use fixture_server::{start_fixture, FailMode, WIDGET_URI};
use mcp_tester::visual_core::ArtifactPolicy;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "usage: visual_shortlist [--check] \
| --serve [--port N] [--save-delay-ms N] [--fail-saves tool-error|is-error]";

/// How long each save takes in the in-process run and by default under `--serve`.
const DEFAULT_SAVE_DELAY_MS: u64 = 300;

/// The canonical W6-W8 scenario, relative to the cargo-pmcp manifest directory.
const W6_W8_SCENARIO: &str = "examples/fixtures/visual/shortlist-w6-w8.visual.yaml";

#[derive(Debug)]
struct ServeOptions {
    port: u16,
    save_delay_ms: u64,
    fail: FailMode,
}

#[derive(Debug)]
enum Mode {
    Run,
    Serve(ServeOptions),
    Check,
}

fn parse_fail_mode(value: &str) -> Result<FailMode, String> {
    match value {
        "tool-error" => Ok(FailMode::ToolError),
        "is-error" => Ok(FailMode::IsErrorResult),
        other => Err(format!(
            "--fail-saves expects tool-error or is-error, got `{other}`"
        )),
    }
}

fn flag_value<'a>(
    it: &mut impl Iterator<Item = &'a String>,
    flag: &str,
) -> Result<&'a str, String> {
    it.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse_serve(rest: &[String]) -> Result<ServeOptions, String> {
    let mut opts = ServeOptions {
        port: 0,
        save_delay_ms: DEFAULT_SAVE_DELAY_MS,
        fail: FailMode::None,
    };
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let value = flag_value(&mut it, flag)?;
        match flag.as_str() {
            "--port" => opts.port = value.parse().map_err(|e| format!("--port: {e}"))?,
            "--save-delay-ms" => {
                opts.save_delay_ms = value.parse().map_err(|e| format!("--save-delay-ms: {e}"))?;
            },
            "--fail-saves" => opts.fail = parse_fail_mode(value)?,
            other => return Err(format!("unknown flag `{other}`")),
        }
    }
    Ok(opts)
}

fn parse_args(args: &[String]) -> Result<Mode, String> {
    match args {
        [] => Ok(Mode::Run),
        [only] if only == "--check" => Ok(Mode::Check),
        [first, rest @ ..] if first == "--serve" => parse_serve(rest).map(Mode::Serve),
        [first, ..] => Err(format!("unknown argument `{first}`")),
    }
}

/// The widget HTML from a `resources/read` result (empty when there is none).
fn widget_html(result: &pmcp::types::ReadResourceResult) -> &str {
    result
        .contents
        .iter()
        .find_map(|c| match c {
            pmcp::types::Content::Resource { text: Some(t), .. } => Some(t.as_str()),
            _ => None,
        })
        .unwrap_or_default()
}

async fn serve(opts: ServeOptions) -> Result<()> {
    let fixture = start_fixture(opts.port, opts.save_delay_ms).await?;
    fixture.state.set_fail_mode(opts.fail);
    let mut out = std::io::stdout().lock();
    writeln!(out, "FIXTURE_URL={}", fixture.url)?;
    out.flush()?;
    drop(out);
    tokio::signal::ctrl_c().await.context("wait for Ctrl-C")?;
    Ok(())
}

async fn check() -> Result<()> {
    let fixture = start_fixture(0, 0).await?;
    let mut tester = mcp_tester::ServerTester::new(
        &fixture.url,
        Duration::from_secs(30),
        false,
        None,
        Some("http"),
        None,
    )?;
    let init = tester.run_quick_test().await?;
    if init.has_failures() {
        bail!("initialize against {} failed", fixture.url);
    }
    let tools = tester.list_tools().await?;
    let mut names: Vec<String> = tools.tools.iter().map(|t| t.name.clone()).collect();
    names.sort();
    let widget = tester.read_resource(WIDGET_URI).await?;
    let bytes = widget_html(&widget).len();
    if bytes == 0 {
        bail!("{WIDGET_URI} returned no HTML");
    }
    println!("tools: {}", names.join(", "));
    println!("widget bytes: {bytes}");
    println!("ok");
    Ok(())
}

/// The options the in-process run hands to the visual runner.
fn run_options(url: String) -> VisualRunOptions {
    let chrome_no_sandbox = std::env::var("PMCP_CHROME_NO_SANDBOX").is_ok_and(|v| v == "1");
    VisualRunOptions {
        url: Some(url),
        scenarios: vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(W6_W8_SCENARIO)],
        transport: None,
        json: false,
        headed: false,
        artifacts: ArtifactPolicy::OnFailure,
        widget_sandbox: true,
        chrome_no_sandbox,
        target_dir: resolve_target_dir(),
        verbose: false,
        widgets_dir: None,
        strict: false,
    }
}

/// Run W6-W8 in-process against a fresh fixture; returns the D-16 exit code.
async fn run_in_process() -> Result<i32> {
    let fixture = start_fixture(0, DEFAULT_SAVE_DELAY_MS).await?;
    println!("fixture: {}", fixture.url);
    let report = run_visual(run_options(fixture.url.clone())).await?;
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    print!("{}", render_summary(&report));
    Ok(report.exit_code)
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args) {
        Ok(Mode::Run) => {
            let code = run_in_process().await?;
            std::io::stdout().flush()?;
            std::process::exit(code);
        },
        Ok(Mode::Serve(opts)) => serve(opts).await,
        Ok(Mode::Check) => check().await,
        Err(msg) => {
            eprintln!("visual_shortlist: {msg}");
            eprintln!("{USAGE}");
            std::process::exit(2);
        },
    }
}
