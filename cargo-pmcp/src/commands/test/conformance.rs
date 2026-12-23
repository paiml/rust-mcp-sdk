//! MCP protocol conformance validation subcommand for cargo-pmcp
//!
//! Validates any MCP server against the MCP protocol spec. Runs 6 domain
//! groups: Core, Transport, Tools, Resources, Prompts, Tasks.
//!
//! A plain run speaks MCP 2025-11-25. `--dual-run` detects which protocol
//! versions the server serves and, against a server that serves both
//! 2025-11-25 and 2026-07-28, runs the suite once per version and compares
//! them. The orchestration is `mcp_tester::run_dual_conformance`, the same one
//! `mcp-tester conformance --dual-run` uses, so the two commands cannot
//! disagree.

use anyhow::{Context, Result};
use colored::Colorize;
use mcp_tester::post_deploy_report::{
    FailureDetail, PostDeployReport, TestCommand as PdrCommand, TestOutcome,
};
use mcp_tester::{
    ConformanceDomain, ConformanceRunner, DualRunOptions, DualRunReport, EraSupport, TestCategory,
    TestReport, TestStatus,
};
use std::sync::Arc;
use std::time::Duration;

use super::check::emit_infra_error_json;
use super::TestFormatValue;
use crate::commands::auth;
use crate::commands::flags::AuthFlags;
use crate::commands::GlobalFlags;

/// The HTTP middleware chain `cargo pmcp auth` resolves for a URL.
type Middleware = Option<Arc<pmcp::client::http_middleware::HttpMiddlewareChain>>;

/// What `cargo pmcp test conformance` was asked to do.
#[derive(Debug, Clone)]
pub struct ConformanceArgs {
    /// URL of the MCP server to validate.
    pub url: String,
    /// Promote warnings to failures.
    pub strict: bool,
    /// Restrict the suite to these domains.
    pub domain: Option<Vec<String>>,
    /// Run the suite once per protocol version the server serves.
    pub dual_run: bool,
    /// Make the dual run's findings fail the command.
    pub fail_on_era_findings: bool,
    /// Transport override.
    pub transport: Option<String>,
    /// Connection timeout in seconds.
    pub timeout: u64,
}

/// The suite's result: the report that decides the exit code and, for a dual
/// run, what was detected and compared.
struct SuiteRun {
    report: TestReport,
    /// `Some` exactly when `--dual-run` was passed.
    support: Option<EraSupport>,
    comparison: Option<DualRunReport>,
}

/// Execute the `cargo pmcp test conformance` command. Branches on `format`:
/// - [`TestFormatValue::Pretty`] (default) — human-readable terminal output.
/// - [`TestFormatValue::Json`] — emits a single [`PostDeployReport`] on stdout
///   carrying the per-domain summary + per-failure detail for Phase 79
///   verifier consumption (Plan 79-03).
pub async fn execute(
    args: ConformanceArgs,
    format: TestFormatValue,
    auth_flags: &AuthFlags,
    global_flags: &GlobalFlags,
) -> Result<()> {
    check_dual_run_transport(&args)?;
    match format {
        TestFormatValue::Json => execute_json(args, auth_flags).await,
        TestFormatValue::Pretty => execute_pretty(args, auth_flags, global_flags).await,
    }
}

/// `--dual-run` compares HTTP facts (headers, statuses, sessions), so it runs
/// over streamable HTTP only. Refuse another transport instead of ignoring it.
fn check_dual_run_transport(args: &ConformanceArgs) -> Result<()> {
    match args.transport.as_deref() {
        Some(transport) if args.dual_run && transport != "http" => anyhow::bail!(
            "--dual-run works over streamable HTTP only; remove `--transport {transport}` \
             or pass `--transport http`"
        ),
        _ => Ok(()),
    }
}

fn parse_domains(domain: Option<&Vec<String>>) -> Option<Vec<ConformanceDomain>> {
    domain.map(|ds| {
        ds.iter()
            .filter_map(|s| ConformanceDomain::from_str_loose(s))
            .collect::<Vec<_>>()
    })
}

