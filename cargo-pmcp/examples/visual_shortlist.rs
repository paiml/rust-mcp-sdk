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
//! `--check`, which is also the default with no arguments, starts the fixture on a
//! free port, connects to it with `mcp-tester`, lists the tools, reads the widget
//! and prints a three-line summary. It exits 0 when everything answers.
//!
//! An unknown flag prints usage to stderr and exits 2.

// Why: the fixture module is shared with tests/visual_fixture.rs, and each mount
// site uses a different subset of its items.
#[allow(dead_code)]
#[path = "fixtures/visual/fixture_server.rs"]
mod fixture_server;

use anyhow::{bail, Context, Result};
use fixture_server::{start_fixture, FailMode, WIDGET_URI};
use std::io::Write;
use std::time::Duration;

const USAGE: &str = "usage: visual_shortlist [--check] \
| --serve [--port N] [--save-delay-ms N] [--fail-saves tool-error|is-error]";

#[derive(Debug)]
struct ServeOptions {
    port: u16,
    save_delay_ms: u64,
    fail: FailMode,
}

#[derive(Debug)]
enum Mode {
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
        save_delay_ms: 300,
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
        [] => Ok(Mode::Check),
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

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args) {
        Ok(Mode::Serve(opts)) => serve(opts).await,
        Ok(Mode::Check) => check().await,
        Err(msg) => {
            eprintln!("visual_shortlist: {msg}");
            eprintln!("{USAGE}");
            std::process::exit(2);
        },
    }
}
