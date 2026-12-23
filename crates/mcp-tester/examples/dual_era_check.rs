//! Example: check an MCP server under both protocol versions.
//!
//! MCP 2025-11-25 and MCP 2026-07-28 are different wire protocols. A pmcp
//! server serves the first by default and both when it opts in. This example
//! shows the two library calls behind `cargo pmcp test conformance --dual-run`:
//!
//! - [`mcp_tester::run_dual_conformance`] detects which versions an endpoint
//!   serves, runs the conformance suite once per version and compares them.
//! - [`mcp_tester::conformance::classify_v2_preflight`] judges a CORS preflight
//!   answer for the request headers 2026-07-28 adds. A gateway that omits one
//!   stops every browser client.
//!
//! Usage:
//!   cargo run -p mcp-tester --example dual_era_check
//!   cargo run -p mcp-tester --example dual_era_check -- http://127.0.0.1:8147/
//!
//! Without a URL it runs offline and prints how preflight answers are judged.
//! With a URL it runs the dual conformance check against that server and exits
//! non-zero on a finding. A server to try it on:
//!   cargo run --features full --example s47_v2_stateless_mrtr

use mcp_tester::conformance::{classify_v2_preflight, V2_REQUEST_HEADERS};
use mcp_tester::{era_support_summary, run_dual_conformance, DualRunOptions};
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1) {
        Some(url) => check_server(&url).await,
        None => {
            show_preflight_verdicts();
            Ok(())
        },
    }
}

/// Offline: what the preflight check says about four typical answers.
fn show_preflight_verdicts() {
    println!(
        "A 2026-07-28 request carries: {}",
        V2_REQUEST_HEADERS.join(", ")
    );
    println!("How a CORS preflight answer is judged:\n");

    let answers: [(&str, u16, Option<&str>); 4] = [
        (
            "allows all three",
            204,
            Some("content-type, mcp-protocol-version, mcp-method, mcp-name"),
        ),
        ("allows any header", 200, Some("*")),
        (
            "a list written before 2026-07-28",
            204,
            Some("content-type, mcp-session-id, mcp-protocol-version"),
        ),
        ("no CORS support at all", 405, None),
    ];
    for (label, status, allow_headers) in answers {
        let (verdict, detail) = classify_v2_preflight(status, allow_headers);
        println!("  {label}\n      {verdict:?}: {detail}");
    }
}

/// Online: run the suite once per protocol version the server serves.
async fn check_server(url: &str) -> anyhow::Result<()> {
    let options = DualRunOptions {
        strict: false,
        domains: None,
        timeout: Duration::from_secs(30),
        insecure: false,
        api_key: None,
        oauth_middleware: None,
        // A failed 2026-07-28 test or an unexpected difference fails the run.
        fail_on_era_findings: true,
    };
    let outcome = run_dual_conformance(url, &options).await?;

    println!(
        "Protocol versions: {}",
        era_support_summary(outcome.support)
    );
    match &outcome.comparison {
        Some(comparison) => comparison.print_to_writer(&mut std::io::stdout())?,
        None => println!("One version served, so there is nothing to compare."),
    }

    let summary = &outcome.report.summary;
    println!(
        "{} tests: {} passed, {} failed, {} warnings",
        summary.total, summary.passed, summary.failed, summary.warnings
    );
    if outcome.report.has_failures() {
        anyhow::bail!("the server has findings; see the report above");
    }
    Ok(())
}