/// Run the suite once, or once per served protocol version under `--dual-run`.
async fn run_suite(args: &ConformanceArgs, middleware: Middleware) -> Result<SuiteRun> {
    let timeout = Duration::from_secs(args.timeout);
    let domains = parse_domains(args.domain.as_ref());

    if args.dual_run {
        let options = DualRunOptions {
            strict: args.strict,
            domains,
            timeout,
            insecure: false,
            api_key: None, // auth handled via middleware
            oauth_middleware: middleware,
            fail_on_era_findings: args.fail_on_era_findings,
        };
        let outcome = mcp_tester::run_dual_conformance(&args.url, &options)
            .await
            .context("Failed to create server tester")?;
        return Ok(SuiteRun {
            report: outcome.report,
            support: Some(outcome.support),
            comparison: outcome.comparison,
        });
    }

    let mut tester = mcp_tester::ServerTester::new(
        &args.url,
        timeout,
        false, // insecure
        None,  // api_key -- auth handled via middleware
        args.transport.as_deref(),
        middleware,
    )
    .context("Failed to create server tester")?;
    let report = ConformanceRunner::new(args.strict, domains)
        .run(&mut tester)
        .await;
    Ok(SuiteRun {
        report,
        support: None,
        comparison: None,
    })
}

/// What to tell the user about a dual run that could not compare two versions.
///
/// `None` when both versions were served (the comparison speaks for itself) and
/// when the endpoint did not answer as MCP at all (the report's failure does).
pub(super) fn single_version_note(support: EraSupport) -> Option<String> {
    match support {
        EraSupport::V1Only => Some(format!(
            "This server serves {}, so the suite ran once.\n{}",
            mcp_tester::era_support_summary(support),
            V2_OPT_IN_HINT
        )),
        EraSupport::V2Only => Some(format!(
            "This server serves {}, so the suite ran once.",
            mcp_tester::era_support_summary(support)
        )),
        EraSupport::Dual | EraSupport::NoEraSpoken | EraSupport::Unreachable => None,
    }
}

/// How a pmcp server starts serving MCP 2026-07-28 next to 2025-11-25.
pub(super) const V2_OPT_IN_HINT: &str = "\
Clients that try MCP 2026-07-28 first are refused and fall back to 2025-11-25.
To serve both, list both versions on the server builder (pmcp 2.18 or later):
    .with_supported_protocol_versions([
        ProtocolVersion(LATEST_PROTOCOL_VERSION.to_string()),
        ProtocolVersion(PROTOCOL_VERSION_2026_07_28.to_string()),
    ])
See the pmcp book, \"Migrating to MCP 2026-07-28 (v2)\".";

/// Pretty (human-readable) execution path.
async fn execute_pretty(
    args: ConformanceArgs,
    auth_flags: &AuthFlags,
    global_flags: &GlobalFlags,
) -> Result<()> {
    if global_flags.should_output() {
        print_header(&args);
    }

    // Resolve authentication middleware
    let auth_method = auth_flags.resolve();
    let middleware = auth::resolve_auth_middleware(&args.url, &auth_method).await?;

    let run = run_suite(&args, middleware).await?;

    if global_flags.should_output() {
        if let Some(support) = run.support {
            print_detected_versions(support);
        }
    }
    if let Some(comparison) = &run.comparison {
        // Best-effort, exactly as `TestReport::print` is.
        let _ = comparison.print_to_writer(&mut std::io::stdout());
    }

    // Print report
    run.report.print(mcp_tester::OutputFormat::Pretty);

    // Print per-domain summary line for CI consumption (D-13)
    if global_flags.should_output() {
        print_domain_summary(&run.report);
    }

    if run.report.has_failures() {
        anyhow::bail!("Conformance validation failed - see errors above");
    }

    if global_flags.should_output() {
        println!(
            "{} {}",
            "OK".green().bold(),
            "Conformance validation passed".green().bold()
        );
        println!();
    }

    Ok(())
}

