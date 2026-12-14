//! The visual scenario runner behind `cargo pmcp test run` (Phase 130, D-07, D-08).
//!
//! The runner owns two things only: an in-process mcp-preview host, bound
//! quietly on `127.0.0.1:0`, and one Chrome for the whole run. It never
//! starts, restarts or stops the MCP server under test (D-08): the agent
//! starts its server, then points the runner at the URL.
//!
//! The run goes through one discovery-and-parse pass ([`discover_scenarios`]).
//! `--scenarios` names a file or a directory: a directory's `.yaml` and `.yml`
//! files; a file named explicitly is run whatever its extension. Both routes
//! of `test run` read exactly these files. Each scenario gets its own
//! initialized [`ServerTester`], a fresh host page when it has UI steps, and
//! the reported executor. The result is one
//! [`ScenarioRunReport`] (D-14), whose `exit_code` is the D-16 code.
//!
//! This file is a LEAF module: it reaches only std, `anyhow`, `serde_json`,
//! `chrono`, `cargo_metadata`, `tokio`, `mcp_tester` and `mcp_preview`, never the
//! binary's own `commands` or `utils` modules, so that cargo-pmcp's library
//! can mount it with `#[path]` for the `visual_shortlist` example.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use mcp_preview::{PreviewConfig, PreviewServer};
use mcp_tester::report::TestStatus;
use mcp_tester::scenario::{ScenarioResult, StepResult};
use mcp_tester::visual::{ChromeOptions, ChromeUiDriver};
use mcp_tester::visual_core::{
    non_testid_selectors, status_of, ArtifactPolicy, RunTotals, ScenarioRunReport, StepStatus,
};
use mcp_tester::{ScenarioExecutor, ServerTester, TestScenario};
use tokio::task::JoinHandle;

/// How long the tester waits on the MCP server for one request.
const SERVER_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything one visual run needs.
#[derive(Debug, Clone)]
pub struct VisualRunOptions {
    /// URL of the MCP server under test (already running, D-08). `None`
    /// means a server-less run (G-130-R3-03): only scenarios that need no
    /// server are admitted, and no MCP client is ever initialized.
    pub url: Option<String>,
    /// Scenario files or directories, in run order
    pub scenarios: Vec<PathBuf>,
    /// Transport override for the tester (`http`, `jsonrpc`, `stdio`)
    pub transport: Option<String>,
    /// `--format json`: stdout carries only the report
    pub json: bool,
    /// Show the browser window
    pub headed: bool,
    /// When evidence is written (D-15)
    pub artifacts: ArtifactPolicy,
    /// Load widgets in a sandboxed iframe (the default)
    pub widget_sandbox: bool,
    /// Launch Chrome with `--no-sandbox` (the CI escape hatch)
    pub chrome_no_sandbox: bool,
    /// The cargo target directory; evidence goes under `{target_dir}/pmcp-visual/{run_id}`
    pub target_dir: PathBuf,
    /// Per-step progress
    pub verbose: bool,
    /// Serve `ui://app/{name}` widgets from `{dir}/{name}.html`, as
    /// `cargo pmcp preview --widgets-dir` does; with no `url` this is
    /// the only source of `ui://` widgets
    pub widgets_dir: Option<PathBuf>,
    /// `--strict` (G-130-R3-04): a `ui_layout` step with findings fails, the
    /// steps after it are blocked and the run exits 1. Off, each finding is
    /// a run warning. Steps of any other type are unaffected.
    pub strict: bool,
}

/// One scenario file, parsed once.
#[derive(Debug)]
pub struct DiscoveredScenario {
    /// The file
    pub path: PathBuf,
    /// The parsed and validated scenario, or the reason it is unusable
    pub parsed: Result<TestScenario, String>,
    /// True when the scenario has a UI step, or its name ends in
    /// `.visual.yaml` / `.visual.yml` (even when it does not parse)
    pub visual: bool,
    /// True when the scenario parsed, validated, has a UI step
    /// ([`TestScenario::requires_ui`]) and needs no MCP server (no
    /// [`TestScenario::server_step`]), even when a widget file it names is
    /// missing: what lets `test run` without a URL take the server-less
    /// route (G-130-R3-03). A scenario with neither a UI step nor a server
    /// step (only `wait` / `set_variable`) is not server-less (G-130-R5-05)
    pub serverless: bool,
}

