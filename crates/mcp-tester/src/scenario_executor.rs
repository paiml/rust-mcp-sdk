use anyhow::Result;
use colored::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use tokio::time::sleep;

use crate::assertions::{self, SubstitutionMode};
use crate::scenario::{
    no_browser_driver_refusal, synthetic_open, Assertion, AssertionResult, LayoutCheck, Operation,
    PreviewCall, ScenarioResult, StepResult, SyntheticResult, TestScenario, TestStep, Viewport,
};
use crate::tester::ServerTester;
use crate::visual_core::{
    bridge_observation, classify_match_count, disposition, evidence_dir, halts_after,
    resolve_selector, should_capture, step_runs_on_preview, ArtifactPolicy, Disposition,
    HostEnvironment, LayoutSpec, SelectorError, SelectorErrorKind, StepStatus, SyntheticOpen,
    UiDriver,
};
use std::path::{Path, PathBuf};

/// Where and when evidence is written (D-15)
#[derive(Debug, Clone)]
struct ArtifactConfig {
    policy: ArtifactPolicy,
    run_dir: PathBuf,
    /// 1-based ordinal of this scenario within the run
    scenario_ordinal: usize,
}

/// What one operation produced: an observation that assertions run against,
/// or a selector problem (status `selector_error`, D-03)
#[derive(Debug)]
pub enum UiOutcome {
    /// The JSON the step's assertions run against
    Observed(Value),
    /// A selector did not resolve to exactly one element
    Selector(SelectorError),
}

/// Executes test scenarios against an MCP server
pub struct ScenarioExecutor<'a> {
    tester: &'a mut ServerTester,
    variables: HashMap<String, Value>,
    verbose: bool,
    /// Chosen once per scenario from `requires_ui()` (Execution rule E3)
    mode: SubstitutionMode,
    /// The scenario's named selectors, loaded by `prepare`
    selectors: BTreeMap<String, String>,
    /// The browser driver, borrowed so one driver can serve many scenarios
    ui: Option<&'a mut dyn UiDriver>,
    /// Evidence capture, when configured
    artifacts: Option<ArtifactConfig>,
    /// Run-level warnings collected by `execute_reported`
    warnings: Vec<String>,
    /// Layout findings fail their step (`with_strict`)
    strict: bool,
    /// The scenario's own frame size, restored after a `ui_layout` step
    /// that sets its own `viewport` (loaded by `prepare`)
    frame: Option<Viewport>,
    /// A step viewport is applied and the scenario's frame is still to be
    /// restored: set by `ui_layout`, cleared by `restore_step_frame` after
    /// the step's evidence (G-130-R4-02)
    restore_frame: bool,
}

impl<'a> ScenarioExecutor<'a> {
    pub fn new(tester: &'a mut ServerTester, verbose: bool) -> Self {
        Self {
            tester,
            variables: HashMap::new(),
            verbose,
            mode: SubstitutionMode::Legacy,
            selectors: BTreeMap::new(),
            ui: None,
            artifacts: None,
            warnings: Vec::new(),
            strict: false,
            frame: None,
            restore_frame: false,
        }
    }

    /// Strict mode (G-130-R3-04): a `ui_layout` step with findings fails,
    /// with one failing assertion `layout findings (--strict)`, so the D-13
    /// cascade blocks the steps after it. Without it, findings are reported
    /// in the step's observation and as run warnings, and never fail the
    /// step. Strict mode promotes layout findings only; nothing else changes.
    pub fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    /// Run UI operations through `driver`. Without one, a scenario with any UI
    /// step is refused before step 1 (D-05).
    pub fn with_ui_driver(mut self, driver: &'a mut dyn UiDriver) -> Self {
        self.ui = Some(driver);
        self
    }

    /// Write evidence under `run_dir` per `policy` (D-15). `scenario_ordinal`
    /// is the 1-based position of the scenario within the run; it prefixes
    /// the scenario's evidence directory so that two scenarios whose names
    /// slug alike never share one.
    pub fn with_artifacts(
        mut self,
        policy: ArtifactPolicy,
        run_dir: PathBuf,
        scenario_ordinal: usize,
    ) -> Self {
        self.artifacts = Some(ArtifactConfig {
            policy,
            run_dir,
            scenario_ordinal,
        });
        self
    }

    /// Drain the run-level warnings `execute_reported` collected
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// Load a scenario's variables and pick its substitution mode: a scenario
    /// with no UI step keeps the legacy semantics (Execution rule E3)
    fn prepare(&mut self, scenario: &TestScenario) {
        self.variables = scenario.variables.clone();
        self.selectors = scenario.selectors.clone();
        self.frame = scenario.viewport;
        self.mode = if scenario.requires_ui() {
            SubstitutionMode::Visual
        } else {
            SubstitutionMode::Legacy
        };
    }

    /// Validate, and refuse a visual scenario when no driver is attached (D-05)
    fn admit(&self, scenario: &TestScenario) -> Result<()> {
        scenario.validate()?;
        if self.ui.is_none() {
            if let Some(msg) = scenario.ui_refusal_message() {
                anyhow::bail!(msg);
            }
        }
        Ok(())
    }

    fn print_header(&self, scenario: &TestScenario) {
        if !self.verbose {
            return;
        }
        println!(
            "\n{}",
            format!("Executing scenario: {}", scenario.name)
                .cyan()
                .bold()
        );
        if let Some(desc) = &scenario.description {
            println!("  {}", desc);
        }
        println!();
    }

    /// Execute a test scenario
    ///
    /// Executed steps keep `status: None`, as before statuses existed. A step
    /// that only a real host can run (every `judge`, and any step whose
    /// `hosts` excludes `preview`) is not run: it is recorded `real_host_only`
    /// with no response, never fails or halts the scenario, and is not counted
    /// in `steps_completed` (H6).
    pub async fn execute(&mut self, scenario: TestScenario) -> Result<ScenarioResult> {
        let start = Instant::now();

        // Validate first; without a browser driver a scenario with any UI
        // step is refused before its first setup step runs (D-05)
        self.admit(&scenario)?;
        self.print_header(&scenario);

        // Initialize variables and the substitution mode from the scenario
        self.prepare(&scenario);

        let mut step_results = Vec::new();
        let total_steps = scenario.setup.len() + scenario.steps.len() + scenario.cleanup.len();

        // Execute setup steps
        if self.verbose && !scenario.setup.is_empty() {
            println!("{}", "Setup:".yellow());
        }
        let mut scenario_error = self
            .run_legacy_steps(&scenario, &scenario.setup, &mut step_results)
            .await
            .map(|_| "Setup step failed".to_string());

        // Execute main steps if setup succeeded
        if scenario_error.is_none() {
            if self.verbose && !scenario.steps.is_empty() {
                println!("\n{}", "Test Steps:".green());
            }
            scenario_error = self
                .run_legacy_steps(&scenario, &scenario.steps, &mut step_results)
                .await
                .map(|name| format!("Step '{}' failed", name));
        }

        // Always run cleanup steps
        if self.verbose && !scenario.cleanup.is_empty() {
            println!("\n{}", "Cleanup:".yellow());
        }
        self.run_legacy_cleanup(&scenario.cleanup, &mut step_results)
            .await;
        // A real_host_only step was not run: it is neither completed nor failed
        let steps_completed = step_results
            .iter()
            .filter(|r| !is_real_host_only(r))
            .count();

        let success = scenario_error.is_none()
            && step_results.iter().all(|r| {
                r.success
                    || is_real_host_only(r)
                    || scenario
                        .steps
                        .iter()
                        .any(|step| step.name == r.step_name && step.continue_on_failure)
            });

        let result = ScenarioResult {
            scenario_name: scenario.name,
            success,
            duration: start.elapsed(),
            steps_completed,
            steps_total: total_steps,
            step_results,
            error: scenario_error,
        };

        if self.verbose {
            self.print_summary(&result);
        }

        Ok(result)
    }

    /// Run `steps` in order until one halts the scenario under the shared
    /// [`halts_after`] rule; returns the halting step's name. A step that only
    /// a real host can run is recorded `real_host_only` and never halts (H6).
    async fn run_legacy_steps(
        &mut self,
        scenario: &TestScenario,
        steps: &[TestStep],
        step_results: &mut Vec<StepResult>,
    ) -> Option<String> {
        for step in steps {
            if !runs_here(step) {
                step_results.push(self.not_run(step, StepStatus::RealHostOnly));
                continue;
            }
            let (result, status) = self.execute_legacy_step(step).await;
            step_results.push(result);
            if halts_after(
                self.mode,
                scenario.stop_on_failure,
                step.continue_on_failure,
                status,
            ) {
                return Some(step.name.clone());
            }
        }
        None
    }

    /// Legacy cleanup: every preview-runnable step runs, continuing on
    /// failure; a host-only step is recorded `real_host_only` (H6)
    async fn run_legacy_cleanup(&mut self, steps: &[TestStep], step_results: &mut Vec<StepResult>) {
        for step in steps {
            if !runs_here(step) {
                step_results.push(self.not_run(step, StepStatus::RealHostOnly));
                continue;
            }
            let mut cleanup_step = step.clone();
            cleanup_step.continue_on_failure = true;
            let (result, _) = self.execute_legacy_step(&cleanup_step).await;
            step_results.push(result);
        }
    }

    /// The result of a step that is not run (no response, no substitution),
    /// with its verbose `REAL HOST ONLY` / `BLOCKED` line
    fn not_run(&self, step: &TestStep, status: StepStatus) -> StepResult {
        if self.verbose {
            let label = if status == StepStatus::Blocked {
                "BLOCKED"
            } else {
                "REAL HOST ONLY"
            };
            println!("  {} {}... {}", "→".cyan(), step.name, label.blue());
        }
        unexecuted_step(step, status)
    }

    /// One step for legacy `execute`: the status is returned for the halting
    /// rule and cleared from the result, so the output is exactly what it was
    /// before statuses existed. A selector error is a failed step whose error
    /// is the selector message.
    /// A step viewport is restored right after the step, as this path
    /// captures no evidence.
    async fn execute_legacy_step(&mut self, step: &TestStep) -> (StepResult, StepStatus) {
        let mut result = self.execute_step(step).await;
        self.restore_step_frame().await;
        let status = result.status.take().unwrap_or(StepStatus::Fail);
        (result, status)
    }

    /// Execute a scenario and report every step with a D-03 status (D-14).
    ///
    /// Steps that only a real host can run (every `judge`, and any step whose
    /// `hosts` excludes `preview`) are recorded `real_host_only`. Once a setup
    /// or main step halts the scenario under [`halts_after`] (D-13 for a
    /// visual scenario, the `execute` rule for a legacy one), every later
    /// preview-runnable setup or main step is recorded `blocked`. Steps that
    /// are not run are never substituted. Cleanup always runs.
    ///
    /// With a driver attached, `begin_step` marks every executed step, and
    /// evidence is captured per [`ScenarioExecutor::with_artifacts`] once a
    /// widget frame exists; a failure before then adds a run warning instead.
    pub async fn execute_reported(&mut self, scenario: TestScenario) -> Result<ScenarioResult> {
        let start = Instant::now();
        self.admit(&scenario)?;
        self.print_header(&scenario);
        self.prepare(&scenario);
        self.apply_environment(&scenario).await?;

        let mut run = ReportedRun::default();
        let mut index = 0;
        for (section, steps) in scenario.sections() {
            let cleanup = section == "cleanup";
            for step in steps {
                index += 1;
                let halted = run.halted && !cleanup;
                let result = self.reported_step(&scenario, step, halted, index).await;
                let halts = !cleanup
                    && result.status.is_some_and(|status| {
                        halts_after(
                            self.mode,
                            scenario.stop_on_failure,
                            step.continue_on_failure,
                            status,
                        )
                    });
                run.record(section, step, &result, halts);
                run.results.push(result);
            }
        }
        let result = run.finish(scenario.name.clone(), start.elapsed());
        if self.verbose {
            self.print_summary(&result);
        }
        Ok(result)
    }

    /// Apply the scenario's host environment (`viewport`, `theme`, `dir`;
    /// G-130-R3-01, G-130-R3-02) once, before the first step, and only when
    /// the scenario sets one and a driver is attached. A failure refuses the
    /// scenario: every later result would be measured in the wrong
    /// environment.
    async fn apply_environment(&mut self, scenario: &TestScenario) -> Result<()> {
        let (Some(env), Some(driver)) = (scenario.environment(), self.ui.as_deref_mut()) else {
            return Ok(());
        };
        driver
            .set_environment(&env)
            .await
            .map_err(|e| anyhow::anyhow!("the host environment could not be applied: {e:#}"))
    }

    /// One step of `execute_reported`: an executed step's evidence is
    /// captured first, while a `ui_layout` step's own viewport is still
    /// applied, and only then is the scenario's frame restored
    /// (G-130-R4-02), so the screenshot shows the width the step checked.
    async fn reported_step(
        &mut self,
        scenario: &TestScenario,
        step: &TestStep,
        halted: bool,
        index: usize,
    ) -> StepResult {
        let status = match disposition(halted, runs_here(step)) {
            Disposition::RealHostOnly => StepStatus::RealHostOnly,
            Disposition::Blocked => StepStatus::Blocked,
            Disposition::Run => {
                let mark = self.begin_step().await;
                let mut result = self.execute_step(step).await;
                self.collect_evidence(&scenario.name, step, index, mark, &mut result)
                    .await;
                self.restore_step_frame().await;
                return result;
            },
        };
        self.not_run(step, status)
    }

    /// Restore the scenario's frame size when a `ui_layout` step applied its
    /// own viewport (G-130-R4-02). It runs after the step's evidence, on
    /// every path: a failed capture, a step that errored or timed out after
    /// the viewport was applied, and the legacy path. A failure to restore is
    /// a run warning.
    async fn restore_step_frame(&mut self) {
        if !std::mem::take(&mut self.restore_frame) {
            return;
        }
        let Some(driver) = self.ui.as_deref_mut() else {
            return;
        };
        if let Err(e) = driver
            .set_environment(&HostEnvironment::from(self.frame))
            .await
        {
            self.warnings.push(format!(
                "layout: the scenario's frame size could not be restored after a step viewport: {e:#}"
            ));
        }
    }

    /// Mark the start of an executed step with the driver (the bridge-log
    /// `seq` evidence is sliced from); 0 without a driver
    async fn begin_step(&mut self) -> u64 {
        let Some(driver) = self.ui.as_deref_mut() else {
            return 0;
        };
        match driver.begin_step().await {
            Ok(mark) => mark,
            Err(e) => {
                self.warnings
                    .push(format!("could not mark the start of a step: {e}"));
                0
            },
        }
    }

    /// True when the driver has rendered a widget frame
    async fn frame_exists(&mut self) -> bool {
        match self.ui.as_deref_mut() {
            Some(driver) => driver.has_frame().await.unwrap_or(false),
            None => false,
        }
    }