fn print_header(args: &ConformanceArgs) {
    println!();
    println!("{}", "MCP Protocol Conformance".bright_cyan().bold());
    println!(
        "{}",
        "--------------------------------------------".bright_cyan()
    );
    println!("  URL: {}", args.url.bright_white());
    if args.strict {
        println!("  Strict: {}", "yes".bright_yellow());
    }
    if let Some(ref domains) = args.domain {
        println!("  Domains: {}", domains.join(", ").bright_white());
    }
    if args.dual_run {
        let gate = if args.fail_on_era_findings {
            "yes (findings fail the run)"
        } else {
            "yes (report only)"
        };
        println!("  Dual run: {}", gate.bright_white());
    }
    println!();
}

fn print_detected_versions(support: EraSupport) {
    println!(
        "  Protocol versions: {}",
        mcp_tester::era_support_summary(support).bright_white()
    );
    if let Some(note) = single_version_note(support) {
        println!();
        println!("{}", note.yellow());
    }
    println!();
}

/// Print a single-line per-domain summary for CI consumption.
///
/// Output format: `Conformance: Core=PASS Transport=PASS Tools=PASS Resources=SKIP Prompts=PASS Tasks=SKIP`
/// This line is easy to grep/parse in CI pipelines.
fn print_domain_summary(report: &TestReport) {
    let domains = [
        ("Core", TestCategory::Core),
        ("Transport", TestCategory::Transport),
        ("Tools", TestCategory::Tools),
        ("Resources", TestCategory::Resources),
        ("Prompts", TestCategory::Prompts),
        ("Tasks", TestCategory::Tasks),
    ];

    let mut parts = Vec::new();
    for (name, category) in &domains {
        let domain_tests: Vec<_> = report
            .tests
            .iter()
            .filter(|t| t.category == *category)
            .collect();

        let status = if domain_tests.is_empty() {
            "N/A"
        } else if domain_tests.iter().any(|t| t.status == TestStatus::Failed) {
            "FAIL"
        } else if domain_tests.iter().all(|t| t.status == TestStatus::Skipped) {
            "SKIP"
        } else if domain_tests.iter().any(|t| t.status == TestStatus::Warning) {
            "WARN"
        } else {
            "PASS"
        };

        parts.push(format!("{}={}", name, status));
    }

    println!();
    println!("Conformance: {}", parts.join(" "));
}

/// JSON execution path. Runs the same suite as the pretty path, then wraps the
/// deciding report in a [`PostDeployReport`] on stdout.
///
/// Under `--dual-run` the comparison and the single-version note go to STDERR,
/// so stdout stays exactly one JSON document.
async fn execute_json(args: ConformanceArgs, auth_flags: &AuthFlags) -> Result<()> {
    let started = std::time::Instant::now();
    let url = args.url.clone();

    let auth_method = auth_flags.resolve();
    let middleware = match auth::resolve_auth_middleware(&url, &auth_method).await {
        Ok(m) => m,
        Err(e) => {
            emit_infra_error_json(
                PdrCommand::Conformance,
                &url,
                e.to_string(),
                started.elapsed(),
            )?;
            std::process::exit(2);
        },
    };

    let run = match run_suite(&args, middleware).await {
        Ok(run) => run,
        Err(e) => {
            emit_infra_error_json(
                PdrCommand::Conformance,
                &url,
                e.to_string(),
                started.elapsed(),
            )?;
            std::process::exit(2);
        },
    };
    if let Some(note) = run.support.and_then(single_version_note) {
        eprintln!("{note}");
    }
    if let Some(comparison) = &run.comparison {
        let _ = comparison.print_to_writer(&mut std::io::stderr());
    }
    let report = run.report;
    let dur_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    let dual_flags = reproduce_flags(&args);
    let failures: Vec<FailureDetail> = report
        .tests
        .iter()
        .filter(|t| t.status == TestStatus::Failed)
        .map(|t| FailureDetail {
            tool: Some(category_label(&t.category)),
            message: t.error.clone().unwrap_or_else(|| t.name.clone()),
            reproduce: format!(
                "cargo pmcp test conformance {url} --domain {}{dual_flags}",
                category_to_kebab(&t.category)
            ),
        })
        .collect();

    let outcome = if report.has_failures() {
        TestOutcome::TestFailed
    } else {
        TestOutcome::Passed
    };
    let pdr = PostDeployReport {
        command: PdrCommand::Conformance,
        url: url.clone(),
        mode: None,
        outcome,
        summary: Some(report.summary.clone()),
        failures,
        duration_ms: dur_ms,
        schema_version: "1".to_string(),
    };

    println!("{}", serde_json::to_string_pretty(&pdr)?);
    if report.has_failures() {
        std::process::exit(1);
    }
    Ok(())
}