/// The scenario files under `path`, the ONE file filter both `test run`
/// routes share (WR-03): a directory's `.yaml` and `.yml` files, sorted by
/// name (a stray `package.json` or saved report is ignored); a file named
/// explicitly is run whatever its extension.
pub fn collect_scenario_files(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.is_dir() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(path)
        .with_context(|| format!("cannot read scenario directory {}", path.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && has_yaml_extension(p))
        .collect();
    files.sort();
    Ok(files)
}

/// True for a `.yaml` or `.yml` file: what a directory contributes.
fn has_yaml_extension(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("yaml" | "yml")
    )
}

/// True when the file name follows the visual naming convention.
pub fn has_visual_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".visual.yaml") || n.ends_with(".visual.yml"))
}

/// Collect the files under `path` and parse each one once, keeping the
/// errors. Nothing is printed.
pub fn discover_scenarios(path: &Path) -> Result<Vec<DiscoveredScenario>> {
    Ok(collect_scenario_files(path)?
        .into_iter()
        .map(discover_file)
        .collect())
}

/// Why a parsed scenario file cannot be used ([`prepare_scenario`]).
#[derive(Debug)]
pub enum Unusable {
    /// It does not validate
    Invalid(anyhow::Error),
    /// A path-form widget it names is missing: the resolver's message
    Widget(String),
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(e) => write!(f, "{e:#}"),
            Self::Widget(e) => f.write_str(e),
        }
    }
}

/// Validate `scenario`, parsed from `path` ([`TestScenario::from_file`]),
/// then resolve its path-form widgets against the file's directory
/// (G-130-R3-03). The one preparation `test run` and `cargo pmcp preview
/// --scenarios` share, so both load a file identically; each words the
/// failure its own way.
pub fn prepare_scenario(scenario: TestScenario, path: &Path) -> Result<TestScenario, Unusable> {
    scenario.validate().map_err(Unusable::Invalid)?;
    let mut scenario = scenario;
    let base_dir = path.parent().unwrap_or_else(|| Path::new(""));
    scenario
        .resolve_widget_paths(base_dir)
        .map_err(Unusable::Widget)?;
    Ok(scenario)
}

/// Parse, validate and prepare one file ([`prepare_scenario`]): a missing
/// widget file makes the scenario unusable, like a parse error.
fn discover_file(path: PathBuf) -> DiscoveredScenario {
    let by_name = has_visual_name(&path);
    match TestScenario::from_file(&path) {
        Ok(scenario) => {
            let requires_ui = scenario.requires_ui();
            let visual = by_name || requires_ui;
            let needs_server = scenario.server_step().is_some();
            let parsed = prepare_scenario(scenario, &path);
            // A server-less run needs a UI step, not just no server step: a
            // legacy wait/set_variable-only scenario tests nothing without a
            // server (G-130-R5-05).
            let serverless =
                requires_ui && !needs_server && !matches!(parsed, Err(Unusable::Invalid(_)));
            DiscoveredScenario {
                path,
                parsed: parsed.map_err(|e| e.to_string()),
                visual,
                serverless,
            }
        },
        Err(e) => DiscoveredScenario {
            path,
            parsed: Err(format!("{e:#}")),
            visual: by_name,
            serverless: false,
        },
    }
}

/// The error `test run` returns when a visual run's exit code is not 0.
///
/// `main` downcasts it and exits with `code` unchanged (D-16): 1 means fix the
/// app (a fail or a blocked step), 2 means fix the test or its setup (a
/// selector error, a scenario parse error, a runner setup failure, or a run
/// in which no step executed).
#[derive(Debug)]
pub struct VisualExit {
    /// The process exit code (1 or 2)
    pub code: i32,
    /// A one-line reason for stderr
    pub message: String,
}

impl std::fmt::Display for VisualExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for VisualExit {}