    /// Capture evidence for an executed step when the policy asks for it
    /// (D-15). An evidence error is appended to the step's error text and
    /// never changes its status.
    async fn collect_evidence(
        &mut self,
        scenario_name: &str,
        step: &TestStep,
        index: usize,
        mark: u64,
        result: &mut StepResult,
    ) {
        let Some(config) = self.artifacts.clone() else {
            return;
        };
        let status = result.status.unwrap_or(StepStatus::Fail);
        if !should_capture(config.policy, status) {
            return;
        }
        if !self.frame_exists().await {
            if should_capture(ArtifactPolicy::OnFailure, status) {
                self.warnings.push(format!(
                    "step '{}' failed before any widget frame existed; evidence is limited to \
                     the report",
                    step.name
                ));
            }
            return;
        }
        let dir = evidence_dir(
            &config.run_dir,
            config.scenario_ordinal,
            scenario_name,
            index,
            &step.name,
        );
        let target = self.evidence_target(&step.operation);
        match self.capture_into(&dir, target.as_deref(), mark).await {
            Ok(paths) => {
                result.artifacts = paths
                    .iter()
                    .map(|p| artifact_path(&config.run_dir, &dir, p))
                    .collect();
            },
            Err(e) => append_error(result, format!("evidence capture failed: {e}")),
        }
    }

    /// Create `dir` and ask the driver to write evidence into it
    async fn capture_into(
        &mut self,
        dir: &Path,
        target_css: Option<&str>,
        mark: u64,
    ) -> Result<Vec<PathBuf>> {
        tokio::fs::create_dir_all(dir).await?;
        let Some(driver) = self.ui.as_deref_mut() else {
            anyhow::bail!("no browser driver is attached");
        };
        driver.capture_evidence(dir, target_css, mark).await
    }

    /// The resolved CSS of a step's `target` (or `ui_open`'s `ready`), when it
    /// resolves
    fn evidence_target(&self, operation: &Operation) -> Option<String> {
        let operation = self.substitute_variables_in_operation(operation).ok()?;
        let (name, with_) = match &operation {
            Operation::UiOpen { ready, .. } => (ready, BTreeMap::new()),
            Operation::UiTap { target, with_ }
            | Operation::UiObserveStates { target, with_, .. }
            | Operation::UiObserveAttr { target, with_, .. }
            | Operation::UiObserveText { target, with_ } => (target, with_.clone()),
            Operation::UiLayout {
                target: Some(target),
                with_,
                ..
            } => (target, with_.clone()),
            _ => return None,
        };
        resolve_selector(&self.selectors, name, &with_).ok()
    }

    /// Execute a single test step
    async fn execute_step(&mut self, step: &TestStep) -> StepResult {
        let start = Instant::now();

        if self.verbose {
            print!("  {} {}... ", "→".cyan(), step.name);
        }

        // Apply timeout if specified
        let timeout = Duration::from_secs(step.timeout.unwrap_or(30));

        // Execute the operation
        let response =
            match tokio::time::timeout(timeout, self.execute_operation(&step.operation)).await {
                Ok(Ok(UiOutcome::Observed(resp))) => resp,
                Ok(Ok(UiOutcome::Selector(e))) => {
                    return self.errored_step(step, start, StepStatus::SelectorError, e.to_string())
                },
                Ok(Err(e)) => {
                    let status = if e.downcast_ref::<SelectorError>().is_some() {
                        StepStatus::SelectorError
                    } else {
                        StepStatus::Fail
                    };
                    return self.errored_step(step, start, status, e.to_string());
                },
                Err(_) => {
                    let error = format!("Timeout after {:?}", timeout);
                    return self.errored_step(step, start, StepStatus::Fail, error);
                },
            };

        self.print_response(&response);

        // Store result if requested
        if let Some(var_name) = &step.store_result {
            self.variables.insert(var_name.clone(), response.clone());
        }

        // Run assertions; a layout step's findings add a strict failure or
        // a run warning (G-130-R3-04)
        let mut assertion_results = self.run_assertions(&step.assertions, &response);
        assertion_results.extend(self.layout_verdict(step, &response));
        let success = assertion_results.iter().all(|a| a.passed);
        self.print_assertion_outcome(success, start, &assertion_results);

        StepResult {
            step_name: step.name.clone(),
            success,
            duration: start.elapsed(),
            response: Some(response),
            assertion_results,
            error: None,
            status: Some(if success {
                StepStatus::Pass
            } else {
                StepStatus::Fail
            }),
            intent: step.intent.clone(),
            hosts: step.hosts.clone(),
            artifacts: Vec::new(),
        }
    }

    /// The verdict on a `ui_layout` step's findings (G-130-R3-04): none for
    /// any other step or a step without findings; in strict mode one failing
    /// `layout findings (--strict)` assertion; otherwise one run warning
    /// naming the step and its first findings.
    fn layout_verdict(&mut self, step: &TestStep, response: &Value) -> Option<AssertionResult> {
        if !matches!(step.operation, Operation::UiLayout { .. }) {
            return None;
        }
        let count = response.get("count").and_then(Value::as_u64).unwrap_or(0);
        if count == 0 {
            return None;
        }
        let summary = layout_summary(response);
        if self.strict {
            return Some(AssertionResult {
                assertion: STRICT_LAYOUT_ASSERTION.to_string(),
                passed: false,
                actual_value: Some(json!(count)),
                expected_value: Some(json!(0)),
                message: Some(format!("{count} layout finding(s): {summary}")),
            });
        }
        self.warnings.push(format!(
            "layout: step '{}': {count} finding(s): {summary}",
            step.name
        ));
        None
    }

    /// The result of a step whose operation did not produce a response
    fn errored_step(
        &self,
        step: &TestStep,
        start: Instant,
        status: StepStatus,
        error: String,
    ) -> StepResult {
        if self.verbose {
            println!("{} ({})", "FAILED".red(), error);
        }
        StepResult {
            step_name: step.name.clone(),
            success: false,
            duration: start.elapsed(),
            response: None,
            assertion_results: vec![],
            error: Some(error),
            status: Some(status),
            intent: step.intent.clone(),
            hosts: step.hosts.clone(),
            artifacts: Vec::new(),
        }
    }

    /// Dump the full response when verbose mode is enabled
    fn print_response(&self, response: &Value) {
        if !self.verbose {
            return;
        }
        println!();
        println!("      {} Response:", "↳".cyan());
        // Pretty-print JSON with indentation for readability
        if let Ok(formatted) = serde_json::to_string_pretty(response) {
            for line in formatted.lines() {
                println!("        {}", line.dimmed());
            }
        }
    }

    fn print_assertion_outcome(
        &self,
        success: bool,
        start: Instant,
        assertion_results: &[AssertionResult],
    ) {
        if !self.verbose {
            return;
        }
        if success {
            println!(
                "{} ({:.2}s)",
                "PASSED".green(),
                start.elapsed().as_secs_f64()
            );
            return;
        }
        println!("{} ({:.2}s)", "FAILED".red(), start.elapsed().as_secs_f64());
        for assertion in assertion_results.iter().filter(|a| !a.passed) {
            print_failed_assertion(assertion);
        }
    }

    /// Execute an operation and return what it produced
    async fn execute_operation(&mut self, operation: &Operation) -> Result<UiOutcome> {
        // Substitute variables in the operation
        let operation = self.substitute_variables_in_operation(operation)?;

        match operation {
            // Every UI operation goes through the browser driver seam
            ui if ui.is_ui() => self.run_ui_operation(&ui).await,
            json_op => self
                .execute_json_operation(json_op)
                .await
                .map(UiOutcome::Observed),
        }
    }

    /// Execute one UI operation through the attached driver.
    ///
    /// Without a driver this is the D-05 refusal. A driver error that carries
    /// a [`SelectorError`] becomes [`UiOutcome::Selector`]; any other driver
    /// error is returned as is (status `fail`). A `ui_layout` step's own
    /// viewport is restored before this returns.
    pub async fn execute_ui_operation(&mut self, op: &Operation) -> Result<UiOutcome> {
        let outcome = self.run_ui_operation(op).await;
        self.restore_step_frame().await;
        outcome
    }

    /// Dispatch one UI operation to the attached driver. A `ui_layout` step's
    /// own viewport stays applied (`restore_frame`) until the caller has
    /// captured the step's evidence and calls `restore_step_frame`.
    async fn run_ui_operation(&mut self, op: &Operation) -> Result<UiOutcome> {
        let selectors = &self.selectors;
        let Some(driver) = self.ui.as_deref_mut() else {
            anyhow::bail!(no_browser_driver_refusal(op.type_name(), None))
        };
        match op {
            Operation::UiOpen { .. } => ui_open_any(driver, selectors, op).await,
            Operation::UiTap { target, with_ } => ui_tap(driver, selectors, target, with_).await,
            Operation::UiObserveStates {
                target,
                with_,
                attr,
            } => ui_observe_states(driver, selectors, target, with_, attr).await,
            Operation::UiObserveAttr {
                target,
                with_,
                attr,
            } => ui_observe_attr(driver, selectors, target, with_, attr).await,
            Operation::UiObserveText { target, with_ } => {
                ui_observe_text(driver, selectors, target, with_).await
            },
            Operation::UiObserveBridge { method } => ui_observe_bridge(driver, method).await,
            Operation::UiLayout {
                target,
                with_,
                checks,
                viewport,
            } => {
                let step = LayoutStep {
                    target: target.as_deref(),
                    with_,
                    checks,
                    viewport: *viewport,
                };
                ui_layout(driver, selectors, &step, &mut self.restore_frame).await
            },
            Operation::ModelTurn {
                say,
                preview_script,
            } => model_turn(driver, say, preview_script).await,
            other => anyhow::bail!(
                "`{}` never runs on preview; it is reported real_host_only",
                other.type_name()
            ),
        }
    }

    /// Execute a JSON-RPC (non-UI) operation and return the response
    async fn execute_json_operation(&mut self, operation: Operation) -> Result<Value> {
        match operation {
            Operation::ToolCall { tool, arguments } => self.tool_call(&tool, arguments).await,

            Operation::ListTools => match self.tester.list_tools().await {
                Ok(tools) => Ok(json!({
                    "success": true,
                    "tools": tools.tools,
                    "error": null
                })),
                Err(e) => Ok(json!({
                    "success": false,
                    "tools": [],
                    "error": e.to_string()
                })),
            },

            Operation::ListResources => match self.tester.list_resources().await {
                Ok(resources) => Ok(json!({
                    "success": true,
                    "resources": resources.resources,
                    "error": null
                })),
                Err(e) => Ok(json!({
                    "success": false,
                    "resources": [],
                    "error": e.to_string()
                })),
            },

            Operation::ReadResource { uri } => match self.tester.read_resource(&uri).await {
                Ok(result) => Ok(json!({
                    "success": true,
                    "contents": result.contents,
                    "error": null
                })),
                Err(e) => Ok(json!({
                    "success": false,
                    "contents": [],
                    "error": e.to_string()
                })),
            },

            Operation::ListPrompts => match self.tester.list_prompts().await {
                Ok(prompts) => Ok(json!({
                    "success": true,
                    "prompts": prompts.prompts,
                    "error": null
                })),
                Err(e) => Ok(json!({
                    "success": false,
                    "prompts": [],
                    "error": e.to_string()
                })),
            },

            Operation::GetPrompt { name, arguments } => {
                match self.tester.get_prompt(&name, arguments).await {
                    Ok(result) => Ok(json!({
                        "success": true,
                        "messages": result.messages,
                        "description": result.description,
                        "error": null
                    })),
                    Err(e) => Ok(json!({
                        "success": false,
                        "messages": [],
                        "description": null,
                        "error": e.to_string()
                    })),
                }
            },

            Operation::Custom { method, params } => {
                self.tester.send_custom_request(&method, params).await
            },

            Operation::Wait { seconds } => {
                sleep(Duration::from_secs_f64(seconds)).await;
                Ok(json!({ "waited": seconds }))
            },

            Operation::SetVariable { name, value } => {
                self.variables.insert(name.clone(), value.clone());
                Ok(json!({ "variable_set": name }))
            },

            // `execute_operation` sends every UI operation to the driver seam;
            // this arm only guards a direct call with one.
            ui => anyhow::bail!(no_browser_driver_refusal(ui.type_name(), None)),
        }
    }

    /// Call a tool and shape its result for assertions
    async fn tool_call(&mut self, tool: &str, arguments: Value) -> Result<Value> {
        match self.tester.transport_type {
            crate::tester::TransportType::Http | crate::tester::TransportType::JsonRpcHttp => {
                // For both HTTP and JSON-RPC transports, call the tool and extract content
                Ok(match self.tester.call_tool_raw(tool, arguments).await {
                    Ok(result) => tool_result_json(result),
                    Err(e) => json!({
                        "success": false,
                        "result": null,
                        "parsed": null,
                        "error": e.to_string()
                    }),
                })
            },
            crate::tester::TransportType::Stdio => {
                // Fall back to test_tool for stdio transport
                let result = self.tester.test_tool(tool, arguments).await?;
                // Try to parse the details as JSON if it's a string
                let parsed: Option<Value> = result
                    .details
                    .as_ref()
                    .and_then(|d| serde_json::from_str(d).ok());

                Ok(json!({
                    "success": result.status == crate::report::TestStatus::Passed,
                    "result": result.details,
                    "parsed": parsed,
                    "error": result.error
                }))
            },
        }
    }

    /// Substitute variables in operation parameters
    fn substitute_variables_in_operation(&self, operation: &Operation) -> Result<Operation> {
        let text = |v: &str| assertions::substitute_str(v, &self.variables, self.mode);
        let json = |v: &Value| assertions::substitute_json(v, &self.variables, self.mode);
        match operation {
            Operation::ToolCall { tool, arguments } => Ok(Operation::ToolCall {
                tool: text(tool),
                arguments: json(arguments),
            }),
            Operation::ReadResource { uri } => Ok(Operation::ReadResource { uri: text(uri) }),
            Operation::GetPrompt { name, arguments } => Ok(Operation::GetPrompt {
                name: text(name),
                arguments: json(arguments),
            }),
            Operation::Custom { method, params } => Ok(Operation::Custom {
                method: text(method),
                params: json(params),
            }),
            Operation::SetVariable { name, value } => Ok(Operation::SetVariable {
                name: name.clone(),
                value: json(value),
            }),
            ui if ui.is_ui() => Ok(self.substitute_variables_in_ui_operation(ui)),
            other => Ok(other.clone()),
        }
    }

    /// Substitute variables in the JSON-carrying parts of a UI operation:
    /// `ui_open` arguments, `widget` and synthetic result parts, every `with`
    /// value and every `preview_script` argument. A tool-form `ui_open`'s
    /// `tool`, `judge` and the rest pass through unchanged.
    fn substitute_variables_in_ui_operation(&self, operation: &Operation) -> Operation {
        let text = |v: &str| assertions::substitute_str(v, &self.variables, self.mode);
        let json = |v: &Value| assertions::substitute_json(v, &self.variables, self.mode);
        let with = |w: &BTreeMap<String, Value>| -> BTreeMap<String, Value> {
            w.iter().map(|(k, v)| (k.clone(), json(v))).collect()
        };
        match operation {
            Operation::UiOpen {
                tool,
                widget,
                arguments,
                result,
                malformed_result,
                loading,
                ready,
            } => Operation::UiOpen {
                tool: tool.clone(),
                widget: widget.as_deref().map(text),
                arguments: json(arguments),
                result: result.as_ref().map(|parts| substitute_result(parts, &json)),
                malformed_result: malformed_result.as_ref().map(json),
                loading: *loading,
                ready: ready.clone(),
            },
            Operation::UiTap { target, with_ } => Operation::UiTap {
                target: target.clone(),
                with_: with(with_),
            },
            Operation::UiObserveStates {
                target,
                with_,
                attr,
            } => Operation::UiObserveStates {
                target: target.clone(),
                with_: with(with_),
                attr: attr.clone(),
            },
            Operation::UiObserveAttr {
                target,
                with_,
                attr,
            } => Operation::UiObserveAttr {
                target: target.clone(),
                with_: with(with_),
                attr: attr.clone(),
            },
            Operation::UiObserveText { target, with_ } => Operation::UiObserveText {
                target: target.clone(),
                with_: with(with_),
            },
            Operation::UiLayout {
                target,
                with_,
                checks,
                viewport,
            } => Operation::UiLayout {
                target: target.clone(),
                with_: with(with_),
                checks: checks.clone(),
                viewport: *viewport,
            },
            Operation::ModelTurn {
                say,
                preview_script,
            } => Operation::ModelTurn {
                say: say.clone(),
                preview_script: preview_script
                    .iter()
                    .map(|call| PreviewCall {
                        tool: call.tool.clone(),
                        arguments: json(&call.arguments),
                    })
                    .collect(),
            },
            other => other.clone(),
        }
    }

