//! MCP Server Testing Library
//!
//! This crate provides comprehensive testing capabilities for MCP servers.
//! It can be used as both a standalone CLI tool (`mcp-tester`) and as a library.
//!
//! # Examples
//!
//! ## Generate Test Scenarios
//!
//! ```no_run
//! use mcp_tester::{generate_scenarios, GenerateOptions};
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     let options = GenerateOptions {
//!         all_tools: true,
//!         with_resources: true,
//!         with_prompts: true,
//!     };
//!
//!     generate_scenarios(
//!         "http://localhost:3000",
//!         "test_scenario.yaml",
//!         options
//!     ).await?;
//!
//!     Ok(())
//! }
//! ```
//!
//! ## Run Test Scenarios
//!
//! ```no_run
//! use mcp_tester::run_scenario;
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     run_scenario(
//!         "test_scenario.yaml",
//!         "http://localhost:3000",
//!         false // detailed output
//!     ).await?;
//!
//!     Ok(())
//! }
//! ```

// Re-export key modules
pub mod app_validator;
pub mod assertions;
pub mod conformance;
pub mod diagnostics;
pub mod dual_run;
pub mod era_diff;
pub mod era_observations;
pub mod glance_validator;
pub mod post_deploy_report;
pub mod report;
pub mod scenario;
pub mod scenario_executor;
pub mod scenario_generator;
pub mod tester;
pub mod validators;
#[cfg(feature = "visual")]
pub mod visual;
pub mod visual_core;

// OAuth support -- re-exported from core SDK
pub use app_validator::{AppValidationMode, AppValidator};
pub use conformance::transport::{classify_v2_preflight, V2_REQUEST_HEADERS};
pub use conformance::{ConformanceDomain, ConformanceRunner};
pub use dual_run::{
    era_support_summary, fold_era_findings, run_dual_conformance, single_version_note,
    DualRunOptions, DualRunOutcome, V2_OPT_IN_HINT,
};
pub use era_diff::{
    build_dual_run_report, compare_eras, default_baseline_path, load_baseline,
    load_default_baseline, parse_baseline, ClassifiedDifference, DifferenceClass, DualRunReport,
    EraBaseline, EraDelta,
};
pub use era_observations::{
    observe as observe_era, EraObservations, ObservationId, ObservedValue, PROBE_REGISTRY,
};
pub use glance_validator::GlanceValidator;
pub use pmcp::client::oauth;
pub use pmcp::client::oauth::{OAuthConfig, OAuthHelper};
pub use post_deploy_report::{
    FailureDetail, PostDeployReport, TestCommand as PostDeployTestCommand,
    TestOutcome as PostDeployTestOutcome,
};
pub use report::{
    expand_guide_anchor, OutputFormat, TestCategory, TestReport, TestResult, TestStatus,
    TestSummary,
};
pub use scenario::TestScenario;
pub use scenario_executor::{runs_no_main_step, NothingRan, ScenarioExecutor};
pub use scenario_generator::ScenarioGenerator;
pub use tester::{
    detect_eras, detect_eras_with_auth, no_era_spoken_report, unreachable_report, EraProbeAuth,
    EraSupport, ServerTester,
};

use anyhow::{Context, Result};
use std::time::Duration;

/// Options for generating test scenarios
#[derive(Debug, Clone)]
pub struct GenerateOptions {
    /// Include all discovered tools in scenarios
    pub all_tools: bool,
    /// Include resource testing
    pub with_resources: bool,
    /// Include prompt testing
    pub with_prompts: bool,
}

impl Default for GenerateOptions {
    fn default() -> Self {
        Self {
            all_tools: true,
            with_resources: false,
            with_prompts: false,
        }
    }
}

/// Generate test scenarios from server capabilities
///
/// This function connects to an MCP server, discovers its capabilities,
/// and generates comprehensive test scenarios in YAML format.
///
/// # Arguments
///
/// * `server_url` - URL of the MCP server to test
/// * `output_path` - Path where the generated scenario file will be written
/// * `options` - Configuration for scenario generation
///
/// # Example
///
/// ```no_run
/// use mcp_tester::{generate_scenarios, GenerateOptions};
///
/// # async fn example() -> anyhow::Result<()> {
/// generate_scenarios(
///     "http://localhost:3000",
///     "scenarios/my_server.yaml",
///     GenerateOptions::default()
/// ).await?;
/// # Ok(())
/// # }
/// ```
pub async fn generate_scenarios(
    server_url: &str,
    output_path: &str,
    options: GenerateOptions,
) -> Result<()> {
    generate_scenarios_with_transport(server_url, output_path, options, None).await
}

/// Generate test scenarios with explicit transport type
///
/// # Arguments
///
/// * `server_url` - URL of the MCP server to test
/// * `output_path` - Path where the generated scenario file will be written
/// * `options` - Configuration for scenario generation
/// * `transport` - Transport type: "http" (SSE), "jsonrpc" (POST), "stdio", or None for auto-detect
pub async fn generate_scenarios_with_transport(
    server_url: &str,
    output_path: &str,
    options: GenerateOptions,
    transport: Option<&str>,
) -> Result<()> {
    // Create a server tester
    let mut tester = ServerTester::new(
        server_url,
        Duration::from_secs(30),
        false,     // insecure
        None,      // api_key
        transport, // transport type
        None,      // http_middleware_chain
    )?;

    // Create generator
    let generator = ScenarioGenerator::new(
        server_url.to_string(),
        options.all_tools,
        options.with_resources,
        options.with_prompts,
    );

    // Generate scenarios
    generator.generate(&mut tester, output_path).await
}

/// Run a test scenario from a file
///
/// # Arguments
///
/// * `scenario_path` - Path to the scenario YAML/JSON file
/// * `server_url` - URL of the MCP server to test
/// * `detailed` - Whether to show detailed step-by-step output
///
/// # Errors
///
/// As [`run_scenario_with_transport`]: a failed scenario is an error, and so
/// is one that succeeded while none of its main steps ran on preview, which
/// returns a [`NothingRan`] (recover it with `err.downcast_ref::<NothingRan>()`).
///
/// # Example
///
/// ```no_run
/// use mcp_tester::run_scenario;
///
/// # async fn example() -> anyhow::Result<()> {
/// run_scenario(
///     "scenarios/my_test.yaml",
///     "http://localhost:3000",
///     true // show detailed output
/// ).await?;
/// # Ok(())
/// # }
/// ```
pub async fn run_scenario(scenario_path: &str, server_url: &str, detailed: bool) -> Result<()> {
    run_scenario_with_transport(scenario_path, server_url, detailed, None).await
}

/// Run a test scenario with explicit transport type
///
/// # Arguments
///
/// * `scenario_path` - Path to the scenario YAML/JSON file
/// * `server_url` - URL of the MCP server to test
/// * `detailed` - Whether to show detailed step-by-step output
/// * `transport` - Transport type: "http" (SSE), "jsonrpc" (POST), "stdio", or None for auto-detect
///
/// Every run prints `  N step(s) need a real host and were not run` when the
/// scenario has steps only a real host can run (every `judge`, and any step
/// whose `hosts` excludes `preview`), whether or not `detailed` is set.
///
/// # Errors
///
/// - the file cannot be read or parsed, or the tester cannot be built;
/// - the scenario failed ("Scenario execution failed");
/// - the scenario succeeded but none of its main steps ran on preview
///   (see [`runs_no_main_step`]): it tested nothing, so instead of "Scenario
///   passed!" it returns a [`NothingRan`] naming the scenario and the
///   host-only count (review-2 WR-02, D-10).
pub async fn run_scenario_with_transport(
    scenario_path: &str,
    server_url: &str,
    detailed: bool,
    transport: Option<&str>,
) -> Result<()> {
    use colored::*;

    // Load scenario
    let scenario_content = std::fs::read_to_string(scenario_path)
        .with_context(|| format!("Failed to read scenario file: {}", scenario_path))?;

    let scenario: TestScenario = if scenario_path.ends_with(".json") {
        serde_json::from_str(&scenario_content)?
    } else {
        serde_yaml::from_str(&scenario_content)?
    };

    // Create a server tester
    let mut tester = ServerTester::new(
        server_url,
        Duration::from_secs(30),
        false,     // insecure
        None,      // api_key
        transport, // transport type
        None,      // http_middleware_chain
    )?;

    // Execute scenario
    let mut executor = ScenarioExecutor::new(&mut tester, detailed);

    if detailed {
        println!(
            "\n{}",
            "Running scenario with detailed output..."
                .bright_cyan()
                .bold()
        );
    }

    // Decided before `execute` takes the scenario
    let no_main_step = runs_no_main_step(&scenario);
    let result = executor.execute(scenario).await?;

    let host_only = result
        .step_results
        .iter()
        .filter(|r| scenario_executor::is_real_host_only(r))
        .count();
    if host_only > 0 {
        println!("  {host_only} step(s) need a real host and were not run");
    }

    // Report results
    if !result.success {
        println!("\n{} Scenario failed!", "✗".red().bold());
        anyhow::bail!("Scenario execution failed");
    }
    if no_main_step {
        println!(
            "\n{} Scenario ran nothing: every main step needs a real host",
            "⚠".yellow().bold()
        );
        return Err(NothingRan {
            scenario: result.scenario_name,
            host_only,
        }
        .into());
    }
    println!("\n{} Scenario passed!", "✓".green().bold());
    Ok(())
}

/// Create a server tester instance
///
/// This is useful for more advanced testing scenarios where you want
/// full control over the testing process.
///
/// # Example
///
/// ```no_run
/// use mcp_tester::create_tester;
///
/// # fn example() -> anyhow::Result<()> {
/// let tester = create_tester(
///     "http://localhost:3000",
///     30, // timeout in seconds
///     false, // don't skip TLS verification
///     None, // no API key
/// )?;
///
/// // Use tester for custom testing
/// # Ok(())
/// # }
/// ```
pub fn create_tester(
    url: &str,
    timeout_secs: u64,
    insecure: bool,
    api_key: Option<String>,
) -> Result<ServerTester> {
    ServerTester::new(
        url,
        Duration::from_secs(timeout_secs),
        insecure,
        api_key.as_deref(),
        None, // transport
        None, // http_middleware_chain
    )
}