impl VisualExit {
    /// `Ok` for exit code 0, else a [`VisualExit`] carrying the report's code.
    pub fn check(report: &ScenarioRunReport) -> Result<()> {
        if report.exit_code == 0 {
            return Ok(());
        }
        let hint = if report.exit_code == 2 {
            "fix the test or its setup"
        } else {
            "fix the app"
        };
        Err(VisualExit {
            code: report.exit_code,
            message: format!(
                "visual run exit code {} ({hint}): {}",
                report.exit_code,
                counts(&report.totals)
            ),
        }
        .into())
    }
}

/// The cargo target directory, always absolute ([`absolute_target_dir`]):
/// `CARGO_TARGET_DIR` (a relative value is taken against the current
/// directory, as cargo does), else the target directory of the cargo project
/// around the current directory, else `./target`. An absolute run directory
/// keeps every artifact path in the JSON report resolvable from anywhere
/// (G-130-R5-03).
pub fn resolve_target_dir() -> PathBuf {
    let dir = match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => cargo_metadata::MetadataCommand::new()
            .no_deps()
            .exec()
            .map_or_else(
                |_| PathBuf::from("target"),
                |meta| meta.target_directory.into_std_path_buf(),
            ),
    };
    absolute_target_dir(dir)
}

/// `dir` made absolute by joining it onto the current directory
/// ([`std::path::absolute`]): no filesystem access and no symlink
/// resolution, so the printed path stays the user's. An absolute `dir` is
/// returned unchanged; if the current directory cannot be read, `dir` is
/// returned as given (G-130-R5-03).
pub fn absolute_target_dir(dir: PathBuf) -> PathBuf {
    std::path::absolute(&dir).unwrap_or(dir)
}

/// One progress line per step of a scenario: scenario, step, status and
/// duration. `--verbose --format json` writes these to stderr.
pub fn step_progress(scenario: &ScenarioResult) -> Vec<String> {
    scenario
        .step_results
        .iter()
        .map(|step| {
            format!(
                "[{}] {}: {} ({} ms)",
                scenario.scenario_name,
                step.step_name,
                status_word(status_of(step)),
                step.duration.as_millis()
            )
        })
        .collect()
}

/// The run id: a UTC timestamp plus the process id.
fn new_run_id() -> String {
    format!(
        "{}-{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        std::process::id()
    )
}

/// Discover every path in `opts.scenarios`, then run them ([`run_discovered`]).
// Why: the library seam (the `visual_shortlist` example) calls this; the
// binary calls `run_discovered` directly, because `test run` has already
// discovered the files to choose its route and must not parse them twice.
#[allow(dead_code)]
pub async fn run_visual(opts: VisualRunOptions) -> Result<ScenarioRunReport> {
    let mut discovered = Vec::new();
    for path in &opts.scenarios {
        discovered.extend(discover_scenarios(path)?);
    }
    run_discovered(&opts, discovered).await
}

/// Run already-discovered scenarios and report them in one D-14 report.
///
/// Setup order: parse; build and initialize the first scenario's tester;
/// bind preview and launch Chrome, only when some scenario has UI steps. A
/// failure at any setup step stops the run with the warning
/// `runner setup failed: {component}: {error}` and exit code 2; scenarios
/// already completed stay in the report.
pub async fn run_discovered(
    opts: &VisualRunOptions,
    discovered: Vec<DiscoveredScenario>,
) -> Result<ScenarioRunReport> {
    let run_id = new_run_id();
    // Absolute for any caller-built options too, so the executor can strip
    // it from an absolute evidence path (G-130-R5-03).
    let run_dir = absolute_target_dir(opts.target_dir.join("pmcp-visual").join(&run_id));
    let mut run = Run::new(opts, run_dir.clone());
    if discovered.is_empty() {
        let paths: Vec<String> = opts
            .scenarios
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        run.warnings
            .push(format!("no scenario files found at {}", paths.join(", ")));
    }
    let runnable = run.admit(discovered);
    let needs_ui = runnable.iter().any(|(_, s)| s.requires_ui());
    for (ordinal, scenario) in runnable {
        if run.scenario(ordinal, scenario, needs_ui).await.is_err() {
            break;
        }
    }
    run.shutdown().await;
    let mut report = ScenarioRunReport::from_results(
        run_id,
        Some(run_dir.display().to_string()),
        run.results,
        run.warnings,
        run.error,
    );
    if report.totals.executed == 0 {
        // A run that tests nothing never passes (D-10): `exit_code` is already
        // 2 when executed is 0; this warning names why.
        report.warnings.push(
            "no step ran on preview (0 executed), so the run exits 2; check the scenario \
             path, each step's hosts, and that the scenario has UI or tool steps"
                .to_string(),
        );
    }
    Ok(report)
}