/// The dual-run flags to repeat in a `reproduce` command, with a leading space.
///
/// A failure found only by the 2026-07-28 run does not reproduce without them.
fn reproduce_flags(args: &ConformanceArgs) -> &'static str {
    match (args.dual_run, args.fail_on_era_findings) {
        (true, true) => " --dual-run --fail-on-era-findings",
        (true, false) => " --dual-run",
        (false, _) => "",
    }
}

/// Map a [`TestCategory`] to its display label for the `tool` field of a
/// `FailureDetail` (e.g. `Tools` → `"Tools"`).
fn category_label(category: &TestCategory) -> String {
    format!("{category:?}")
}

/// Map a [`TestCategory`] to its `--domain` flag value (lowercase).
/// `Apps`, `Performance`, and `Compatibility` aren't valid `--domain` values
/// in the existing parser; they fall back to `core` so the reproduce string
/// is still well-formed.
fn category_to_kebab(category: &TestCategory) -> &'static str {
    match category {
        TestCategory::Core => "core",
        TestCategory::Transport => "transport",
        TestCategory::Tools => "tools",
        TestCategory::Resources => "resources",
        TestCategory::Prompts => "prompts",
        TestCategory::Tasks => "tasks",
        // Categories that conformance does not filter on:
        TestCategory::Protocol
        | TestCategory::Performance
        | TestCategory::Compatibility
        | TestCategory::Apps => "core",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(dual_run: bool, transport: Option<&str>) -> ConformanceArgs {
        ConformanceArgs {
            url: "http://127.0.0.1:1/".to_string(),
            strict: false,
            domain: None,
            dual_run,
            fail_on_era_findings: false,
            transport: transport.map(str::to_string),
            timeout: 1,
        }
    }

    #[test]
    fn dual_run_refuses_a_non_http_transport() {
        let err = check_dual_run_transport(&args(true, Some("jsonrpc"))).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("--dual-run"), "{message}");
        assert!(message.contains("--transport jsonrpc"), "{message}");
    }

    #[test]
    fn dual_run_accepts_http_or_no_transport() {
        assert!(check_dual_run_transport(&args(true, Some("http"))).is_ok());
        assert!(check_dual_run_transport(&args(true, None)).is_ok());
    }

    #[test]
    fn a_single_run_keeps_any_transport() {
        assert!(check_dual_run_transport(&args(false, Some("jsonrpc"))).is_ok());
        assert!(check_dual_run_transport(&args(false, Some("stdio"))).is_ok());
    }

    #[test]
    fn only_a_v1_only_server_gets_the_opt_in_hint() {
        let v1 = single_version_note(EraSupport::V1Only).expect("a note");
        assert!(v1.contains("MCP 2025-11-25 only"), "{v1}");
        assert!(v1.contains("with_supported_protocol_versions"), "{v1}");

        let v2 = single_version_note(EraSupport::V2Only).expect("a note");
        assert!(v2.contains("MCP 2026-07-28 only"), "{v2}");
        assert!(!v2.contains("with_supported_protocol_versions"), "{v2}");

        for support in [
            EraSupport::Dual,
            EraSupport::NoEraSpoken,
            EraSupport::Unreachable,
        ] {
            assert!(single_version_note(support).is_none(), "{support:?}");
        }
    }

    #[test]
    fn reproduce_commands_repeat_the_dual_run_flags() {
        let mut a = args(false, None);
        assert_eq!(reproduce_flags(&a), "");
        a.dual_run = true;
        assert_eq!(reproduce_flags(&a), " --dual-run");
        a.fail_on_era_findings = true;
        assert_eq!(reproduce_flags(&a), " --dual-run --fail-on-era-findings");
    }
}