    /// Run assertions against a response. Expected values are interpolated
    /// first in a visual scenario; a legacy scenario compares them literally.
    fn run_assertions(&self, assertions: &[Assertion], response: &Value) -> Vec<AssertionResult> {
        assertions
            .iter()
            .map(|assertion| {
                let assertion =
                    assertions::interpolate_assertion(assertion, &self.variables, self.mode);
                assertions::evaluate_assertion(&assertion, response)
            })
            .collect()
    }

    /// Print a summary of the scenario execution
    fn print_summary(&self, result: &ScenarioResult) {
        println!("\n{}", "─".repeat(60));
        println!("{}", "Scenario Summary:".bold());
        println!("  Name: {}", result.scenario_name);
        println!(
            "  Status: {}",
            if result.success {
                "PASSED".green().bold()
            } else {
                "FAILED".red().bold()
            }
        );
        println!("  Duration: {:.2}s", result.duration.as_secs_f64());
        println!("  Steps: {}/{}", result.steps_completed, result.steps_total);
        let host_only = result
            .step_results
            .iter()
            .filter(|r| is_real_host_only(r))
            .count();
        if host_only > 0 {
            println!("  Real host only: {host_only} step(s) not run on preview");
        }

        if let Some(error) = &result.error {
            println!("  Error: {}", error.red());
        }

        println!("{}", "─".repeat(60));
    }
}

/// True when a step runs on the preview host (see [`step_runs_on_preview`])
fn runs_here(step: &TestStep) -> bool {
    step_runs_on_preview(&step.hosts, &step.operation)
}

/// True when no main step of `scenario` runs on preview: every entry of
/// `steps` is a `judge` or names `hosts` without `preview`.
///
/// Such a scenario can test nothing on preview, so even when every step it
/// did run (setup, cleanup) succeeds it is not a pass on the legacy route
/// (review-2 WR-02, D-10). Validation guarantees at least one main step, so
/// an empty `steps` list never reaches this check.
pub fn runs_no_main_step(scenario: &TestScenario) -> bool {
    !scenario.steps.iter().any(runs_here)
}

/// The legacy route's verdict for a scenario that succeeded while none of
/// its main steps ran on preview (see [`runs_no_main_step`]): it tested
/// nothing, so it is never reported as passed (review-2 WR-02, D-10, D-16).
///
/// Returned (inside an [`anyhow::Error`]) by
/// [`crate::run_scenario_with_transport`]; recover it with
/// `err.downcast_ref::<NothingRan>()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NothingRan {
    /// The scenario's name
    pub scenario: String,
    /// How many of its steps need a real host and were not run
    pub host_only: usize,
}

impl std::fmt::Display for NothingRan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "nothing ran: no main step of scenario '{}' runs on preview ({} step(s) need a real host)",
            self.scenario, self.host_only
        )
    }
}

impl std::error::Error for NothingRan {}

/// True for the result of a step recorded `real_host_only` (not run on preview)
pub(crate) fn is_real_host_only(result: &StepResult) -> bool {
    result.status == Some(StepStatus::RealHostOnly)
}

/// The result of a step that was not run: no response, no substitution
fn unexecuted_step(step: &TestStep, status: StepStatus) -> StepResult {
    StepResult {
        step_name: step.name.clone(),
        success: false,
        duration: Duration::ZERO,
        response: None,
        assertion_results: vec![],
        error: None,
        status: Some(status),
        intent: step.intent.clone(),
        hosts: step.hosts.clone(),
        artifacts: Vec::new(),
    }
}

/// Accumulates the scenario-level outcome of `execute_reported`
#[derive(Default)]
struct ReportedRun {
    results: Vec<StepResult>,
    executed: usize,
    failed: bool,
    /// Set once a setup or main step halts the scenario (D-13 / E3)
    halted: bool,
    error: Option<String>,
}

impl ReportedRun {
    /// Fold one step's status into the scenario outcome. A legacy main step
    /// with `continue_on_failure` may fail without failing the scenario, as in
    /// `execute`.
    fn record(&mut self, section: &str, step: &TestStep, result: &StepResult, halts: bool) {
        self.halted |= halts;
        let status = result.status.unwrap_or(StepStatus::Fail);
        if status.is_executed() {
            self.executed += 1;
        }
        let tolerated =
            status == StepStatus::Fail && step.continue_on_failure && section == "steps";
        if matches!(status, StepStatus::Pass | StepStatus::RealHostOnly) || tolerated {
            return;
        }
        self.failed = true;
        if self.error.is_none() && status != StepStatus::Blocked {
            self.error = match section {
                "setup" => Some("Setup step failed".to_string()),
                "steps" => Some(format!("Step '{}' failed", step.name)),
                _ => None,
            };
        }
    }

    fn finish(self, scenario_name: String, duration: Duration) -> ScenarioResult {
        ScenarioResult {
            scenario_name,
            success: !self.failed,
            duration,
            steps_completed: self.executed,
            steps_total: self.results.len(),
            step_results: self.results,
            error: self.error,
        }
    }
}