/// One warning per selector that does not use `data-testid` (D-19).
fn selector_warnings(scenario: &TestScenario) -> Vec<String> {
    non_testid_selectors(&scenario.selectors)
        .into_iter()
        .map(|(name, css)| {
            format!(
                "selector `{name}` = {css} does not use data-testid; prefer data-testid hooks \
                 (see GUIDE.md, Visual testing)"
            )
        })
        .collect()
}

/// A setup step failed; the run stops (the warning is already recorded).
struct SetupFailed;

/// The state of one run.
struct Run<'o> {
    opts: &'o VisualRunOptions,
    /// `{target_dir}/pmcp-visual/{run_id}`
    evidence_root: PathBuf,
    results: Vec<ScenarioResult>,
    warnings: Vec<String>,
    /// Sets exit code 2: a parse error or a runner setup failure
    error: bool,
    preview: Option<(SocketAddr, JoinHandle<()>)>,
    driver: Option<ChromeUiDriver>,
}

impl<'o> Run<'o> {
    fn new(opts: &'o VisualRunOptions, evidence_root: PathBuf) -> Self {
        Self {
            opts,
            evidence_root,
            results: Vec::new(),
            warnings: Vec::new(),
            error: false,
            preview: None,
            driver: None,
        }
    }

    /// Keep the scenarios that parsed, with their 1-based ordinal in the
    /// discovered list; every other file becomes a warning naming it.
    fn admit(&mut self, discovered: Vec<DiscoveredScenario>) -> Vec<(usize, TestScenario)> {
        let mut runnable = Vec::new();
        for (index, found) in discovered.into_iter().enumerate() {
            match found.parsed {
                Ok(scenario) => {
                    if let Some(refusal) = self.serverless_refusal(&scenario, &found.path) {
                        self.error = true;
                        self.warnings.push(refusal);
                        continue;
                    }
                    self.warnings.extend(selector_warnings(&scenario));
                    runnable.push((index + 1, scenario));
                },
                Err(e) => {
                    self.error = true;
                    self.warnings.push(format!(
                        "scenario file {} could not be used: {e}",
                        found.path.display()
                    ));
                },
            }
        }
        runnable
    }

    /// Why a server-less run (no `url`) cannot run `scenario`, or `None`
    /// when it can or the run has a server (G-130-R3-03, T-130-101): a step
    /// that runs on preview needs an MCP server, or a URI widget has neither
    /// `--widgets-dir` nor a server to come from.
    fn serverless_refusal(&self, scenario: &TestScenario, file: &Path) -> Option<String> {
        if self.opts.url.is_some() {
            return None;
        }
        let name = &scenario.name;
        if let Some((step, op)) = scenario.server_step() {
            return Some(format!(
                "scenario `{name}` ({}) needs an MCP server: step `{step}` is a `{op}`; \
                 pass the server URL",
                file.display()
            ));
        }
        if self.opts.widgets_dir.is_some() {
            return None;
        }
        // A URI widget still holding a `${var}` is not refused: its value
        // is known only at run time.
        scenario
            .uri_widgets()
            .find(|uri| !uri.contains("${"))
            .map(|uri| scenario.uri_widget_refusal(file, uri))
    }

    fn setup_failed(&mut self, component: &str, error: &anyhow::Error) -> SetupFailed {
        self.error = true;
        self.warnings
            .push(format!("runner setup failed: {component}: {error:#}"));
        SetupFailed
    }

