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

/// Executes test scenarios against an MCP server
pub struct ScenarioExecutor<'a> {
    tester: &'a mut ServerTester,
    variables: HashMap<String, Value>,
    verbose: bool,
    /// Chosen once per scenario from `requires_ui()` (Execution rule E3)
    mode: SubstitutionMode,
}

impl<'a> ScenarioExecutor<'a> {
    pub fn new(tester: &'a mut ServerTester, verbose: bool) -> Self {
        Self {
            tester,
            variables: HashMap::new(),
            verbose,
            mode: SubstitutionMode::Legacy,
        }
    }

    /// Load a scenario's variables and pick its substitution mode: a scenario
    /// with no UI step keeps the legacy semantics (Execution rule E3)
    fn prepare(&mut self, scenario: &TestScenario) {
        self.variables = scenario.variables.clone();
        self.mode = if scenario.requires_ui() {
            SubstitutionMode::Visual
        } else {
            SubstitutionMode::Legacy
        };
    }

    /// Execute a test scenario
    pub async fn execute(&mut self, scenario: TestScenario) -> Result<ScenarioResult> {
        let start = Instant::now();

        // Validate scenario first
        scenario.validate()?;

        // D-05: this build has no browser driver, so a scenario with any UI
        // step is refused before its first setup step runs
        if let Some(msg) = scenario.ui_refusal_message() {
            anyhow::bail!(msg);
        }

        if self.verbose {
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
            for step in scenario.setup {
                let result = self.execute_step(&step).await?;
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

            for step in &scenario.steps {
                let result = self.execute_step(step).await?;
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
            for step in scenario.cleanup {
                // Cleanup steps should continue even on failure
                let mut cleanup_step = step;
                cleanup_step.continue_on_failure = true;
                let result = self.execute_step(&cleanup_step).await?;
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

    /// Execute a single test step
    async fn execute_step(&mut self, step: &TestStep) -> Result<StepResult> {
        let start = Instant::now();

        if self.verbose {
            print!("  {} {}... ", "→".cyan(), step.name);
        }

        // Apply timeout if specified
        let timeout = Duration::from_secs(step.timeout.unwrap_or(30));

        // Execute the operation
        let response =
            match tokio::time::timeout(timeout, self.execute_operation(&step.operation)).await {
                Ok(Ok(resp)) => Some(resp),
                Ok(Err(e)) => {
                    let result = StepResult {
                        step_name: step.name.clone(),
                        success: false,
                        duration: start.elapsed(),
                        response: None,
                        assertion_results: vec![],
                        error: Some(e.to_string()),
                    };

                    if self.verbose {
                        println!("{} ({})", "FAILED".red(), e);
                    }

                    return Ok(result);
                },
                Err(_) => {
                    let result = StepResult {
                        step_name: step.name.clone(),
                        success: false,
                        duration: start.elapsed(),
                        response: None,
                        assertion_results: vec![],
                        error: Some(format!("Timeout after {:?}", timeout)),
                    };

                    if self.verbose {
                        println!("{} (timeout)", "FAILED".red());
                    }

                    return Ok(result);
                },
            };

        // Dump full response when verbose mode is enabled
        if self.verbose {
            if let Some(ref resp) = response {
                println!();
                println!("      {} Response:", "↳".cyan());
                // Pretty-print JSON with indentation for readability
                if let Ok(formatted) = serde_json::to_string_pretty(resp) {
                    for line in formatted.lines() {
                        println!("        {}", line.dimmed());
                    }
                }
            }
        }

        // Store result if requested
        if let Some(var_name) = &step.store_result {
            if let Some(ref resp) = response {
                self.variables.insert(var_name.clone(), resp.clone());
            }
        }

        // Run assertions
        let assertion_results = if let Some(ref resp) = response {
            self.run_assertions(&step.assertions, resp).await
        } else {
            vec![]
        };

        let success = assertion_results.iter().all(|a| a.passed);

        if self.verbose {
            if success {
                println!(
                    "{} ({:.2}s)",
                    "PASSED".green(),
                    start.elapsed().as_secs_f64()
                );
            } else {
                println!("{} ({:.2}s)", "FAILED".red(), start.elapsed().as_secs_f64());
                for assertion in &assertion_results {
                    if !assertion.passed {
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
                }
            }
        }

        Ok(StepResult {
            step_name: step.name.clone(),
            success,
            duration: start.elapsed(),
            response,
            assertion_results,
            error: None,
        })
    }

    /// Execute an operation and return the response
    async fn execute_operation(&mut self, operation: &Operation) -> Result<Value> {
        // Substitute variables in the operation
        let operation = self.substitute_variables_in_operation(operation)?;

        match operation {
            Operation::ToolCall { tool, arguments } => {
                // Call the tool directly to get raw response for assertions
                match self.tester.transport_type {
                    crate::tester::TransportType::Http
                    | crate::tester::TransportType::JsonRpcHttp => {
                        // For both HTTP and JSON-RPC transports, call the tool and extract content
                        let call_result = self.tester.call_tool_raw(&tool, arguments).await;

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
                                    let parsed: Option<Value> =
                                        serde_json::from_str(&content_text).ok();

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
                        let result = self.tester.test_tool(&tool, arguments).await?;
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
            },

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

            // D-05: UI operations need a browser driver this build lacks.
            // `execute` refuses such a scenario before step 1; this arm guards
            // any other path that reaches a UI operation.
            op @ (Operation::UiOpen { .. }
            | Operation::UiTap { .. }
            | Operation::UiObserveStates { .. }
            | Operation::UiObserveAttr { .. }
            | Operation::UiObserveText { .. }
            | Operation::UiObserveBridge { .. }
            | Operation::ModelTurn { .. }
            | Operation::Judge { .. }) => {
                anyhow::bail!(no_browser_driver_refusal(op.type_name(), None))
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
}