/// Shape a tool result for assertions: the joined text content, parsed as
/// JSON when it parses, and an error when the text starts with `Error:` or the
/// result carries `isError`
fn tool_result_json(result: pmcp::types::CallToolResult) -> Value {
    // Extract the text content from the response
    let content_text = result
        .content
        .into_iter()
        .filter_map(|c| match c {
            pmcp::types::Content::Text { text } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");

    // Check if the content indicates an error
    if content_text.starts_with("Error:") || result.is_error {
        return json!({
            "success": false,
            "result": content_text,
            "parsed": null,
            "error": content_text
        });
    }
    // Try to parse the content as JSON for easier assertions
    // This allows using paths like "parsed.result" instead of string matching
    let parsed: Option<Value> = serde_json::from_str(&content_text).ok();
    json!({
        "success": true,
        "result": content_text,
        "parsed": parsed,
        "error": null
    })
}

/// An evidence path relative to the run directory, as a string. A relative
/// path that already starts with `run_dir` (a relative run directory) is
/// stripped directly; any other relative path from the driver is taken as
/// relative to the step's directory (G-130-R5-03).
fn artifact_path(run_dir: &Path, dir: &Path, path: &Path) -> String {
    if let (false, Ok(rest)) = (path.is_absolute(), path.strip_prefix(run_dir)) {
        return rest.to_string_lossy().into_owned();
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    };
    absolute
        .strip_prefix(run_dir)
        .unwrap_or(&absolute)
        .to_string_lossy()
        .into_owned()
}

/// Append `message` to a step's error text
fn append_error(result: &mut StepResult, message: String) {
    result.error = Some(match result.error.take() {
        Some(existing) => format!("{existing}; {message}"),
        None => message,
    });
}

fn print_failed_assertion(assertion: &AssertionResult) {
    println!(
        "      {} Assertion failed: {}",
        "✗".red(),
        assertion.message.as_ref().unwrap_or(&assertion.assertion)
    );
    // Show actual vs expected for easier debugging
    if let Some(ref expected) = assertion.expected_value {
        println!(
            "        {} {}",
            "Expected:".yellow(),
            format_value_compact(expected)
        );
    }
    if let Some(ref actual) = assertion.actual_value {
        println!(
            "        {} {}",
            "Actual:".yellow(),
            format_value_compact(actual)
        );
    } else {
        println!("        {} null (path not found)", "Actual:".yellow());
    }
}

// ---------------------------------------------------------------------------
// UI operation handlers (one per op). Each resolves and counts its selector
// BEFORE it touches the element, and maps a driver's SelectorError to
// UiOutcome::Selector through the one typed path.
// ---------------------------------------------------------------------------

/// The name of the assertion strict mode adds to a `ui_layout` step with
/// findings (G-130-R3-04)
pub const STRICT_LAYOUT_ASSERTION: &str = "layout findings (--strict)";

/// How many findings a layout warning or strict failure message lists
const LAYOUT_SUMMARY_FINDINGS: usize = 5;

/// The first [`LAYOUT_SUMMARY_FINDINGS`] findings of a layout observation as
/// `check element; check element; ...` (the strings were cleaned and capped
/// in the frame, T-130-109)
fn layout_summary(response: &Value) -> String {
    let findings = response
        .get("findings")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    findings
        .iter()
        .take(LAYOUT_SUMMARY_FINDINGS)
        .map(|f| {
            let field = |key: &str| f.get(key).and_then(Value::as_str).unwrap_or("?");
            format!("{} {}", field("check"), field("element"))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The parts of a `ui_layout` step, after variable substitution
struct LayoutStep<'s> {
    target: Option<&'s str>,
    with_: &'s BTreeMap<String, Value>,
    checks: &'s [LayoutCheck],
    viewport: Option<Viewport>,
}

/// Run a `ui_layout` step's checks (G-130-R3-04): resolve its `target` to
/// exactly one element when given and each `clamp` target to at least one
/// (D-03), apply the step's own `viewport` when it has one, and observe what
/// the driver reports. It does not restore the scenario's frame size:
/// `viewport_applied` is set once the step viewport is applied, and the
/// executor restores the frame after the step's evidence (G-130-R4-02).
async fn ui_layout(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    step: &LayoutStep<'_>,
    viewport_applied: &mut bool,
) -> Result<UiOutcome> {
    let scope = match step.target {
        Some(name) => match locate(driver, selectors, name, step.with_).await? {
            Ok(css) => Some(css),
            Err(e) => return Ok(UiOutcome::Selector(e)),
        },
        None => None,
    };
    let spec = match layout_spec(driver, selectors, step.with_, step.checks).await? {
        Ok(spec) => spec,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    let Some(viewport) = step.viewport else {
        return run_layout(driver, scope.as_deref(), &spec, step.target).await;
    };
    driver
        .set_environment(&HostEnvironment::from(Some(viewport)))
        .await
        .map_err(|e| anyhow::anyhow!("the step viewport could not be applied: {e:#}"))?;
    *viewport_applied = true;
    run_layout(driver, scope.as_deref(), &spec, step.target).await
}

/// Ask the driver for the layout observation
async fn run_layout(
    driver: &mut dyn UiDriver,
    scope: Option<&str>,
    spec: &LayoutSpec,
    target: Option<&str>,
) -> Result<UiOutcome> {
    match driver.layout(scope, spec).await {
        Ok(observed) => Ok(UiOutcome::Observed(observed)),
        Err(e) => driver_error(e, target.unwrap_or_default()),
    }
}

/// The [`LayoutSpec`] of `checks`: each check as the JSON the in-frame
/// script reads, a `clamp` naming the CSS its target resolves to (with
/// `with_`) instead of the name. A clamp target that matches nothing is a
/// `NotFound` selector error; any positive count is allowed.
async fn layout_spec(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    with_: &BTreeMap<String, Value>,
    checks: &[LayoutCheck],
) -> Result<std::result::Result<LayoutSpec, SelectorError>> {
    let mut resolved = Vec::with_capacity(checks.len());
    for check in checks {
        let LayoutCheck::Clamp { target, max_lines } = check else {
            resolved.push(serde_json::to_value(check)?);
            continue;
        };
        let css = match locate_by(driver, selectors, target, with_, Matches::AtLeastOne).await? {
            Ok(css) => css,
            Err(e) => return Ok(Err(e)),
        };
        resolved.push(json!({ "check": "clamp", "css": css, "max_lines": max_lines }));
    }
    Ok(Ok(LayoutSpec { checks: resolved }))
}

/// A [`SelectorError`] carried by a driver error, named after the step's
/// selector when the driver left the name empty; otherwise the error itself
fn as_selector_error(err: anyhow::Error, name: &str) -> Result<SelectorError> {
    let found = err.downcast_ref::<SelectorError>().map(|sel| {
        let mut sel = sel.clone();
        if sel.name.is_empty() {
            sel.name = name.to_string();
        }
        sel
    });
    found.ok_or(err)
}

/// A driver error as a step outcome: a selector problem or a plain failure
fn driver_error(err: anyhow::Error, name: &str) -> Result<UiOutcome> {
    as_selector_error(err, name).map(UiOutcome::Selector)
}

/// How many elements a located selector must match
#[derive(Debug, Clone, Copy)]
enum Matches {
    /// Exactly one ([`classify_match_count`]): a target a step acts on
    ExactlyOne,
    /// At least one: a `clamp` target, whose every match is measured
    AtLeastOne,
}

/// Resolve `name`, count its matches and apply `rule`
async fn locate_by(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    name: &str,
    with_: &BTreeMap<String, Value>,
    rule: Matches,
) -> Result<std::result::Result<String, SelectorError>> {
    let css = match resolve_selector(selectors, name, with_) {
        Ok(css) => css,
        Err(e) => return Ok(Err(e)),
    };
    let count = match driver.count(&css).await {
        Ok(n) => n,
        Err(e) => return as_selector_error(e, name).map(Err),
    };
    let checked = match (rule, count) {
        (Matches::ExactlyOne, _) => classify_match_count(name, &css, count),
        (Matches::AtLeastOne, 0) => {
            Err(SelectorError::new(name, &css, SelectorErrorKind::NotFound))
        },
        (Matches::AtLeastOne, _) => Ok(()),
    };
    Ok(checked.map(|()| css))
}

/// Resolve `name`, count its matches and apply the exactly-one rule
async fn locate(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    name: &str,
    with_: &BTreeMap<String, Value>,
) -> Result<std::result::Result<String, SelectorError>> {
    locate_by(driver, selectors, name, with_, Matches::ExactlyOne).await
}

/// The `ui_open` parts substituted through their JSON form; parts that no
/// longer parse after substitution are kept as written.
fn substitute_result(parts: &SyntheticResult, json: &dyn Fn(&Value) -> Value) -> SyntheticResult {
    serde_json::to_value(parts)
        .ok()
        .and_then(|v| serde_json::from_value(json(&v)).ok())
        .unwrap_or_else(|| parts.clone())
}

/// A `ui_open` of either form: the widget form renders a synthetic result
/// (G-130-R3-03), the tool form calls its tool exactly as before.
async fn ui_open_any(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    op: &Operation,
) -> Result<UiOutcome> {
    if let (
        Some(open),
        Operation::UiOpen {
            widget: Some(widget),
            ready,
            ..
        },
    ) = (synthetic_open(op), op)
    {
        let spec = open.map_err(|reason| anyhow::anyhow!(reason))?;
        return ui_open_synthetic(driver, selectors, &spec, widget, ready).await;
    }
    // Validation leaves the tool form here; a hand-built op with neither
    // `tool` nor `widget` is refused with the validation message.
    let Operation::UiOpen {
        tool: Some(tool),
        arguments,
        ready,
        ..
    } = op
    else {
        anyhow::bail!("`ui_open` takes exactly one of `tool` and `widget`");
    };
    ui_open(driver, selectors, tool, arguments, ready).await
}

/// Render `widget` as `spec` with a synthetic result and no tool call
/// (G-130-R3-03); the observation is `{widget, rendered, delivered}`. `spec`
/// is built by [`synthetic_open`], the one conversion `cargo pmcp preview
/// --scenarios` also uses (130-29): a path-form widget
/// ([`crate::scenario::is_widget_path`]) is rendered from the file's HTML;
/// otherwise the widget URI rule is checked again, after variable
/// substitution (T-130-100).
async fn ui_open_synthetic(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    spec: &SyntheticOpen,
    widget: &str,
    ready: &str,
) -> Result<UiOutcome> {
    let css = match resolve_selector(selectors, ready, &BTreeMap::new()) {
        Ok(css) => css,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    let delivered = spec.delivery.name();
    // As for `open`, the driver checks `ready` in the NEW widget document
    match driver.open_synthetic(spec, &css).await {
        Ok(()) => Ok(UiOutcome::Observed(
            json!({ "widget": widget, "rendered": true, "delivered": delivered }),
        )),
        Err(e) => driver_error(e, ready),
    }
}

async fn ui_open(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    tool: &str,
    arguments: &Value,
    ready: &str,
) -> Result<UiOutcome> {
    let css = match resolve_selector(selectors, ready, &BTreeMap::new()) {
        Ok(css) => css,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    // The driver checks `ready` in the NEW widget document, after navigation
    match driver.open(tool, arguments, &css).await {
        Ok(()) => Ok(UiOutcome::Observed(
            json!({ "tool": tool, "rendered": true }),
        )),
        Err(e) => driver_error(e, ready),
    }
}

async fn ui_tap(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    target: &str,
    with_: &BTreeMap<String, Value>,
) -> Result<UiOutcome> {
    let css = match locate(driver, selectors, target, with_).await? {
        Ok(css) => css,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    match driver.tap(&css).await {
        Ok(p) => Ok(UiOutcome::Observed(
            json!({ "tapped": css, "x": p.x.round(), "y": p.y.round() }),
        )),
        Err(e) => driver_error(e, target),
    }
}

async fn ui_observe_states(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    target: &str,
    with_: &BTreeMap<String, Value>,
    attr: &str,
) -> Result<UiOutcome> {
    let css = match locate(driver, selectors, target, with_).await? {
        Ok(css) => css,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    match driver.states(&css, attr).await {
        Ok(states) => Ok(UiOutcome::Observed(
            json!({ "current": states.last().cloned(), "states": states }),
        )),
        Err(e) => driver_error(e, target),
    }
}

async fn ui_observe_attr(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    target: &str,
    with_: &BTreeMap<String, Value>,
    attr: &str,
) -> Result<UiOutcome> {
    let css = match locate(driver, selectors, target, with_).await? {
        Ok(css) => css,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    match driver.attr(&css, attr).await {
        Ok(value) => Ok(UiOutcome::Observed(json!({ "value": value }))),
        Err(e) => driver_error(e, target),
    }
}

async fn ui_observe_text(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    target: &str,
    with_: &BTreeMap<String, Value>,
) -> Result<UiOutcome> {
    let css = match locate(driver, selectors, target, with_).await? {
        Ok(css) => css,
        Err(e) => return Ok(UiOutcome::Selector(e)),
    };
    match driver.text(&css).await {
        Ok(text) => Ok(UiOutcome::Observed(json!({ "text": text }))),
        Err(e) => driver_error(e, target),
    }
}

/// Every incoming widget message of the page (all epochs) for `method`
async fn ui_observe_bridge(driver: &mut dyn UiDriver, method: &str) -> Result<UiOutcome> {
    let slice = driver.bridge_log(0).await?;
    if slice.dropped > 0 {
        anyhow::bail!(
            "the bridge log dropped {} entries, so `{method}` messages cannot be counted",
            slice.dropped
        );
    }
    Ok(UiOutcome::Observed(bridge_observation(
        &slice.entries,
        method,
    )))
}

/// A simulated model turn (D-06): only `preview_script` runs, as host calls;
/// no model is called
async fn model_turn(
    driver: &mut dyn UiDriver,
    say: &str,
    preview_script: &[PreviewCall],
) -> Result<UiOutcome> {
    let mut calls = Vec::with_capacity(preview_script.len());
    for call in preview_script {
        driver.host_call(&call.tool, &call.arguments).await?;
        calls.push(json!({ "tool": call.tool, "arguments": call.arguments, "origin": "host" }));
    }
    Ok(UiOutcome::Observed(json!({
        "said": say,
        "simulated": true,
        "reply": null,
        "tool_calls": calls,
    })))
}

/// Longest string, in chars, that [`format_value_compact`] prints whole
const COMPACT_STRING_CHARS: usize = 100;

/// Format a JSON value compactly for display in error messages.
/// Truncates long strings and arrays for readability. A string is cut after
/// its first 100 chars, never inside a multibyte character (WR-06).
fn format_value_compact(value: &Value) -> String {
    match value {
        Value::String(s) => match s.char_indices().nth(COMPACT_STRING_CHARS) {
            Some((cut, _)) => format!("\"{}...\" ({} chars)", &s[..cut], s.chars().count()),
            None => format!("{:?}", s),
        },
        Value::Array(arr) => {
            if arr.len() > 5 {
                format!("[{} items]", arr.len())
            } else {
                format!("{}", value)
            }
        },
        Value::Object(obj) => {
            let keys: Vec<&str> = obj.keys().take(5).map(|s| s.as_str()).collect();
            if obj.len() > 5 {
                format!("{{{}... ({} keys)}}", keys.join(", "), obj.len())
            } else {
                format!("{}", value)
            }
        },
        _ => format!("{}", value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W6_W8: &str = include_str!("../tests/fixtures/visual/shortlist-w6-w8.visual.yaml");

    fn w6_w8() -> TestScenario {
        serde_yaml::from_str(W6_W8).expect("spike 021 W6-W8 must parse")
    }

    /// A tester that never connects ([`ServerTester::offline`])
    fn offline_tester() -> ServerTester {
        ServerTester::offline().expect("offline tester")
    }

    /// G-130-R5-03: with a relative run directory, a driver path that already
    /// starts with it is not joined onto the step directory a second time; a
    /// bare file name and an absolute path still give the run-relative path.
    #[test]
    fn artifact_path_relative_run_dir_not_doubled() {
        let run_dir = Path::new("target/pmcp-visual/r1");
        let dir = run_dir.join("01-s/02-step");
        let full = dir.join("widget.png");
        let want = Path::new("01-s/02-step/widget.png")
            .to_string_lossy()
            .into_owned();
        assert_eq!(artifact_path(run_dir, &dir, &full), want);
        assert_eq!(artifact_path(run_dir, &dir, Path::new("widget.png")), want);
        let abs_run = std::env::temp_dir().join("pmcp-visual/r1");
        let abs_dir = abs_run.join("01-s/02-step");
        let abs_full = abs_dir.join("widget.png");
        assert_eq!(artifact_path(&abs_run, &abs_dir, &abs_full), want);
    }

    #[test]
    fn visual_schema_refusal_names_first_ui_step() {
        assert_eq!(
            w6_w8().ui_refusal_message().as_deref(),
            Some(
                "this scenario has UI steps (ui_open at step 'Show the shortlist'); this \
                 mcp-tester build has no browser driver — run it with `cargo pmcp test run`"
            )
        );
    }

    #[tokio::test]
    async fn visual_schema_executor_refuses_before_step_1() {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false);
        let err = executor
            .execute(w6_w8())
            .await
            .expect_err("a driverless build must refuse a visual scenario");
        assert_eq!(Some(err.to_string()), w6_w8().ui_refusal_message());
    }

    /// A one-step scenario with `variables`; `visual` adds a UI cleanup step so
    /// that `requires_ui()` is true while step 0 stays the same
    fn scenario_with(variables: Value, step: Value, visual: bool) -> TestScenario {
        let mut doc = json!({
            "name": "frozen",
            "variables": variables,
            "steps": [step],
        });
        if visual {
            doc["cleanup"] =
                json!([{ "name": "ask", "operation": { "type": "judge", "question": "ok?" } }]);
        }
        serde_json::from_value(doc).expect("test scenario")
    }

    fn substituted_arguments(scenario: &TestScenario) -> Value {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false);
        executor.prepare(scenario);
        match executor
            .substitute_variables_in_operation(&scenario.steps[0].operation)
            .unwrap()
        {
            Operation::ToolCall { arguments, .. } => arguments,
            other => panic!("unexpected {other:?}"),
        }
    }

    async fn assertions_pass(scenario: &TestScenario, response: &Value) -> bool {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false);
        executor.prepare(scenario);
        executor
            .run_assertions(&scenario.steps[0].assertions, response)
            .iter()
            .all(|r| r.passed)
    }

    fn tool_step(arg: &str) -> Value {
        json!({ "name": "call", "operation": { "type": "tool_call", "tool": "t", "arguments": { "n": arg } } })
    }

    #[test]
    fn legacy_frozen_typed_arg_stays_string() {
        let legacy = scenario_with(json!({"count": 3}), tool_step("${count}"), false);
        assert!(!legacy.requires_ui());
        assert_eq!(substituted_arguments(&legacy), json!({"n": "3"}));

        let visual = scenario_with(json!({"count": 3}), tool_step("${count}"), true);
        assert!(visual.requires_ui());
        assert_eq!(substituted_arguments(&visual), json!({"n": 3}));
    }

    #[tokio::test]
    async fn legacy_frozen_assertion_literal_not_interpolated() {
        let step = json!({
            "name": "call",
            "operation": { "type": "list_tools" },
            "assertions": [{ "type": "contains", "path": "text", "value": "${x}" }],
        });
        let response = json!({ "text": "literal ${x} here" });
        let legacy = scenario_with(json!({"x": "hello"}), step.clone(), false);
        assert!(
            assertions_pass(&legacy, &response).await,
            "legacy compares `${{x}}` literally"
        );
        let visual = scenario_with(json!({"x": "hello"}), step, true);
        assert!(
            !assertions_pass(&visual, &response).await,
            "visual interpolates `${{x}}` to `hello`"
        );
    }

    #[test]
    fn legacy_frozen_dotted_token_left_literal() {
        let legacy = scenario_with(json!({"a": {"b": 1}}), tool_step("${a.b}"), false);
        assert_eq!(substituted_arguments(&legacy), json!({"n": "${a.b}"}));

        let visual = scenario_with(json!({"a": {"b": 1}}), tool_step("${a.b}"), true);
        assert_eq!(substituted_arguments(&visual), json!({"n": 1}));
    }

    #[test]
    fn visual_schema_ui_arguments_substituted() {
        let mut scenario = w6_w8();
        scenario
            .variables
            .insert("second_card".into(), json!({"value": "ep-2"}));
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false);
        executor.prepare(&scenario);
        let model_turn = &scenario.steps[9].operation;
        match executor
            .substitute_variables_in_operation(model_turn)
            .unwrap()
        {
            Operation::ModelTurn { preview_script, .. } => {
                assert_eq!(preview_script[0].arguments, json!({"id": "ep-2"}));
            },
            other => panic!("unexpected {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // Phase 130-03: the UiDriver seam and execute_reported
    // -----------------------------------------------------------------------

    use crate::visual_core::{
        BridgeLogSlice, EntryKind, HostEnvironment, LayoutSpec, LogEntry, ScenarioRunReport,
        SelectorErrorKind, SyntheticDelivery, SyntheticOpen, TapPoint, UiFuture, WidgetSource,
    };
    use std::path::{Path, PathBuf};

    const CARD: &str = "[data-testid=\"card\"]:nth-of-type({n})";
    const SHORTLIST: &str = "[data-testid=\"shortlist\"][data-rendered]";

    /// The CSS a W6-W8 selector resolves to for card `n`
    fn w_css(suffix: &str, n: u32) -> String {
        let card = CARD.replace("{n}", &n.to_string());
        if suffix.is_empty() {
            card
        } else {
            format!("{card} [data-testid=\"{suffix}\"]")
        }
    }

    fn ready() -> std::future::Ready<()> {
        std::future::ready(())
    }

    fn boxed<'a, T: Send + 'a>(value: anyhow::Result<T>) -> UiFuture<'a, T> {
        Box::pin(async move {
            ready().await;
            value
        })
    }

    /// A browser driver scripted from maps; it records every call it receives
    #[derive(Default)]
    struct ScriptedDriver {
        counts: HashMap<String, usize>,
        count_errors: HashMap<String, SelectorErrorKind>,
        open_error: Option<SelectorErrorKind>,
        states: HashMap<String, Vec<Value>>,
        texts: HashMap<String, String>,
        attrs: HashMap<(String, String), Value>,
        log: Vec<LogEntry>,
        host_calls: Vec<(String, Value)>,
        synthetic_opens: Vec<SyntheticOpen>,
        /// Every `set_environment` call, with the number of calls noted
        /// before it (0 = before any other driver call)
        environments: Vec<(usize, HostEnvironment)>,
        environment_fails: bool,
        /// What `layout` answers (`None`: no findings at a 600x400 frame)
        layout_result: Option<Value>,
        /// Every `layout` call: the scope CSS and the spec
        layouts: Vec<(Option<String>, LayoutSpec)>,
        /// The next `layout` call fails (once; the call is recorded first)
        layout_fails: bool,
        /// The next `layout` call answers only after this delay (once; the
        /// call is recorded first, so a step timeout drops it mid-wait)
        layout_delay: Option<Duration>,
        calls: Vec<String>,
        frame: bool,
        captures: Vec<PathBuf>,
        capture_fails: bool,
        seq: u64,
    }

    fn log_entry(seq: u64, method: &str, raw: Value) -> LogEntry {
        LogEntry {
            seq,
            t: seq * 10,
            epoch: 1,
            incoming: true,
            kind: EntryKind::Request,
            id: Some(json!(seq)),
            method: Some(method.to_string()),
            label: None,
            raw,
        }
    }

    impl ScriptedDriver {
        /// The W6-W8 world: every step of spike 021's file passes
        fn w6_w8() -> Self {
            let mut d = Self::default();
            d.states.insert(
                w_css("save-toggle", 1),
                vec![json!("unsaved"), json!("saving"), json!("saved")],
            );
            d.states.insert(
                w_css("save-toggle", 2),
                vec![json!("unsaved"), json!("saved")],
            );
            d.texts
                .insert(w_css("card-status", 1), "Saved to your queue.".into());
            d.texts.insert(w_css("card-title", 1), "Ep 1".into());
            d.attrs
                .insert((w_css("", 2), "data-episode-id".into()), json!("ep-2"));
            d.log = vec![
                log_entry(
                    1,
                    "tools/call",
                    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": {"name": "save_episode", "arguments": {"id": "ep-1"}}}),
                ),
                log_entry(
                    2,
                    "ui/update-model-context",
                    json!({"jsonrpc": "2.0", "id": 2, "method": "ui/update-model-context",
                           "params": {"content": [{"type": "text", "text": "The user saved Ep 1."}]}}),
                ),
            ];
            d
        }

        fn note(&mut self, call: String) {
            self.calls.push(call);
        }
    }

    impl UiDriver for ScriptedDriver {
        fn open<'a>(
            &'a mut self,
            tool: &'a str,
            _arguments: &'a Value,
            ready_css: &'a str,
        ) -> UiFuture<'a, ()> {
            self.note(format!("open:{tool}"));
            let result = match self.open_error {
                Some(kind) => Err(SelectorError::new("", ready_css, kind).into()),
                None => {
                    self.frame = true;
                    Ok(())
                },
            };
            boxed(result)
        }

        fn count<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, usize> {
            self.note(format!("count:{css}"));
            let result = match self.count_errors.get(css) {
                Some(kind) => Err(SelectorError::new("", css, *kind).into()),
                None => Ok(*self.counts.get(css).unwrap_or(&1)),
            };
            boxed(result)
        }

        fn tap<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, TapPoint> {
            self.note(format!("tap:{css}"));
            boxed(Ok(TapPoint { x: 10.4, y: 20.6 }))
        }

        fn states<'a>(&'a mut self, css: &'a str, _attr: &'a str) -> UiFuture<'a, Vec<Value>> {
            self.note(format!("states:{css}"));
            boxed(Ok(self.states.get(css).cloned().unwrap_or_default()))
        }

        fn attr<'a>(&'a mut self, css: &'a str, attr: &'a str) -> UiFuture<'a, Value> {
            self.note(format!("attr:{css}"));
            let key = (css.to_string(), attr.to_string());
            boxed(Ok(self.attrs.get(&key).cloned().unwrap_or(Value::Null)))
        }

        fn text<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, String> {
            self.note(format!("text:{css}"));
            boxed(Ok(self.texts.get(css).cloned().unwrap_or_default()))
        }

        fn bridge_log(&mut self, since_seq: u64) -> UiFuture<'_, BridgeLogSlice> {
            self.note("bridge_log".into());
            let entries: Vec<LogEntry> = self
                .log
                .iter()
                .filter(|e| e.seq >= since_seq)
                .cloned()
                .collect();
            let next_seq = self.log.iter().map(|e| e.seq + 1).max().unwrap_or(0);
            boxed(Ok(BridgeLogSlice {
                entries,
                dropped: 0,
                next_seq,
            }))
        }

        fn host_call<'a>(&'a mut self, tool: &'a str, arguments: &'a Value) -> UiFuture<'a, ()> {
            self.note(format!("host_call:{tool}"));
            self.host_calls.push((tool.to_string(), arguments.clone()));
            boxed(Ok(()))
        }

        fn has_frame(&mut self) -> UiFuture<'_, bool> {
            boxed(Ok(self.frame))
        }

        fn open_synthetic<'a>(
            &'a mut self,
            spec: &'a SyntheticOpen,
            ready_css: &'a str,
        ) -> UiFuture<'a, ()> {
            self.note("open_synthetic".into());
            self.synthetic_opens.push(spec.clone());
            let result = match self.open_error {
                Some(kind) => Err(SelectorError::new("", ready_css, kind).into()),
                None => {
                    self.frame = true;
                    Ok(())
                },
            };
            boxed(result)
        }

        fn set_environment<'a>(&'a mut self, env: &'a HostEnvironment) -> UiFuture<'a, ()> {
            self.environments.push((self.calls.len(), env.clone()));
            self.note("set_environment".into());
            if self.environment_fails {
                return boxed(Err(anyhow::anyhow!(
                    "the preview host did not apply width: asked 320, got null"
                )));
            }
            boxed(Ok(()))
        }

        fn layout<'a>(
            &'a mut self,
            scope_css: Option<&'a str>,
            spec: &'a LayoutSpec,
        ) -> UiFuture<'a, Value> {
            self.note("layout".into());
            self.layouts
                .push((scope_css.map(str::to_string), spec.clone()));
            if std::mem::take(&mut self.layout_fails) {
                return boxed(Err(anyhow::anyhow!("scripted layout failure")));
            }
            let clean = json!({"width": 600, "height": 400, "count": 0, "findings": [], "truncated": false});
            let answer = Ok(self.layout_result.clone().unwrap_or(clean));
            match self.layout_delay.take() {
                Some(delay) => Box::pin(async move {
                    sleep(delay).await;
                    answer
                }),
                None => boxed(answer),
            }
        }

        fn begin_step(&mut self) -> UiFuture<'_, u64> {
            self.seq += 1;
            boxed(Ok(self.seq))
        }

        fn capture_evidence<'a>(
            &'a mut self,
            dir: &'a Path,
            target_css: Option<&'a str>,
            since_seq: u64,
        ) -> UiFuture<'a, Vec<PathBuf>> {
            self.note("capture".into());
            if self.capture_fails {
                return boxed(Err(anyhow::anyhow!("screenshot timed out")));
            }
            let mut written = Vec::new();
            for (file, body) in [
                ("widget.png", "png".to_string()),
                ("widget.html", "<html></html>".to_string()),
                ("bridge.json", format!("{{\"since\":{since_seq}}}")),
                ("states.json", format!("{{\"target\":{:?}}}", target_css)),
            ] {
                let path = dir.join(file);
                if let Err(e) = std::fs::write(&path, body) {
                    return boxed(Err(e.into()));
                }
                written.push(path);
            }
            self.captures.extend(written.iter().cloned());
            boxed(Ok(written))
        }
    }

    async fn run_reported(scenario: TestScenario, driver: &mut ScriptedDriver) -> ScenarioResult {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false).with_ui_driver(driver);
        executor
            .execute_reported(scenario)
            .await
            .expect("execute_reported")
    }

    fn report(results: Vec<ScenarioResult>) -> ScenarioRunReport {
        ScenarioRunReport::from_results("test-run", None, results, Vec::new(), false)
    }

    fn step<'r>(result: &'r ScenarioResult, name: &str) -> &'r StepResult {
        result
            .step_results
            .iter()
            .find(|s| s.step_name == name)
            .unwrap_or_else(|| panic!("no step named {name}"))
    }

    /// A small visual scenario: open the shortlist, then the given steps
    fn visual(steps: Value) -> TestScenario {
        serde_json::from_value(json!({
            "name": "small visual",
            "selectors": { "shortlist": SHORTLIST, "toggle": format!("{CARD} [data-testid=\"save-toggle\"]") },
            "setup": [{ "name": "open", "operation": { "type": "ui_open", "tool": "show_shortlist", "ready": "shortlist" } }],
            "steps": steps,
        }))
        .expect("visual test scenario")
    }

    /// A visual scenario whose setup is one `ui_open` (`open`), with
    /// `variables`, and a `judge` as its one main step
    fn synthetic_visual(open: Value, variables: Value) -> TestScenario {
        serde_json::from_value(json!({
            "name": "synthetic",
            "variables": variables,
            "selectors": { "list": "[data-testid=\"list\"]" },
            "setup": [{ "name": "open", "operation": open }],
            "steps": [{ "name": "ask", "operation": { "type": "judge", "question": "ok?" } }],
        }))
        .expect("synthetic test scenario")
    }

    /// G-130-R3-03 (130-23): a widget-form `ui_open` calls `open_synthetic`
    /// once with the matching delivery, never `open`, and `${var}` in
    /// `widget`, `arguments` and the result parts is substituted.
    #[tokio::test]
    async fn visual_exec_synthetic_open_dispatches() {
        let base = json!({ "type": "ui_open", "widget": "ui://app/${w}", "arguments": { "q": "${q}" }, "ready": "list" });
        let with = |key: &str, value: Value| {
            let mut op = base.clone();
            op[key] = value;
            op
        };
        let cases = [
            (
                with(
                    "result",
                    json!({ "structuredContent": { "title": "${t}" }, "_meta": { "k": 1 } }),
                ),
                SyntheticDelivery::Result(
                    json!({ "structuredContent": { "title": "Long" }, "_meta": { "k": 1 } }),
                ),
                "result",
            ),
            (
                with("malformed_result", json!({ "x": "${t}" })),
                SyntheticDelivery::Malformed(json!({ "x": "Long" })),
                "malformed",
            ),
            (
                with("loading", json!(true)),
                SyntheticDelivery::Loading,
                "loading",
            ),
        ];
        for (open, delivery, name) in cases {
            let scenario =
                synthetic_visual(open, json!({ "w": "cards", "q": "rust", "t": "Long" }));
            scenario.validate().expect("a valid widget form");
            let mut driver = ScriptedDriver::default();
            let result = run_reported(scenario, &mut driver).await;
            let opened = step(&result, "open");
            assert_eq!(
                opened.status,
                Some(StepStatus::Pass),
                "{name}: {:?}",
                opened.error
            );
            assert_eq!(
                opened.response,
                Some(json!({ "widget": "ui://app/cards", "rendered": true, "delivered": name })),
                "{name}"
            );
            assert_eq!(
                driver.synthetic_opens,
                vec![SyntheticOpen {
                    source: WidgetSource::Uri("ui://app/cards".into()),
                    arguments: json!({ "q": "rust" }),
                    delivery,
                }],
                "{name}"
            );
            assert!(
                !driver.calls.iter().any(|c| c.starts_with("open:")),
                "{name}: a widget-form open called a tool: {:?}",
                driver.calls
            );
        }
    }

    /// G-130-R3-03 (130-23): a tool-form `ui_open` calls `open` once, and its
    /// observation is exactly what it was before the widget form existed.
    #[tokio::test]
    async fn visual_exec_tool_open_unchanged() {
        let scenario = synthetic_visual(
            json!({ "type": "ui_open", "tool": "show_shortlist", "arguments": {}, "ready": "list" }),
            json!({}),
        );
        let mut driver = ScriptedDriver::default();
        let result = run_reported(scenario, &mut driver).await;
        let opened = step(&result, "open");
        assert_eq!(opened.status, Some(StepStatus::Pass), "{:?}", opened.error);
        assert_eq!(
            opened.response,
            Some(json!({ "tool": "show_shortlist", "rendered": true }))
        );
        assert_eq!(
            driver
                .calls
                .iter()
                .filter(|c| c.as_str() == "open:show_shortlist")
                .count(),
            1,
            "{:?}",
            driver.calls
        );
        assert!(driver.synthetic_opens.is_empty());
    }

    /// G-130-R3-03 (130-29): the open the executor hands the driver is the
    /// one `TestScenario::synthetic_opens` builds for the same step (one
    /// conversion, shared with `cargo pmcp preview --scenarios`), for a URI
    /// result, a malformed result and a path-form widget.
    #[tokio::test]
    async fn visual_exec_synthetic_open_uses_shared_conversion() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("card.html");
        std::fs::write(&file, "<main data-testid=\"list\"></main>").expect("write card");
        let opens = [
            json!({ "type": "ui_open", "widget": "ui://app/cards", "arguments": { "q": 1 },
                    "result": { "structuredContent": { "n": 1 }, "isError": true }, "ready": "list" }),
            json!({ "type": "ui_open", "widget": "ui://app/cards",
                    "malformed_result": { "structuredContent": "oops" }, "ready": "list" }),
            json!({ "type": "ui_open", "widget": file.display().to_string(), "loading": true,
                    "ready": "list" }),
        ];
        for open in opens {
            let scenario = synthetic_visual(open.clone(), json!({}));
            scenario.validate().expect("a valid widget form");
            let shared = scenario.synthetic_opens().expect("the shared conversion");
            assert_eq!(shared.len(), 1, "{open}");
            let mut driver = ScriptedDriver::default();
            let result = run_reported(scenario, &mut driver).await;
            let opened = step(&result, "open");
            assert_eq!(opened.status, Some(StepStatus::Pass), "{:?}", opened.error);
            assert_eq!(driver.synthetic_opens.len(), 1, "{open}");
            assert_eq!(
                driver.synthetic_opens[0].host_spec(),
                shared[0].1.host_spec(),
                "the executor and preview build the same spec: {open}"
            );
        }
    }

    /// G-130-R3-03 (130-24): a path-form widget reaches `open_synthetic` as
    /// the file's HTML, the observation names the path, and an unreadable
    /// file fails the step with a message naming it.
    #[tokio::test]
    async fn visual_exec_synthetic_open_reads_html_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("card.html");
        std::fs::write(&file, "<main data-testid=\"list\"></main>").expect("write card");
        let path = file.display().to_string();
        let scenario = synthetic_visual(
            json!({ "type": "ui_open", "widget": path, "loading": true, "ready": "list" }),
            json!({}),
        );
        scenario.validate().expect("a valid path form");
        let mut driver = ScriptedDriver::default();
        let result = run_reported(scenario, &mut driver).await;
        let opened = step(&result, "open");
        assert_eq!(opened.status, Some(StepStatus::Pass), "{:?}", opened.error);
        assert_eq!(
            opened.response,
            Some(json!({ "widget": path, "rendered": true, "delivered": "loading" }))
        );
        assert_eq!(
            driver.synthetic_opens,
            vec![SyntheticOpen {
                source: WidgetSource::Html("<main data-testid=\"list\"></main>".into()),
                arguments: Value::Null,
                delivery: SyntheticDelivery::Loading,
            }]
        );

        let gone = dir.path().join("gone.html").display().to_string();
        let scenario = synthetic_visual(
            json!({ "type": "ui_open", "widget": gone, "loading": true, "ready": "list" }),
            json!({}),
        );
        let mut driver = ScriptedDriver::default();
        let result = run_reported(scenario, &mut driver).await;
        let opened = step(&result, "open");
        assert_eq!(opened.status, Some(StepStatus::Fail), "{:?}", opened.error);
        let error = opened.error.clone().unwrap_or_default();
        assert!(error.contains("cannot read widget file"), "{error}");
        assert!(error.contains(&gone), "{error}");
        assert!(driver.synthetic_opens.is_empty());
    }

    #[tokio::test]
    async fn visual_exec_w6_w8_scripted_driver() {
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(w6_w8(), &mut driver).await;
        for s in &result.step_results {
            assert!(
                matches!(s.status, Some(StepStatus::Pass | StepStatus::RealHostOnly)),
                "{} was {:?}: {:?} {:?}",
                s.step_name,
                s.status,
                s.error,
                s.assertion_results
            );
        }
        let report = report(vec![result]);
        assert_eq!(report.totals.pass, 11);
        assert_eq!(report.totals.real_host_only, 4);
        assert_eq!(report.totals.executed, 11);
        assert_eq!(report.totals.fail, 0);
        assert_eq!(report.exit_code, 0);
        assert_eq!(report.schema_version, "1");
        assert!(report.scenarios[0].success);
        assert_eq!(
            driver.host_calls,
            vec![("save_episode".to_string(), json!({"id": "ep-2"}))]
        );
    }

    /// W6-W8 with a 320 px viewport, the dark theme and right-to-left text.
    fn w6_w8_with_environment() -> TestScenario {
        let mut scenario = w6_w8();
        scenario.viewport = Some(crate::scenario::Viewport {
            width: 320,
            height: None,
        });
        scenario.theme = Some(crate::scenario::Theme::Dark);
        scenario.dir = Some(crate::scenario::TextDirection::Rtl);
        scenario
    }

    /// G-130-R3-01/02 (130-25): a scenario's environment is applied exactly
    /// once, before the first step's first driver call, and the steps then
    /// run as they would without it.
    #[tokio::test]
    async fn visual_exec_environment_applied_once_before_first_step() {
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(w6_w8_with_environment(), &mut driver).await;
        assert_eq!(
            driver.environments,
            vec![(
                0,
                HostEnvironment {
                    width: Some(320),
                    height: None,
                    theme: Some(crate::scenario::Theme::Dark),
                    dir: Some(crate::scenario::TextDirection::Rtl),
                }
            )]
        );
        assert_eq!(driver.calls[0], "set_environment");
        assert!(
            driver.calls[1].starts_with("open:"),
            "the first step opens next: {:?}",
            driver.calls
        );
        let report = report(vec![result]);
        assert_eq!(report.totals.pass, 11);
        assert_eq!(report.totals.real_host_only, 4);
        assert_eq!(report.exit_code, 0);
    }

    /// G-130-R3-01/02 (130-25): W6-W8 sets no environment and its results are
    /// those of `visual_exec_w6_w8_scripted_driver`.
    #[tokio::test]
    async fn visual_exec_default_scenario_sets_no_environment() {
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(w6_w8(), &mut driver).await;
        assert!(driver.environments.is_empty(), "{:?}", driver.environments);
        assert!(!driver.calls.iter().any(|c| c == "set_environment"));
        let report = report(vec![result]);
        assert_eq!(report.totals.pass, 11);
        assert_eq!(report.totals.real_host_only, 4);
        assert_eq!(report.totals.executed, 11);
        assert_eq!(report.exit_code, 0);
    }

    /// G-130-R3-01/02 (130-25): when the environment cannot be applied the
    /// scenario is refused before any step runs, naming the environment.
    #[tokio::test]
    async fn visual_exec_environment_failure_refuses_scenario() {
        let mut driver = ScriptedDriver::w6_w8();
        driver.environment_fails = true;
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false).with_ui_driver(&mut driver);
        let err = executor
            .execute_reported(w6_w8_with_environment())
            .await
            .expect_err("the scenario is refused");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("the host environment could not be applied"),
            "{msg}"
        );
        assert!(msg.contains("did not apply width"), "{msg}");
        drop(executor);
        assert_eq!(driver.calls, vec!["set_environment".to_string()]);
    }

    #[tokio::test]
    async fn visual_exec_model_turn_is_simulated() {
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(w6_w8(), &mut driver).await;
        let turn = step(&result, "W8.0 say save the second one");
        let response = turn.response.as_ref().expect("model_turn response");
        assert_eq!(response["simulated"], json!(true));
        assert_eq!(response["reply"], Value::Null);
        assert_eq!(response["said"], json!("save the second one"));
        assert_eq!(response["tool_calls"][0]["arguments"]["id"], json!("ep-2"));
        assert_eq!(response["tool_calls"][0]["origin"], json!("host"));
    }

    #[tokio::test]
    async fn visual_exec_judge_never_passes() {
        let scenario = w6_w8();
        let judges: Vec<String> = scenario
            .steps
            .iter()
            .filter(|s| matches!(s.operation, Operation::Judge { .. }))
            .map(|s| s.name.clone())
            .collect();
        assert_eq!(judges.len(), 4);
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(scenario, &mut driver).await;
        for name in &judges {
            let judged = step(&result, name);
            assert_eq!(judged.status, Some(StepStatus::RealHostOnly), "{name}");
            assert!(judged.response.is_none(), "{name} must not run");
        }
    }

    #[tokio::test]
    async fn visual_exec_legacy_execute_with_driver() {
        let mut driver = ScriptedDriver::w6_w8();
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false).with_ui_driver(&mut driver);
        let result = executor.execute(w6_w8()).await.expect("execute");
        assert!(result.success, "{:?}", result.error);
        assert_eq!(
            result.step_results.len(),
            15,
            "judges are reported, not run"
        );
        let (judged, ran): (Vec<_>, Vec<_>) = result
            .step_results
            .iter()
            .partition(|s| s.status == Some(StepStatus::RealHostOnly));
        assert_eq!(judged.len(), 4, "every judge is real_host_only");
        assert!(judged.iter().all(|s| s.response.is_none()));
        assert_eq!(ran.len(), 11);
        assert!(ran.iter().all(|s| s.status.is_none()));
        assert_eq!(result.steps_completed, 11);
    }

    /// H6: legacy `execute` records a step that only a real host can run as
    /// `real_host_only` (main and cleanup alike) instead of dropping it; the
    /// step never fails the scenario and is not counted as completed
    #[tokio::test]
    async fn legacy_execute_reports_host_only_step() {
        let mut b = wait_step("b");
        b["hosts"] = json!(["chatgpt"]);
        let mut tidy = wait_step("tidy");
        tidy["hosts"] = json!(["claude"]);
        let scenario: TestScenario = serde_json::from_value(json!({
            "name": "legacy host-only",
            "steps": [wait_step("a"), b, wait_step("c")],
            "cleanup": [tidy],
        }))
        .unwrap();
        assert!(!scenario.requires_ui());
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false);
        let result = executor.execute(scenario).await.expect("execute");
        assert_eq!(
            statuses(&result),
            vec![
                ("a".to_string(), None),
                ("b".to_string(), Some(StepStatus::RealHostOnly)),
                ("c".to_string(), None),
                ("tidy".to_string(), Some(StepStatus::RealHostOnly)),
            ]
        );
        for name in ["b", "tidy"] {
            assert!(
                step(&result, name).response.is_none(),
                "{name} must not run"
            );
        }
        for name in ["a", "c"] {
            assert!(step(&result, name).success, "{name}");
        }
        assert!(result.success, "{:?}", result.error);
        assert!(result.error.is_none());
        assert_eq!(result.steps_completed, 2);
        assert_eq!(result.steps_total, 4);
    }

    /// A scenario from `steps` (main) plus optional `setup` and `cleanup`.
    fn legacy_scenario(setup: Value, steps: Value, cleanup: Value) -> TestScenario {
        serde_json::from_value(json!({
            "name": "s",
            "setup": setup,
            "steps": steps,
            "cleanup": cleanup,
        }))
        .unwrap()
    }

    fn on_hosts(name: &str, hosts: Value) -> Value {
        let mut step = wait_step(name);
        step["hosts"] = hosts;
        step
    }

    /// Review-2 WR-02 (130-21): a scenario whose every main step needs a real
    /// host runs no main step on preview; one preview-runnable main step (an
    /// empty `hosts` included) is enough, and setup or cleanup never count.
    #[test]
    fn legacy_no_main_step_on_preview_detected() {
        let judge = json!({ "name": "ask", "operation": { "type": "judge", "question": "ok?" } });
        let chatgpt = || on_hosts("c", json!(["chatgpt"]));
        let cases = [
            (
                "every main step on chatgpt",
                json!([chatgpt(), on_hosts("d", json!(["claude"]))]),
                json!([]),
                true,
            ),
            (
                "only judge main steps",
                json!([judge.clone(), judge.clone()]),
                json!([]),
                true,
            ),
            (
                "one main step on preview",
                json!([chatgpt(), on_hosts("p", json!(["preview"]))]),
                json!([]),
                false,
            ),
            (
                "hosts: [] runs everywhere",
                json!([on_hosts("e", json!([]))]),
                json!([]),
                false,
            ),
            ("no hosts at all", json!([wait_step("w")]), json!([]), false),
            (
                "only cleanup is host-only",
                json!([wait_step("w")]),
                json!([chatgpt()]),
                false,
            ),
        ];
        for (case, steps, cleanup, expected) in cases {
            let scenario = legacy_scenario(json!([]), steps, cleanup);
            assert_eq!(runs_no_main_step(&scenario), expected, "{case}");
        }
        let setup_only = legacy_scenario(json!([chatgpt()]), json!([wait_step("w")]), json!([]));
        assert!(
            !runs_no_main_step(&setup_only),
            "a host-only setup step leaves the main step runnable"
        );
    }

    /// Review-2 WR-02 (130-21): the nothing-ran error names the scenario and
    /// the host-only count, and is a `std::error::Error`.
    #[test]
    fn legacy_nothing_ran_names_scenario() {
        let e = NothingRan {
            scenario: "s".to_string(),
            host_only: 2,
        };
        assert_eq!(
            e.to_string(),
            "nothing ran: no main step of scenario 's' runs on preview (2 step(s) need a real host)"
        );
        let err: anyhow::Error = e.clone().into();
        assert_eq!(err.downcast_ref::<NothingRan>(), Some(&e));
        let as_error: &dyn std::error::Error = &e;
        assert!(as_error.source().is_none());
    }

    #[tokio::test]
    async fn visual_exec_syntax_error_is_selector_error() {
        let mut driver = ScriptedDriver::w6_w8();
        driver
            .count_errors
            .insert(w_css("save-toggle", 1), SelectorErrorKind::Syntax);
        let result = run_reported(w6_w8(), &mut driver).await;
        let tap = step(&result, "W6.1 tap save on the first card");
        assert_eq!(tap.status, Some(StepStatus::SelectorError));
        let error = tap.error.as_deref().unwrap_or_default();
        assert!(error.contains("selector `toggle`"), "{error}");
        assert!(error.contains("is not valid CSS"), "{error}");
    }

    #[tokio::test]
    async fn visual_exec_unresolved_placeholder_is_selector_error() {
        let scenario = visual(json!([
            { "name": "tap without n", "operation": { "type": "ui_tap", "target": "toggle" } }
        ]));
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(scenario.clone(), &mut driver).await;
        let tap = step(&result, "tap without n");
        assert_eq!(tap.status, Some(StepStatus::SelectorError));
        assert!(tap
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("unfilled placeholder"));
        assert!(
            !driver.calls.iter().any(|c| c.contains("{n}")),
            "an unresolved selector never reaches the driver: {:?}",
            driver.calls
        );
        let kind = resolve_selector(&scenario.selectors, "toggle", &BTreeMap::new())
            .unwrap_err()
            .kind;
        assert_eq!(kind, SelectorErrorKind::Unresolved);
    }

    #[tokio::test]
    async fn visual_exec_ready_checked_after_open() {
        let mut driver = ScriptedDriver::w6_w8();
        driver.open_error = Some(SelectorErrorKind::Ambiguous(2));
        let result = run_reported(w6_w8(), &mut driver).await;
        let open = step(&result, "Show the shortlist");
        assert_eq!(open.status, Some(StepStatus::SelectorError));
        let error = open.error.as_deref().unwrap_or_default();
        assert_eq!(
            error,
            format!("selector `shortlist` = {SHORTLIST} matched 2 elements, expected exactly 1")
        );
        assert_eq!(
            driver.calls.first().map(String::as_str),
            Some("open:show_shortlist")
        );
    }

    // -----------------------------------------------------------------------
    // Phase 130-03 Task 2: cascade, evidence and the run directory layout
    // -----------------------------------------------------------------------

    use crate::visual_core::ArtifactPolicy;

    const W_SLUG: &str = "01-shortlist-save-flows-w6-w7-w8";

    /// Run `execute_reported` with evidence capture configured
    async fn run_with_artifacts(
        scenario: TestScenario,
        driver: &mut ScriptedDriver,
        policy: ArtifactPolicy,
        run_dir: &Path,
        ordinal: usize,
    ) -> (ScenarioResult, Vec<String>) {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false)
            .with_ui_driver(driver)
            .with_artifacts(policy, run_dir.to_path_buf(), ordinal);
        let result = executor
            .execute_reported(scenario)
            .await
            .expect("execute_reported");
        (result, executor.take_warnings())
    }

    /// A server-free JSON step whose `equals` assertion passes or fails
    fn set_var_step(name: &str, pass: bool) -> Value {
        json!({
            "name": name,
            "operation": { "type": "set_variable", "name": "v", "value": 1 },
            "assertions": [{ "type": "equals", "path": "variable_set", "value": if pass { "v" } else { "nope" } }],
        })
    }

    fn wait_step(name: &str) -> Value {
        json!({ "name": name, "operation": { "type": "wait", "seconds": 0.0 } })
    }

    fn statuses(result: &ScenarioResult) -> Vec<(String, Option<StepStatus>)> {
        result
            .step_results
            .iter()
            .map(|s| (s.step_name.clone(), s.status))
            .collect()
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The W6-W8 world with W6.2's toggle never passing through `saving`
    fn w6_w8_failing_states() -> ScriptedDriver {
        let mut driver = ScriptedDriver::w6_w8();
        driver.states.insert(
            w_css("save-toggle", 1),
            vec![json!("unsaved"), json!("saved")],
        );
        driver
    }

    #[tokio::test]
    async fn visual_exec_selector_miss_blocks_rest_exit_2() {
        let mut driver = ScriptedDriver::w6_w8();
        let toggle = w_css("save-toggle", 1);
        driver.counts.insert(toggle.clone(), 0);
        let result = run_reported(w6_w8(), &mut driver).await;
        let tap = step(&result, "W6.1 tap save on the first card");
        assert_eq!(tap.status, Some(StepStatus::SelectorError));
        assert!(tap
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("matched 0 elements, expected exactly 1"));
        assert_eq!(
            step(&result, "W6.2 toggle states").status,
            Some(StepStatus::Blocked)
        );
        assert_eq!(
            step(&result, "W6.3b confirmation prompt").status,
            Some(StepStatus::RealHostOnly)
        );
        assert_eq!(
            step(&result, "W8.3 second card shows saved after redraw").status,
            Some(StepStatus::Blocked)
        );
        assert_eq!(
            driver.calls.last(),
            Some(&format!("count:{toggle}")),
            "nothing runs after the selector error: {:?}",
            driver.calls
        );
        let report = report(vec![result]);
        assert_eq!(report.totals.pass, 2);
        assert_eq!(report.totals.selector_error, 1);
        assert_eq!(report.totals.blocked, 8);
        assert_eq!(report.totals.real_host_only, 4);
        assert_eq!(report.totals.executed, 3);
        assert_eq!(report.exit_code, 2);
        assert!(!report.scenarios[0].success);
    }

    #[tokio::test]
    async fn visual_exec_overbroad_selector_message() {
        let mut driver = ScriptedDriver::w6_w8();
        driver.counts.insert(w_css("save-toggle", 1), 3);
        let result = run_reported(w6_w8(), &mut driver).await;
        let tap = step(&result, "W6.1 tap save on the first card");
        assert_eq!(tap.status, Some(StepStatus::SelectorError));
        let error = tap.error.as_deref().unwrap_or_default();
        assert!(
            error.contains("matched 3 elements, expected exactly 1"),
            "{error}"
        );
        assert!(!driver.calls.iter().any(|c| c.starts_with("tap:")));
    }

    #[tokio::test]
    async fn visual_exec_failed_assertion_blocks_rest_exit_1() {
        let mut driver = w6_w8_failing_states();
        let result = run_reported(w6_w8(), &mut driver).await;
        assert_eq!(
            step(&result, "W6.2 toggle states").status,
            Some(StepStatus::Fail)
        );
        assert_eq!(
            step(&result, "W6.3a the write is made by the widget").status,
            Some(StepStatus::Blocked)
        );
        let report = report(vec![result]);
        assert_eq!(report.totals.fail, 1);
        assert_eq!(report.totals.selector_error, 0);
        assert_eq!(report.totals.blocked, 7);
        assert_eq!(report.exit_code, 1);
    }

    #[tokio::test]
    async fn visual_exec_cleanup_runs_after_failure() {
        let mut scenario = w6_w8();
        scenario.cleanup = serde_json::from_value(json!([
            { "name": "read the title again", "operation": { "type": "ui_observe_text", "target": "title", "with": { "n": 1 } } },
            { "name": "ask a human", "operation": { "type": "judge", "question": "ok?" } },
        ]))
        .unwrap();
        let mut driver = w6_w8_failing_states();
        let result = run_reported(scenario, &mut driver).await;
        let tidy = step(&result, "read the title again");
        assert_eq!(tidy.status, Some(StepStatus::Pass));
        assert_eq!(tidy.response.as_ref().unwrap()["text"], json!("Ep 1"));
        assert_eq!(
            step(&result, "ask a human").status,
            Some(StepStatus::RealHostOnly)
        );
    }

    #[tokio::test]
    async fn visual_exec_artifacts_on_failure_only() {
        let passing_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        let (result, warnings) = run_with_artifacts(
            w6_w8(),
            &mut driver,
            ArtifactPolicy::OnFailure,
            passing_dir.path(),
            1,
        )
        .await;
        assert!(result.success);
        assert!(entries(passing_dir.path()).is_empty(), "no step directory");
        assert!(result.step_results.iter().all(|s| s.artifacts.is_empty()));
        assert!(driver.captures.is_empty());
        assert!(warnings.is_empty(), "{warnings:?}");

        let failing_dir = tempfile::tempdir().unwrap();
        let mut driver = w6_w8_failing_states();
        let (result, _) = run_with_artifacts(
            w6_w8(),
            &mut driver,
            ArtifactPolicy::OnFailure,
            failing_dir.path(),
            1,
        )
        .await;
        assert_eq!(entries(failing_dir.path()), vec![W_SLUG.to_string()]);
        let scenario_dir = failing_dir.path().join(W_SLUG);
        assert_eq!(
            entries(&scenario_dir),
            vec!["04-w6-2-toggle-states".to_string()]
        );
        let failed = step(&result, "W6.2 toggle states");
        let expected: Vec<String> = ["widget.png", "widget.html", "bridge.json", "states.json"]
            .iter()
            .map(|f| format!("{W_SLUG}/04-w6-2-toggle-states/{f}"))
            .collect();
        assert_eq!(failed.artifacts, expected);
        for rel in &failed.artifacts {
            assert!(failing_dir.path().join(rel).is_file(), "{rel}");
        }
        let states =
            std::fs::read_to_string(scenario_dir.join("04-w6-2-toggle-states/states.json"))
                .unwrap();
        assert!(
            states.contains("save-toggle"),
            "target css passed: {states}"
        );
    }

    #[tokio::test]
    async fn visual_exec_artifacts_always() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        let (result, _) = run_with_artifacts(
            w6_w8(),
            &mut driver,
            ArtifactPolicy::Always,
            run_dir.path(),
            1,
        )
        .await;
        assert!(result.success);
        assert_eq!(entries(&run_dir.path().join(W_SLUG)).len(), 11);
        for s in &result.step_results {
            match s.status {
                Some(StepStatus::Pass) => assert_eq!(s.artifacts.len(), 4, "{}", s.step_name),
                _ => assert!(s.artifacts.is_empty(), "{}", s.step_name),
            }
        }
    }

    #[tokio::test]
    async fn visual_exec_json_step_after_open_gets_evidence() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        let scenario = visual(json!([set_var_step("check", false)]));
        let (result, warnings) = run_with_artifacts(
            scenario,
            &mut driver,
            ArtifactPolicy::OnFailure,
            run_dir.path(),
            1,
        )
        .await;
        let check = step(&result, "check");
        assert_eq!(check.status, Some(StepStatus::Fail));
        assert_eq!(check.artifacts.len(), 4);
        assert!(run_dir.path().join("01-small-visual/02-check").is_dir());
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[tokio::test]
    async fn visual_exec_json_step_before_open_warns_no_frame() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        let scenario: TestScenario = serde_json::from_value(json!({
            "name": "early",
            "selectors": { "shortlist": SHORTLIST },
            "steps": [
                set_var_step("check", false),
                { "name": "open", "operation": { "type": "ui_open", "tool": "show_shortlist", "ready": "shortlist" } },
            ],
        }))
        .unwrap();
        let (result, warnings) = run_with_artifacts(
            scenario,
            &mut driver,
            ArtifactPolicy::OnFailure,
            run_dir.path(),
            1,
        )
        .await;
        assert_eq!(step(&result, "check").status, Some(StepStatus::Fail));
        assert!(step(&result, "check").artifacts.is_empty());
        assert_eq!(step(&result, "open").status, Some(StepStatus::Blocked));
        assert!(entries(run_dir.path()).is_empty(), "no evidence directory");
        assert!(!driver.calls.iter().any(|c| c == "capture"));
        assert_eq!(
            warnings,
            vec![
                "step 'check' failed before any widget frame existed; evidence is limited to \
                 the report"
                    .to_string()
            ]
        );
    }

    #[tokio::test]
    async fn visual_exec_same_slug_scenarios_get_distinct_dirs() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        for (ordinal, name) in [(1, "Save flow"), (2, "save-flow!")] {
            let mut scenario = visual(json!([set_var_step("check", false)]));
            scenario.name = name.to_string();
            run_with_artifacts(
                scenario,
                &mut driver,
                ArtifactPolicy::OnFailure,
                run_dir.path(),
                ordinal,
            )
            .await;
        }
        assert_eq!(
            entries(run_dir.path()),
            vec!["01-save-flow".to_string(), "02-save-flow".to_string()]
        );
        for dir in ["01-save-flow", "02-save-flow"] {
            assert_eq!(entries(&run_dir.path().join(dir).join("02-check")).len(), 4);
        }
    }

    /// A legacy scenario (no UI op) built only from server-free steps
    fn legacy(stop_on_failure: bool, steps: Value) -> TestScenario {
        let scenario: TestScenario = serde_json::from_value(json!({
            "name": "legacy",
            "stop_on_failure": stop_on_failure,
            "steps": steps,
            "cleanup": [wait_step("tidy")],
        }))
        .unwrap();
        assert!(!scenario.requires_ui());
        scenario
    }

    /// `execute_reported` and legacy `execute` run exactly the same steps
    async fn reported_and_legacy(scenario: TestScenario) -> (ScenarioResult, Vec<String>) {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false);
        let reported = executor.execute_reported(scenario.clone()).await.unwrap();
        let legacy_ran: Vec<String> = executor
            .execute(scenario)
            .await
            .unwrap()
            .step_results
            .into_iter()
            .map(|s| s.step_name)
            .collect();
        let reported_ran: Vec<String> = reported
            .step_results
            .iter()
            .filter(|s| s.status.is_some_and(StepStatus::is_executed))
            .map(|s| s.step_name.clone())
            .collect();
        assert_eq!(reported_ran, legacy_ran, "both paths run the same steps");
        (reported, legacy_ran)
    }

    #[tokio::test]
    async fn visual_exec_legacy_stop_on_failure_false_runs_on() {
        let scenario = legacy(
            false,
            json!([
                set_var_step("a", false),
                wait_step("b"),
                set_var_step("c", true)
            ]),
        );
        let (reported, ran) = reported_and_legacy(scenario).await;
        assert_eq!(ran, vec!["a", "b", "c", "tidy"]);
        assert_eq!(
            statuses(&reported),
            vec![
                ("a".to_string(), Some(StepStatus::Fail)),
                ("b".to_string(), Some(StepStatus::Pass)),
                ("c".to_string(), Some(StepStatus::Pass)),
                ("tidy".to_string(), Some(StepStatus::Pass)),
            ]
        );
    }

    #[tokio::test]
    async fn visual_exec_legacy_continue_on_failure_runs_on() {
        let mut first = set_var_step("a", false);
        first["continue_on_failure"] = json!(true);
        let scenario = legacy(
            true,
            json!([first, set_var_step("b", false), wait_step("c")]),
        );
        let (reported, ran) = reported_and_legacy(scenario).await;
        assert_eq!(ran, vec!["a", "b", "tidy"]);
        assert_eq!(
            statuses(&reported),
            vec![
                ("a".to_string(), Some(StepStatus::Fail)),
                ("b".to_string(), Some(StepStatus::Fail)),
                ("c".to_string(), Some(StepStatus::Blocked)),
                ("tidy".to_string(), Some(StepStatus::Pass)),
            ]
        );
    }

    #[tokio::test]
    async fn visual_exec_legacy_default_halts_and_blocks() {
        let scenario = legacy(
            true,
            json!([
                set_var_step("a", false),
                wait_step("b"),
                set_var_step("c", true)
            ]),
        );
        let (reported, ran) = reported_and_legacy(scenario).await;
        assert_eq!(ran, vec!["a", "tidy"]);
        assert_eq!(
            statuses(&reported),
            vec![
                ("a".to_string(), Some(StepStatus::Fail)),
                ("b".to_string(), Some(StepStatus::Blocked)),
                ("c".to_string(), Some(StepStatus::Blocked)),
                ("tidy".to_string(), Some(StepStatus::Pass)),
            ]
        );
        assert_eq!(reported.error.as_deref(), Some("Step 'a' failed"));
    }

    #[tokio::test]
    async fn visual_exec_blocked_step_skips_interpolation() {
        let scenario = visual(json!([
            set_var_step("fails", false),
            { "name": "later", "operation": { "type": "tool_call", "tool": "t", "arguments": { "x": "${never_stored.x}" } } },
        ]));
        let mut driver = ScriptedDriver::w6_w8();
        let result = run_reported(scenario, &mut driver).await;
        let later = step(&result, "later");
        assert_eq!(later.status, Some(StepStatus::Blocked));
        assert!(later.error.is_none(), "{:?}", later.error);
        assert!(later.response.is_none());
    }

    #[tokio::test]
    async fn visual_exec_capture_error_keeps_status() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = w6_w8_failing_states();
        driver.capture_fails = true;
        let (result, _) = run_with_artifacts(
            w6_w8(),
            &mut driver,
            ArtifactPolicy::OnFailure,
            run_dir.path(),
            1,
        )
        .await;
        let failed = step(&result, "W6.2 toggle states");
        assert_eq!(failed.status, Some(StepStatus::Fail));
        assert!(failed.artifacts.is_empty());
        assert!(failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("evidence capture failed"));
    }

    // -----------------------------------------------------------------------
    // Phase 130-17 Task 2: the failure printer truncates on a char boundary
    // -----------------------------------------------------------------------

    /// WR-06: a multibyte character straddling byte 100 must not panic
    #[test]
    fn format_value_compact_multibyte_at_byte_100() {
        let s = format!("{}é{}", "a".repeat(99), "b".repeat(10));
        assert_eq!((s.len(), s.chars().count()), (111, 110));
        let out = format_value_compact(&Value::String(s));
        assert_eq!(out, format!("\"{}é...\" (110 chars)", "a".repeat(99)));
    }

    // -----------------------------------------------------------------------
    // Phase 130-27: the ui_layout step (G-130-R3-04)
    // -----------------------------------------------------------------------

    /// One `root_overflow` finding at a 600 px frame
    fn one_overflow_finding() -> Value {
        json!({
            "width": 600, "height": 400, "count": 1, "truncated": false,
            "findings": [{
                "check": "root_overflow", "element": "div[data-testid=\"wide\"]",
                "detail": "reaches 916 px across a 600 px box", "measured": 916, "limit": 600
            }]
        })
    }

    /// A visual scenario: open, a `ui_layout` step `check layout` with
    /// `layout` merged into its operation, then a text read `after`
    fn layout_visual(layout: Value) -> TestScenario {
        let mut op = json!({ "type": "ui_layout", "checks": [{ "check": "root_overflow" }] });
        if let (Some(op), Some(extra)) = (op.as_object_mut(), layout.as_object()) {
            op.extend(extra.clone());
        }
        visual(json!([
            { "name": "check layout", "operation": op },
            { "name": "after", "operation": { "type": "ui_observe_text", "target": "toggle", "with": { "n": 1 } } },
        ]))
    }

    /// Run `scenario` through `execute_reported`, strict or not, and return
    /// the result and the run warnings
    async fn run_layout(
        scenario: TestScenario,
        driver: &mut ScriptedDriver,
        strict: bool,
    ) -> (ScenarioResult, Vec<String>) {
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false)
            .with_ui_driver(driver)
            .with_strict(strict);
        let result = executor
            .execute_reported(scenario)
            .await
            .expect("execute_reported");
        (result, executor.take_warnings())
    }

    /// G-130-R3-04 (130-27): without strict mode a layout step with a
    /// finding passes, reports it, and adds one run warning naming the step
    /// and the check.
    #[tokio::test]
    async fn visual_exec_layout_non_strict_passes_with_warning() {
        let mut driver = ScriptedDriver::w6_w8();
        driver.layout_result = Some(one_overflow_finding());
        let (result, warnings) = run_layout(layout_visual(json!({})), &mut driver, false).await;
        let layout = step(&result, "check layout");
        assert_eq!(layout.status, Some(StepStatus::Pass));
        let response = layout.response.as_ref().expect("an observation");
        assert_eq!(response["count"], 1);
        assert_eq!(response["findings"][0]["check"], "root_overflow");
        assert_eq!(step(&result, "after").status, Some(StepStatus::Pass));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("check layout"), "{warnings:?}");
        assert!(warnings[0].contains("root_overflow"), "{warnings:?}");
        assert_eq!(report(vec![result]).exit_code, 0);
        let (scope, spec) = &driver.layouts[0];
        assert_eq!(scope, &None);
        assert_eq!(spec.checks, vec![json!({ "check": "root_overflow" })]);
    }

    /// G-130-R3-04 (130-27): with `with_strict(true)` the same finding fails
    /// the step with a `layout findings (--strict)` assertion, blocks the
    /// rest (D-13) and the run exits 1.
    #[tokio::test]
    async fn visual_exec_layout_strict_fails_and_blocks() {
        let mut driver = ScriptedDriver::w6_w8();
        driver.layout_result = Some(one_overflow_finding());
        let (result, warnings) = run_layout(layout_visual(json!({})), &mut driver, true).await;
        let layout = step(&result, "check layout");
        assert_eq!(layout.status, Some(StepStatus::Fail));
        let failed: Vec<&AssertionResult> = layout
            .assertion_results
            .iter()
            .filter(|a| !a.passed)
            .collect();
        assert_eq!(failed.len(), 1, "{:?}", layout.assertion_results);
        assert_eq!(failed[0].assertion, "layout findings (--strict)");
        assert_eq!(failed[0].actual_value, Some(json!(1)));
        let message = failed[0].message.clone().unwrap_or_default();
        assert!(message.contains("root_overflow"), "{message}");
        assert_eq!(step(&result, "after").status, Some(StepStatus::Blocked));
        assert!(
            warnings.is_empty(),
            "strict mode warns nothing: {warnings:?}"
        );
        let report = report(vec![result]);
        assert_eq!(report.totals.fail, 1);
        assert_eq!(report.exit_code, 1);
    }

    /// G-130-R3-04 (130-27): a clean layout step passes in strict mode and
    /// warns nothing.
    #[tokio::test]
    async fn visual_exec_layout_clean_passes_in_strict() {
        let mut driver = ScriptedDriver::w6_w8();
        let (result, warnings) = run_layout(layout_visual(json!({})), &mut driver, true).await;
        let layout = step(&result, "check layout");
        assert_eq!(layout.status, Some(StepStatus::Pass));
        assert!(layout.assertion_results.is_empty());
        assert_eq!(layout.response.as_ref().unwrap()["count"], 0);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(step(&result, "after").status, Some(StepStatus::Pass));
        assert_eq!(report(vec![result]).exit_code, 0);
    }

    /// G-130-R3-04 (130-27): a clamp target that matches nothing is a
    /// `selector_error` (not_found); one that matches several is allowed and
    /// reaches the driver as its CSS, with the step's `with`.
    #[tokio::test]
    async fn visual_exec_layout_clamp_target_must_match() {
        let title = format!("{CARD} [data-testid=\"card-title\"]");
        let clamp = || {
            let mut scenario = layout_visual(json!({
                "with": { "n": 2 },
                "checks": [{ "check": "clamp", "target": "title", "max_lines": 2 }],
            }));
            scenario.selectors.insert("title".into(), title.clone());
            scenario
        };
        let css = w_css("card-title", 2);

        let mut driver = ScriptedDriver::w6_w8();
        driver.counts.insert(css.clone(), 0);
        let scenario = clamp();
        let (result, _) = run_layout(scenario, &mut driver, false).await;
        let layout = step(&result, "check layout");
        assert_eq!(layout.status, Some(StepStatus::SelectorError));
        let error = layout.error.clone().unwrap_or_default();
        assert!(error.contains("title"), "{error}");
        assert!(error.contains("matched 0 elements"), "{error}");
        assert!(driver.layouts.is_empty(), "the checks never ran");
        assert_eq!(report(vec![result]).exit_code, 2);

        let mut driver = ScriptedDriver::w6_w8();
        driver.counts.insert(css.clone(), 3);
        let scenario = clamp();
        let (result, _) = run_layout(scenario, &mut driver, false).await;
        assert_eq!(step(&result, "check layout").status, Some(StepStatus::Pass));
        let (scope, spec) = &driver.layouts[0];
        assert_eq!(scope, &None);
        assert_eq!(
            spec.checks,
            vec![json!({ "check": "clamp", "css": css, "max_lines": 2 })]
        );
    }

    /// G-130-R3-04 (130-27): a step target must match exactly once.
    #[tokio::test]
    async fn visual_exec_layout_step_target_exactly_one() {
        let css = w_css("", 1);
        let mut driver = ScriptedDriver::w6_w8();
        driver.counts.insert(css.clone(), 2);
        let mut scenario = layout_visual(json!({ "target": "card", "with": { "n": 1 } }));
        scenario.selectors.insert("card".into(), CARD.to_string());
        let (result, _) = run_layout(scenario.clone(), &mut driver, false).await;
        assert_eq!(
            step(&result, "check layout").status,
            Some(StepStatus::SelectorError)
        );
        assert!(driver.layouts.is_empty());

        let mut driver = ScriptedDriver::w6_w8();
        let (result, _) = run_layout(scenario, &mut driver, false).await;
        assert_eq!(step(&result, "check layout").status, Some(StepStatus::Pass));
        assert_eq!(driver.layouts[0].0, Some(css));
    }

    /// The `set_environment` widths and the `layout` calls, in call order
    fn environment_and_layout_calls(driver: &ScriptedDriver) -> Vec<String> {
        let mut envs = driver.environments.iter();
        driver
            .calls
            .iter()
            .filter_map(|call| match call.as_str() {
                "set_environment" => envs
                    .next()
                    .map(|(_, env)| format!("env:{}", json!(env.width))),
                "layout" => Some("layout".to_string()),
                _ => None,
            })
            .collect()
    }

    /// G-130-R3-04 (130-27): a step `viewport` is applied before the checks
    /// and the scenario's own frame size restored after them (or no size
    /// when the scenario sets none).
    #[tokio::test]
    async fn visual_exec_layout_step_viewport_set_and_restored() {
        let mut scenario = layout_visual(json!({ "viewport": { "width": 320 } }));
        scenario.viewport = Some(Viewport {
            width: 700,
            height: None,
        });
        let mut driver = ScriptedDriver::w6_w8();
        let (result, warnings) = run_layout(scenario, &mut driver, false).await;
        assert_eq!(step(&result, "check layout").status, Some(StepStatus::Pass));
        assert_eq!(
            environment_and_layout_calls(&driver),
            vec!["env:700", "env:320", "layout", "env:700"]
        );
        assert!(warnings.is_empty(), "{warnings:?}");

        let scenario = layout_visual(json!({ "viewport": { "width": 320, "height": 640 } }));
        let mut driver = ScriptedDriver::w6_w8();
        let (result, _) = run_layout(scenario, &mut driver, false).await;
        assert_eq!(step(&result, "check layout").status, Some(StepStatus::Pass));
        assert_eq!(
            environment_and_layout_calls(&driver),
            vec!["env:320", "layout", "env:null"]
        );
        let restored = &driver.environments.last().unwrap().1;
        assert_eq!(restored, &HostEnvironment::default());
        assert_eq!(
            driver.environments[0].1,
            HostEnvironment {
                width: Some(320),
                height: Some(640),
                ..HostEnvironment::default()
            }
        );

        let scenario = layout_visual(json!({}));
        let mut driver = ScriptedDriver::w6_w8();
        run_layout(scenario, &mut driver, false).await;
        assert_eq!(environment_and_layout_calls(&driver), vec!["layout"]);
    }

    /// The `set_environment` widths, the `layout` calls and the evidence
    /// `capture` calls, in call order
    fn environment_layout_capture_calls(driver: &ScriptedDriver) -> Vec<String> {
        let mut envs = driver.environments.iter();
        driver
            .calls
            .iter()
            .filter_map(|call| match call.as_str() {
                "set_environment" => envs
                    .next()
                    .map(|(_, env)| format!("env:{}", json!(env.width))),
                "layout" | "capture" => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    /// The calls from the step viewport's `env:320` onward
    fn from_step_viewport(calls: &[String]) -> Vec<String> {
        let start = calls
            .iter()
            .position(|c| c == "env:320")
            .unwrap_or_else(|| panic!("no step viewport in {calls:?}"));
        calls[start..].to_vec()
    }

    /// A layout step at 320 px in a scenario whose own frame is 700 px
    fn layout_at_320_in_700() -> TestScenario {
        let mut scenario = layout_visual(json!({ "viewport": { "width": 320 } }));
        scenario.viewport = Some(Viewport {
            width: 700,
            height: None,
        });
        scenario
    }

    /// G-130-R4-02 (130-32): a layout step's evidence is captured while the
    /// step's own viewport is applied, and the scenario's frame is restored
    /// after the evidence and before the next step.
    #[tokio::test]
    async fn visual_exec_layout_evidence_at_step_viewport() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        let (result, warnings) = run_with_artifacts(
            layout_at_320_in_700(),
            &mut driver,
            ArtifactPolicy::Always,
            run_dir.path(),
            1,
        )
        .await;
        assert_eq!(step(&result, "check layout").status, Some(StepStatus::Pass));
        assert!(warnings.is_empty(), "{warnings:?}");
        let calls = environment_layout_capture_calls(&driver);
        assert_eq!(
            from_step_viewport(&calls)[..4],
            ["env:320", "layout", "capture", "env:700"],
            "{calls:?}"
        );
    }

    /// G-130-R4-02 (130-32): the scenario's frame is restored even when the
    /// step's evidence capture fails; the step status is unchanged and the
    /// capture error is in the step's error text.
    #[tokio::test]
    async fn visual_exec_layout_restores_after_failed_capture() {
        let run_dir = tempfile::tempdir().unwrap();
        let mut driver = ScriptedDriver::w6_w8();
        driver.capture_fails = true;
        let (result, _) = run_with_artifacts(
            layout_at_320_in_700(),
            &mut driver,
            ArtifactPolicy::Always,
            run_dir.path(),
            1,
        )
        .await;
        let layout = step(&result, "check layout");
        assert_eq!(layout.status, Some(StepStatus::Pass));
        let error = layout.error.clone().unwrap_or_default();
        assert!(error.contains("evidence capture failed"), "{error}");
        let calls = environment_layout_capture_calls(&driver);
        let envs: Vec<&String> = calls.iter().filter(|c| c.starts_with("env:")).collect();
        assert_eq!(
            envs.last().map(|s| s.as_str()),
            Some("env:700"),
            "{calls:?}"
        );
        let step_calls = from_step_viewport(&calls);
        assert_eq!(step_calls[..2], ["env:320", "layout"], "{calls:?}");
        assert!(step_calls.contains(&"env:700".to_string()), "{calls:?}");
    }

    /// G-130-R4-02 (130-32): the legacy `execute` path, which captures no
    /// evidence, still restores the scenario's frame after a step viewport.
    #[tokio::test]
    async fn visual_exec_legacy_layout_restores_frame() {
        let mut driver = ScriptedDriver::w6_w8();
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false).with_ui_driver(&mut driver);
        let result = executor
            .execute(layout_at_320_in_700())
            .await
            .expect("execute");
        let warnings = executor.take_warnings();
        assert!(result.success, "{:?}", result.step_results);
        assert!(warnings.is_empty(), "{warnings:?}");
        let calls = environment_layout_capture_calls(&driver);
        assert_eq!(
            from_step_viewport(&calls),
            ["env:320", "layout", "env:700"],
            "{calls:?}"
        );
        assert!(!calls.iter().any(|c| c == "capture"), "{calls:?}");
    }

    /// A layout step at 320 px (`check layout`, with `timeout` seconds when
    /// given) in a 700 px scenario, then a cleanup layout step `measure after`
    /// without a viewport. Cleanup runs after a failure on both routes; D-13
    /// rejects `continue_on_failure` in a visual scenario.
    fn layout_at_320_then_cleanup_layout(timeout: Option<u64>) -> TestScenario {
        let mut scenario = layout_at_320_in_700();
        scenario.steps.truncate(1);
        scenario.steps[0].timeout = timeout;
        scenario.cleanup = vec![serde_json::from_value(json!({
            "name": "measure after",
            "operation": { "type": "ui_layout", "checks": [{ "check": "root_overflow" }] },
        }))
        .expect("cleanup layout step")];
        scenario
    }

    /// The `env:` and `layout` calls (no captures) from the step viewport on
    fn env_and_layout_from_step_viewport(driver: &ScriptedDriver) -> Vec<String> {
        let calls = environment_layout_capture_calls(driver);
        from_step_viewport(&calls)
            .into_iter()
            .filter(|c| c != "capture")
            .collect()
    }

    /// The first failing step (`check layout`) and the cleanup step after it
    /// (`measure after`): the step errored with `needle`, the frame was
    /// restored to 700 px before the next layout call, which then passed.
    fn assert_restored_after_failed_layout(
        driver: &ScriptedDriver,
        failed: &StepResult,
        after: &StepResult,
        needle: &str,
    ) {
        let error = failed.error.clone().unwrap_or_default();
        assert!(error.contains(needle), "{error}");
        assert!(after.success, "{:?}", after.error);
        assert_eq!(
            env_and_layout_from_step_viewport(driver),
            ["env:320", "layout", "env:700", "layout"],
            "{:?}",
            driver.calls
        );
    }

    /// G-130-R5-04 (130-41, clause 42a): a layout step that errors after its
    /// 320 px viewport is applied leaves the scenario's 700 px frame
    /// restored, and the next layout step measures at 700 (reported route).
    #[tokio::test]
    async fn visual_exec_layout_restores_after_layout_error() {
        let mut driver = ScriptedDriver::w6_w8();
        driver.layout_fails = true;
        let (result, _) =
            run_layout(layout_at_320_then_cleanup_layout(None), &mut driver, false).await;
        let failed = step(&result, "check layout");
        assert_eq!(failed.status, Some(StepStatus::Fail));
        let after = step(&result, "measure after");
        assert_restored_after_failed_layout(&driver, failed, after, "scripted layout failure");
    }

    /// G-130-R5-04 (130-41, clause 42a): a layout step that times out (1 s
    /// step timeout, layout answering after 3 s) after its viewport is
    /// applied leaves the frame restored (reported route).
    #[tokio::test]
    async fn visual_exec_layout_restores_after_layout_timeout() {
        let started = Instant::now();
        let mut driver = ScriptedDriver::w6_w8();
        driver.layout_delay = Some(Duration::from_secs(3));
        let (result, _) = run_layout(
            layout_at_320_then_cleanup_layout(Some(1)),
            &mut driver,
            false,
        )
        .await;
        let failed = step(&result, "check layout");
        assert_eq!(failed.status, Some(StepStatus::Fail));
        let after = step(&result, "measure after");
        assert_restored_after_failed_layout(&driver, failed, after, "Timeout after");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
    }

    /// G-130-R5-04 (130-41, clause 42a): the legacy `execute` route restores
    /// the frame after a timed-out layout step too.
    #[tokio::test]
    async fn visual_exec_legacy_layout_restores_after_layout_timeout() {
        let started = Instant::now();
        let mut driver = ScriptedDriver::w6_w8();
        driver.layout_delay = Some(Duration::from_secs(3));
        let mut tester = offline_tester();
        let mut executor = ScenarioExecutor::new(&mut tester, false).with_ui_driver(&mut driver);
        let result = executor
            .execute(layout_at_320_then_cleanup_layout(Some(1)))
            .await
            .expect("execute");
        assert!(!result.success, "{:?}", result.step_results);
        let failed = step(&result, "check layout");
        let after = step(&result, "measure after");
        assert_restored_after_failed_layout(&driver, failed, after, "Timeout after");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
    }

    /// G-130-R3-04 (130-27): strict mode changes nothing for a scenario
    /// without a layout step: W6-W8 keeps 11 pass / 4 real_host_only, exit 0.
    #[tokio::test]
    async fn visual_exec_strict_changes_nothing_without_layout() {
        let mut driver = ScriptedDriver::w6_w8();
        let (result, warnings) = run_layout(w6_w8(), &mut driver, true).await;
        assert!(warnings.is_empty(), "{warnings:?}");
        let report = report(vec![result]);
        assert_eq!(report.totals.pass, 11);
        assert_eq!(report.totals.real_host_only, 4);
        assert_eq!(report.exit_code, 0);
    }

    /// Strings of 80..=130 chars drawn mostly from multibyte characters, so
    /// the 100-char cut and byte 100 both land inside wide characters often
    fn multibyte_around_100() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::strategy::Strategy;
        proptest::collection::vec(
            proptest::prop_oneof![
                proptest::char::range('a', 'z'),
                proptest::char::range('\u{e0}', '\u{ff}'),
                proptest::char::range('\u{4e00}', '\u{4e40}'),
                proptest::char::range('\u{1f600}', '\u{1f640}'),
            ],
            80..=130,
        )
        .prop_map(|chars| chars.into_iter().collect())
    }

    /// The format a string must take: the pre-fix formula for ASCII, and
    /// for any string over 100 chars its first 100 chars and its char count
    fn check_compact(s: &str) -> Result<(), proptest::test_runner::TestCaseError> {
        let out = format_value_compact(&Value::String(s.to_string()));
        let n = s.chars().count();
        if n > 100 {
            let head: String = s.chars().take(100).collect();
            proptest::prop_assert!(out.starts_with(&format!("\"{head}...\"")), "{out}");
            proptest::prop_assert!(out.ends_with(&format!("({n} chars)")), "{out}");
        } else {
            proptest::prop_assert_eq!(out, format!("{:?}", s));
        }
        Ok(())
    }

    proptest::proptest! {
        /// WR-06: formatting any string never panics
        #[test]
        fn format_value_compact_never_panics(
            any in proptest::prelude::any::<String>(),
            wide in multibyte_around_100(),
        ) {
            check_compact(&any)?;
            check_compact(&wide)?;
        }

        /// ASCII output is byte-identical to the pre-fix formula (first 100
        /// bytes, byte length), so legacy output does not change
        #[test]
        fn format_value_compact_ascii_unchanged(s in "[ -~]{0,250}") {
            let out = format_value_compact(&Value::String(s.clone()));
            let before = if s.len() > 100 {
                format!("\"{}...\" ({} chars)", &s[..100], s.len())
            } else {
                format!("{:?}", s)
            };
            proptest::prop_assert_eq!(out, before);
        }
    }
}