    /// Run one scenario on a fresh, initialized tester.
    async fn scenario(
        &mut self,
        ordinal: usize,
        scenario: TestScenario,
        needs_ui: bool,
    ) -> Result<(), SetupFailed> {
        let connected = match self.opts.url.as_deref() {
            Some(url) => connect(url, self.opts.transport.as_deref()).await,
            // Never contacted (G-130-R3-03, T-130-103): admission
            // (`Run::serverless_refusal`) refuses every scenario with a step
            // that would reach it.
            None => ServerTester::offline(),
        };
        let mut tester = match connected {
            Ok(tester) => tester,
            Err(e) => return Err(self.setup_failed("server initialize", &e)),
        };
        if needs_ui {
            self.ensure_browser().await?;
        }
        let uses_ui = scenario.requires_ui();
        if uses_ui {
            self.open_host().await?;
        }
        let name = scenario.name.clone();
        // json mode keeps the executor quiet: its progress goes to stdout.
        let verbose = self.opts.verbose && !self.opts.json;
        let opts = &self.opts;
        let mut executor = ScenarioExecutor::new(&mut tester, verbose).with_strict(opts.strict);
        if let (true, Some(driver)) = (uses_ui, self.driver.as_mut()) {
            executor = executor.with_ui_driver(driver).with_artifacts(
                self.opts.artifacts,
                self.evidence_root.clone(),
                ordinal,
            );
        }
        let outcome = executor.execute_reported(scenario).await;
        self.warnings.extend(executor.take_warnings());
        match outcome {
            Ok(result) => {
                if self.opts.json && self.opts.verbose {
                    for line in step_progress(&result) {
                        eprintln!("{line}");
                    }
                }
                self.results.push(result);
            },
            Err(e) => {
                self.error = true;
                self.warnings
                    .push(format!("scenario `{name}` was refused: {e:#}"));
            },
        }
        Ok(())
    }

    /// Bind preview and launch Chrome once, on first need.
    async fn ensure_browser(&mut self) -> Result<(), SetupFailed> {
        if self.preview.is_none() {
            match bind_preview(self.opts).await {
                Ok(preview) => self.preview = Some(preview),
                Err(e) => return Err(self.setup_failed("preview", &e)),
            }
        }
        if self.driver.is_none() {
            match ChromeUiDriver::launch(chrome_options(self.opts)).await {
                Ok(driver) => self.driver = Some(driver),
                Err(e) => return Err(self.setup_failed("chrome", &e)),
            }
        }
        Ok(())
    }

    /// A fresh host page for a scenario with UI steps.
    async fn open_host(&mut self) -> Result<(), SetupFailed> {
        let Some((addr, _)) = &self.preview else {
            return Ok(());
        };
        let url = format!("http://{addr}/");
        let Some(driver) = self.driver.as_mut() else {
            return Ok(());
        };
        match driver.open_host(&url).await {
            Ok(()) => Ok(()),
            Err(e) => Err(self.setup_failed("chrome", &e)),
        }
    }

    /// Close Chrome and stop preview.
    async fn shutdown(&mut self) {
        if let Some(driver) = self.driver.take() {
            if let Err(e) = driver.close().await {
                self.warnings.push(format!("closing Chrome: {e:#}"));
            }
        }
        if let Some((_, task)) = self.preview.take() {
            task.abort();
        }
    }
}

/// Build a tester for `url` and initialize it; a failed initialize is an error.
async fn connect(url: &str, transport: Option<&str>) -> Result<ServerTester> {
    let mut tester = ServerTester::new(url, SERVER_TIMEOUT, false, None, transport, None)?;
    let init = tester.test_initialize().await;
    if matches!(init.status, TestStatus::Passed) {
        return Ok(tester);
    }
    let reason = init
        .error
        .or(init.details)
        .unwrap_or_else(|| format!("{:?}", init.status));
    anyhow::bail!("initialize against {url} did not pass: {reason}")
}

/// Bind the preview host quietly on `127.0.0.1:0` and serve it on a task.
async fn bind_preview(opts: &VisualRunOptions) -> Result<(SocketAddr, JoinHandle<()>)> {
    let config = PreviewConfig {
        // `PreviewConfig::mcp_url` is empty for no server.
        mcp_url: opts.url.clone().unwrap_or_default(),
        port: 0,
        widget_sandbox: opts.widget_sandbox,
        widgets_dir: opts.widgets_dir.clone(),
        ..PreviewConfig::default()
    };
    let (addr, serve) = PreviewServer::bind(config).await?;
    let task = tokio::spawn(async move {
        // The serve future ends only on a listener error; the run notices
        // that through a failing step, so the result is not needed here.
        let _ = serve.await;
    });
    Ok((addr, task))
}

