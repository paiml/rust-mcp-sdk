use anyhow::Result;
use colored::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use tokio::time::sleep;

use crate::assertions::{self, SubstitutionMode};
use crate::scenario::{
    no_browser_driver_refusal, Assertion, AssertionResult, Operation, PreviewCall, ScenarioResult,
    StepResult, TestScenario, TestStep,
};
use crate::tester::ServerTester;
use crate::visual_core::{
    bridge_observation, classify_match_count, resolve_selector, step_runs_on_preview,
    SelectorError, StepStatus, UiDriver,
};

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
        }
    }

    /// Run UI operations through `driver`. Without one, a scenario with any UI
    /// step is refused before step 1 (D-05).
    pub fn with_ui_driver(mut self, driver: &'a mut dyn UiDriver) -> Self {
        self.ui = Some(driver);
        self
    }

    /// Load a scenario's variables and pick its substitution mode: a scenario
    /// with no UI step keeps the legacy semantics (Execution rule E3)
    fn prepare(&mut self, scenario: &TestScenario) {
        self.variables = scenario.variables.clone();
        self.selectors = scenario.selectors.clone();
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
    pub async fn execute(&mut self, scenario: TestScenario) -> Result<ScenarioResult> {
        let start = Instant::now();

        // Validate first; without a browser driver a scenario with any UI
        // step is refused before its first setup step runs (D-05)
        self.admit(&scenario)?;
        self.print_header(&scenario);

        // Initialize variables and the substitution mode from the scenario
        self.prepare(&scenario);

        let mut step_results = Vec::new();
        let mut steps_completed = 0;
        let total_steps = scenario.setup.len() + scenario.steps.len() + scenario.cleanup.len();
        let mut scenario_error = None;

        // Execute setup steps
        if !scenario.setup.is_empty() {
            if self.verbose {
                println!("{}", "Setup:".yellow());
            }
            for step in scenario.setup.iter().filter(|s| runs_here(s)) {
                let result = self.execute_legacy_step(step).await;
                let success = result.success;
                step_results.push(result);
                steps_completed += 1;

                if !success && scenario.stop_on_failure && !step.continue_on_failure {
                    scenario_error = Some("Setup step failed".to_string());
                    break;
                }
            }
        }

        // Execute main steps if setup succeeded
        if scenario_error.is_none() {
            if self.verbose && !scenario.steps.is_empty() {
                println!("\n{}", "Test Steps:".green());
            }

            for step in scenario.steps.iter().filter(|s| runs_here(s)) {
                let result = self.execute_legacy_step(step).await;
                let success = result.success;
                step_results.push(result);
                steps_completed += 1;

                if !success && scenario.stop_on_failure && !step.continue_on_failure {
                    scenario_error = Some(format!("Step '{}' failed", step.name));
                    break;
                }
            }
        }

        // Always run cleanup steps
        if !scenario.cleanup.is_empty() {
            if self.verbose {
                println!("\n{}", "Cleanup:".yellow());
            }
            for step in scenario.cleanup.iter().filter(|s| runs_here(s)) {
                // Cleanup steps should continue even on failure
                let mut cleanup_step = step.clone();
                cleanup_step.continue_on_failure = true;
                let result = self.execute_legacy_step(&cleanup_step).await;
                step_results.push(result);
                steps_completed += 1;
            }
        }

        let success = scenario_error.is_none()
            && step_results.iter().all(|r| {
                r.success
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

    /// One step for legacy `execute`: the status is cleared so its output is
    /// exactly what it was before statuses existed, and a selector error is a
    /// failed step whose error is the selector message
    async fn execute_legacy_step(&mut self, step: &TestStep) -> StepResult {
        let mut result = self.execute_step(step).await;
        result.status = None;
        result
    }

    /// Execute a scenario and report every step with a D-03 status (D-14).
    ///
    /// Steps that only a real host can run (every `judge`, and any step whose
    /// `hosts` excludes `preview`) are recorded `real_host_only` and are
    /// neither run nor substituted.
    pub async fn execute_reported(&mut self, scenario: TestScenario) -> Result<ScenarioResult> {
        let start = Instant::now();
        self.admit(&scenario)?;
        self.print_header(&scenario);
        self.prepare(&scenario);

        let mut run = ReportedRun::default();
        for (section, steps) in scenario.sections() {
            for step in steps {
                let result = self.reported_step(step).await;
                run.record(section, step, &result);
                run.results.push(result);
            }
        }
        let result = run.finish(scenario.name.clone(), start.elapsed());
        if self.verbose {
            self.print_summary(&result);
        }
        Ok(result)
    }

    /// One step of `execute_reported`
    async fn reported_step(&mut self, step: &TestStep) -> StepResult {
        if !step_runs_on_preview(&step.hosts, &step.operation) {
            if self.verbose {
                println!(
                    "  {} {}... {}",
                    "→".cyan(),
                    step.name,
                    "REAL HOST ONLY".blue()
                );
            }
            return unexecuted_step(step, StepStatus::RealHostOnly);
        }
        self.execute_step(step).await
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

        // Run assertions
        let assertion_results = self.run_assertions(&step.assertions, &response).await;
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
            ui @ (Operation::UiOpen { .. }
            | Operation::UiTap { .. }
            | Operation::UiObserveStates { .. }
            | Operation::UiObserveAttr { .. }
            | Operation::UiObserveText { .. }
            | Operation::UiObserveBridge { .. }
            | Operation::ModelTurn { .. }
            | Operation::Judge { .. }) => self.execute_ui_operation(&ui).await,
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
    /// error is returned as is (status `fail`).
    pub async fn execute_ui_operation(&mut self, op: &Operation) -> Result<UiOutcome> {
        let selectors = &self.selectors;
        let Some(driver) = self.ui.as_deref_mut() else {
            anyhow::bail!(no_browser_driver_refusal(op.type_name(), None))
        };
        match op {
            Operation::UiOpen {
                tool,
                arguments,
                ready,
            } => ui_open(driver, selectors, tool, arguments, ready).await,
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
                let call_result = self.tester.call_tool_raw(tool, arguments).await;

                match call_result {
                    Ok(result) => {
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
                            Ok(json!({
                                "success": false,
                                "result": content_text,
                                "parsed": null,
                                "error": content_text
                            }))
                        } else {
                            // Try to parse the content as JSON for easier assertions
                            // This allows using paths like "parsed.result" instead of string matching
                            let parsed: Option<Value> = serde_json::from_str(&content_text).ok();

                            Ok(json!({
                                "success": true,
                                "result": content_text,
                                "parsed": parsed,
                                "error": null
                            }))
                        }
                    },
                    Err(e) => Ok(json!({
                        "success": false,
                        "result": null,
                        "parsed": null,
                        "error": e.to_string()
                    })),
                }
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
    /// `ui_open` arguments, every `with` value and every `preview_script`
    /// argument. `judge` and the rest pass through unchanged.
    fn substitute_variables_in_ui_operation(&self, operation: &Operation) -> Operation {
        let json = |v: &Value| assertions::substitute_json(v, &self.variables, self.mode);
        let with = |w: &BTreeMap<String, Value>| -> BTreeMap<String, Value> {
            w.iter().map(|(k, v)| (k.clone(), json(v))).collect()
        };
        match operation {
            Operation::UiOpen {
                tool,
                arguments,
                ready,
            } => Operation::UiOpen {
                tool: tool.clone(),
                arguments: json(arguments),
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
    async fn run_assertions(
        &self,
        assertions: &[Assertion],
        response: &Value,
    ) -> Vec<AssertionResult> {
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
    error: Option<String>,
}

impl ReportedRun {
    /// Fold one step's status into the scenario outcome. A legacy main step
    /// with `continue_on_failure` may fail without failing the scenario, as in
    /// `execute`.
    fn record(&mut self, section: &str, step: &TestStep, result: &StepResult) {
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

/// Resolve `name`, count its matches and apply the exactly-one rule
async fn locate(
    driver: &mut dyn UiDriver,
    selectors: &BTreeMap<String, String>,
    name: &str,
    with_: &BTreeMap<String, Value>,
) -> Result<std::result::Result<String, SelectorError>> {
    let css = match resolve_selector(selectors, name, with_) {
        Ok(css) => css,
        Err(e) => return Ok(Err(e)),
    };
    let count = match driver.count(&css).await {
        Ok(n) => n,
        Err(e) => return as_selector_error(e, name).map(Err),
    };
    Ok(classify_match_count(name, &css, count).map(|()| css))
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

/// Format a JSON value compactly for display in error messages.
/// Truncates long strings and arrays for readability.
fn format_value_compact(value: &Value) -> String {
    match value {
        Value::String(s) => {
            if s.len() > 100 {
                format!("\"{}...\" ({} chars)", &s[..100], s.len())
            } else {
                format!("{:?}", s)
            }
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

    /// A tester that never connects: `ServerTester::new` performs no I/O
    fn offline_tester() -> ServerTester {
        ServerTester::new(
            "http://127.0.0.1:9/mcp",
            Duration::from_secs(1),
            false,
            None,
            Some("jsonrpc"),
            None,
        )
        .expect("offline tester")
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
            .await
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
        BridgeLogSlice, EntryKind, LogEntry, ScenarioRunReport, SelectorErrorKind, TapPoint,
        UiFuture,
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
        calls: Vec<String>,
        frame: bool,
        captures: Vec<PathBuf>,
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
        assert_eq!(result.step_results.len(), 11, "judges are not run");
        assert!(result.step_results.iter().all(|s| s.status.is_none()));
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
}
