//! `cargo pmcp test glance`: check a server's glances against the contract.
//!
//! A glance is a small summary a phone shows as a widget. The rules are
//! `pmcp::server::glance`, applied here through `mcp_tester::GlanceValidator`.

use anyhow::{Context, Result};
use clap::ValueEnum;
use colored::Colorize;
use mcp_tester::{GlanceValidator, ServerTester, TestCategory, TestReport, TestResult};
use pmcp::types::protocol::{Era, ProtocolVersion, PROTOCOL_VERSION_2026_07_28};
use pmcp::types::ListResourcesResult;
use std::time::Duration;

use super::TestFormatValue;
use crate::commands::auth;
use crate::commands::flags::AuthFlags;
use crate::commands::GlobalFlags;

/// A list longer than this many pages is not walked further.
const MAX_PAGES: usize = 20;

/// The protocol version a server speaks when it does not serve 2026-07-28.
const OLDER_PROTOCOL: &str = "2025-11-25";

/// Which protocol version the check speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Protocol {
    /// 2026-07-28 when the server serves it, else 2025-11-25.
    Auto,
    /// MCP 2026-07-28: one request, no `initialize`.
    #[value(name = "2026-07-28")]
    V2,
    /// MCP 2025-11-25.
    #[value(name = "2025-11-25")]
    V1,
}

/// Connect on the first protocol version that works, 2026-07-28 first.
async fn connect(
    url: &str,
    protocol: Protocol,
    timeout: u64,
    auth_flags: &AuthFlags,
) -> Result<ServerTester> {
    let middleware = auth::resolve_auth_middleware(url, &auth_flags.resolve()).await?;
    let attempts: &[bool] = match protocol {
        Protocol::Auto => &[true, false],
        Protocol::V2 => &[true],
        Protocol::V1 => &[false],
    };
    let mut errors = Vec::new();
    for &v2 in attempts {
        let tester = ServerTester::new(
            url,
            Duration::from_secs(timeout),
            false,
            None,
            Some("http"),
            middleware.clone(),
        )
        .context("Failed to create server tester")?;
        let (mut tester, version) = if v2 {
            let pin = ProtocolVersion(PROTOCOL_VERSION_2026_07_28.to_string());
            (
                tester.with_protocol_version(pin),
                PROTOCOL_VERSION_2026_07_28,
            )
        } else {
            (tester, OLDER_PROTOCOL)
        };
        let error = match tester.run_quick_test().await {
            Ok(report) if !report.has_failures() => return Ok(tester),
            Ok(report) => report.tests.iter().find_map(|t| t.error.clone()),
            Err(error) => Some(error.to_string()),
        };
        let error = error.unwrap_or_else(|| "the connection check failed".to_string());
        errors.push(format!("on {version}: {error}"));
    }
    anyhow::bail!("Could not connect to {url}: {}", errors.join("; "))
}

/// Walk the pages after the first and report a glance found on any of them.
async fn later_pages(tester: &mut ServerTester, first: &ListResourcesResult) -> Vec<TestResult> {
    let mut results = Vec::new();
    let mut cursor = first.next_cursor.clone();
    for _ in 0..MAX_PAGES {
        let Some(next) = cursor.take() else { break };
        match tester.list_resources_page(Some(next)).await {
            Ok(page) => {
                results.extend(GlanceValidator.validate_later_page(&page));
                cursor = page.next_cursor;
            },
            Err(error) => {
                results.push(TestResult::warning(
                    "Later pages of the resource list",
                    TestCategory::Resources,
                    Duration::ZERO,
                    format!("could not be read: {error}"),
                ));
                break;
            },
        }
    }
    results
}

/// Read every glance and check it.
async fn read_glances(tester: &mut ServerTester, uris: &[String]) -> Vec<TestResult> {
    let v2 = tester.era() == Era::V2;
    let mut results = Vec::new();
    for uri in uris {
        match tester.read_resource(uri).await {
            Ok(read) => {
                results.extend(GlanceValidator.validate_read(uri, &read));
                if v2 {
                    results.push(GlanceValidator.validate_read_hints(uri, &read));
                }
            },
            Err(error) => results.push(TestResult::failed(
                format!("Glance {uri}"),
                TestCategory::Resources,
                Duration::ZERO,
                format!("resources/read failed: {error}"),
            )),
        }
    }
    results
}

fn older_protocol_warning() -> TestResult {
    TestResult::warning(
        "Protocol 2026-07-28",
        TestCategory::Resources,
        Duration::ZERO,
        "this check ran on 2025-11-25. A phone reads a glance with one 2026-07-28 request, and \
         the cache hints exist only there, so they were not checked. Add 2026-07-28 with \
         `.with_supported_protocol_versions(..)`",
    )
}

/// Execute `cargo pmcp test glance`.
pub async fn execute(
    url: String,
    protocol: Protocol,
    strict: bool,
    timeout: u64,
    format: TestFormatValue,
    auth_flags: &AuthFlags,
    global_flags: &GlobalFlags,
) -> Result<()> {
    let pretty = matches!(format, TestFormatValue::Pretty) && global_flags.should_output();
    if pretty {
        println!();
        println!("{}", "Glance check".bright_cyan().bold());
        println!("  URL: {}", url.bright_white());
    }

    let mut tester = connect(&url, protocol, timeout, auth_flags).await?;
    let v2 = tester.era() == Era::V2;
    let first = tester
        .list_resources()
        .await
        .context("resources/list failed")?;
    let uris: Vec<String> = GlanceValidator::glances(&first.resources)
        .into_iter()
        .map(|entry| entry.uri.clone())
        .collect();
    if pretty {
        let version = if v2 {
            PROTOCOL_VERSION_2026_07_28
        } else {
            OLDER_PROTOCOL
        };
        println!("  Protocol: {version}");
        println!("  Glances: {}", uris.len());
        println!();
    }

    let mut results = GlanceValidator.validate_list(&first);
    results.extend(later_pages(&mut tester, &first).await);
    if uris.is_empty() {
        let found = results.iter().any(|r| r.error.is_some());
        if !found {
            if pretty {
                println!("   {} This server offers no glances", "i".bright_cyan());
                println!();
            }
            return Ok(());
        }
    } else if v2 {
        results.push(GlanceValidator.validate_list_hints(&first));
    } else {
        results.push(older_protocol_warning());
    }
    results.extend(read_glances(&mut tester, &uris).await);

    let mut report = TestReport::new();
    for result in results {
        report.add_test(result);
    }
    if strict {
        report.apply_strict_mode();
    }
    report.print(match format {
        TestFormatValue::Json => mcp_tester::OutputFormat::Json,
        TestFormatValue::Pretty => mcp_tester::OutputFormat::Pretty,
    });
    if report.has_failures() {
        anyhow::bail!("Glance check failed - see errors above");
    }
    if pretty {
        println!(
            "{} {}",
            "✓".green().bold(),
            "Glance check passed".green().bold()
        );
        println!();
    }
    Ok(())
}