fn chrome_options(opts: &VisualRunOptions) -> ChromeOptions {
    ChromeOptions {
        headed: opts.headed,
        chrome_no_sandbox: opts.chrome_no_sandbox,
        ..ChromeOptions::from_env()
    }
}

fn status_word(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Pass => "pass",
        StepStatus::Fail => "fail",
        StepStatus::SelectorError => "selector_error",
        StepStatus::RealHostOnly => "real_host_only",
        StepStatus::Blocked => "blocked",
    }
}

fn counts(totals: &RunTotals) -> String {
    format!(
        "{} passed, {} failed, {} selector errors, {} blocked, {} real-host-only",
        totals.pass, totals.fail, totals.selector_error, totals.blocked, totals.real_host_only
    )
}

/// The human summary of a report: one line per scenario with its counts and
/// each step that did not pass, then the totals line.
pub fn render_summary(report: &ScenarioRunReport) -> String {
    let mut out = String::new();
    for scenario in &report.scenarios {
        render_scenario(&mut out, scenario);
    }
    let t = &report.totals;
    // Writing to a String cannot fail.
    let _ = writeln!(out, "totals: {}, {} executed", counts(t), t.executed);
    if t.tolerated > 0 {
        let _ = writeln!(
            out,
            "{} failing steps tolerated (continue_on_failure)",
            t.tolerated
        );
    }
    if t.real_host_only > 0 {
        let _ = writeln!(out, "{} steps need a real host", t.real_host_only);
    }
    let wrote_evidence = report
        .scenarios
        .iter()
        .flat_map(|s| s.step_results.iter())
        .any(|step| !step.artifacts.is_empty());
    if let (true, Some(dir)) = (wrote_evidence, report.run_dir.as_deref()) {
        let _ = writeln!(out, "evidence: {dir}");
    }
    out
}

fn render_scenario(out: &mut String, scenario: &ScenarioResult) {
    let totals = RunTotals::of_scenario(scenario);
    let _ = writeln!(out, "{}: {}", scenario.scenario_name, counts(&totals));
    for step in &scenario.step_results {
        let status = status_of(step);
        if matches!(status, StepStatus::Pass | StepStatus::RealHostOnly) {
            continue;
        }
        // A fail inside a successful scenario was tolerated (of_scenario's rule).
        let word = if status == StepStatus::Fail && scenario.success {
            "tolerated"
        } else {
            status_word(status)
        };
        let _ = writeln!(out, "  {} {}: {}", word, step.step_name, step_detail(step));
    }
}

/// Why a step did not pass: its error, else its first failed assertion.
fn step_detail(step: &StepResult) -> String {
    if let Some(error) = step.error.as_deref().filter(|e| !e.is_empty()) {
        return error.to_string();
    }
    step.assertion_results
        .iter()
        .find(|a| !a.passed)
        .map_or_else(String::new, |a| {
            let actual = a
                .actual_value
                .as_ref()
                .map_or_else(|| "nothing".to_string(), ToString::to_string);
            let why = a.message.as_deref().unwrap_or("did not hold");
            format!("{} {why} (actual: {actual})", a.assertion)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    const LEGACY: &str =
        "name: legacy\nsteps:\n  - name: list\n    operation: { type: list_tools }\n";

    /// A legacy scenario with neither a server step nor a UI step.
    const LEGACY_WAIT: &str = "name: Legacy wait only\nsteps:\n  - name: pause\n    operation: { type: wait, seconds: 0.01 }\n  - name: set x\n    operation: { type: set_variable, name: x, value: 1 }\n";

    /// A server-less UI scenario: a `ui_open` with a synthetic result.
    const SERVERLESS_UI: &str = "name: Cards\nselectors:\n  list: '[data-testid=\"list\"]'\nsetup:\n  - name: open\n    operation:\n      type: ui_open\n      widget: ui://app/cards\n      result:\n        structuredContent:\n          items: [one]\n      ready: list\nsteps:\n  - name: list\n    operation: { type: ui_observe_text, target: list }\n";

    /// G-130-R5-03: a relative target directory becomes absolute and keeps
    /// its components at the end; an absolute one is returned unchanged.
    #[test]
    fn absolute_target_dir_is_absolute() {
        let rel = PathBuf::from("rel-target/pmcp-visual");
        let abs = absolute_target_dir(rel.clone());
        assert!(abs.is_absolute(), "{}", abs.display());
        assert!(abs.ends_with(&rel), "{}", abs.display());
        let already = std::env::temp_dir().join("t");
        assert_eq!(absolute_target_dir(already.clone()), already);
    }

    /// G-130-R5-05: a scenario that needs no server is server-less only when
    /// it has a UI step; a wait/set_variable-only legacy scenario is neither
    /// visual nor server-less, and a server-less `ui_open` scenario still is.
    #[test]
    fn discover_legacy_wait_only_is_not_serverless() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = discover_file(write(dir.path(), "legacy-wait.yaml", LEGACY_WAIT));
        assert!(legacy.parsed.is_ok(), "{:?}", legacy.parsed);
        assert!(!legacy.visual);
        assert!(!legacy.serverless);
        let ui = discover_file(write(dir.path(), "cards.yaml", SERVERLESS_UI));
        assert!(ui.parsed.is_ok(), "{:?}", ui.parsed);
        assert!(ui.visual);
        assert!(ui.serverless);
    }

    #[test]
    fn visual_run_collect_file_and_sorted_dir() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "b.yaml", LEGACY);
        write(dir.path(), "a.yml", LEGACY);
        write(dir.path(), "c.json", "{}");
        write(dir.path(), "notes.txt", "x");
        let files = collect_scenario_files(dir.path()).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(names, ["a.yml", "b.yaml"]);
        let one = dir.path().join("b.yaml");
        assert_eq!(collect_scenario_files(&one).unwrap(), vec![one]);
    }

    #[test]
    fn visual_run_explicit_file_kept_whatever_extension() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["x.json", "x.txt"] {
            let path = write(dir.path(), name, "{}");
            assert_eq!(collect_scenario_files(&path).unwrap(), vec![path]);
        }
    }

    #[test]
    fn visual_run_discovery_marks_visual_by_name_even_unparsed() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "broken.visual.yaml", "name: [unclosed\n");
        write(dir.path(), "plain.yaml", LEGACY);
        let found = discover_scenarios(dir.path()).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found[0].visual && found[0].parsed.is_err());
        assert!(!found[1].visual && found[1].parsed.is_ok());
    }

    #[test]
    fn visual_run_summary_totals_line() {
        let report = ScenarioRunReport::from_results("r", None, vec![], vec![], false);
        let text = render_summary(&report);
        assert!(text.contains(
            "totals: 0 passed, 0 failed, 0 selector errors, 0 blocked, 0 real-host-only, 0 executed"
        ));
        assert!(!text.contains("need a real host"));
        assert!(!text.contains("tolerated"));
    }

    #[test]
    fn visual_run_summary_tolerated_line() {
        let step = |name: &str, status: StepStatus| StepResult {
            step_name: name.to_string(),
            success: status == StepStatus::Pass,
            duration: Duration::ZERO,
            response: None,
            assertion_results: Vec::new(),
            error: None,
            status: Some(status),
            intent: None,
            hosts: Vec::new(),
            artifacts: Vec::new(),
        };
        let scenario = ScenarioResult {
            scenario_name: "legacy".to_string(),
            success: true,
            duration: Duration::ZERO,
            steps_completed: 2,
            steps_total: 2,
            step_results: vec![
                step("ok", StepStatus::Pass),
                step("expect failure", StepStatus::Fail),
            ],
            error: None,
        };
        let report = ScenarioRunReport::from_results("r", None, vec![scenario], vec![], false);
        let text = render_summary(&report);
        assert!(text.contains(
            "totals: 1 passed, 0 failed, 0 selector errors, 0 blocked, 0 real-host-only, 2 executed"
        ));
        assert!(text.contains("1 failing steps tolerated (continue_on_failure)"));
        assert!(text.contains("legacy: 1 passed, 0 failed,"), "{text}");
        assert!(text.contains("  tolerated expect failure:"), "{text}");
    }
}
