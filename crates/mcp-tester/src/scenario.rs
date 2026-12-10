use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::visual_core::StepStatus;

/// Represents a test scenario file that defines a sequence of MCP operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestScenario {
    /// Name of the test scenario
    pub name: String,

    /// Description of what the scenario tests
    pub description: Option<String>,

    /// Timeout for the entire scenario (in seconds)
    #[serde(default = "default_timeout")]
    pub timeout: u64,

    /// Whether to stop on first failure
    #[serde(default = "default_stop_on_failure")]
    pub stop_on_failure: bool,

    /// Variables that can be used in the steps
    #[serde(default)]
    pub variables: HashMap<String, Value>,

    /// Setup steps to run before the test
    #[serde(default)]
    pub setup: Vec<TestStep>,

    /// The main test steps
    pub steps: Vec<TestStep>,

    /// Cleanup steps to run after the test
    #[serde(default)]
    pub cleanup: Vec<TestStep>,

    /// Named CSS selectors used by UI steps (`target` and `ready` name a key).
    ///
    /// A template may carry `{key}` placeholders that a step fills from its
    /// `with` map. Empty for a JSON-only scenario, and never serialized then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub selectors: BTreeMap<String, String>,
}

/// Represents a single test step in a scenario
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestStep {
    /// Name/description of this step
    pub name: String,

    /// The type of operation
    pub operation: Operation,

    /// Optional timeout for this specific step (in seconds)
    pub timeout: Option<u64>,

    /// Whether to continue if this step fails
    #[serde(default)]
    pub continue_on_failure: bool,

    /// Store the result in a variable for later use
    pub store_result: Option<String>,

    /// Assertions to validate the response
    #[serde(default)]
    pub assertions: Vec<Assertion>,

    /// The original prose this step was compiled from (documentation only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,

    /// Hosts this step runs on (for example `preview`, `chatgpt`, `claude`).
    /// Empty means every host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
}

/// Types of operations that can be performed
///
/// The `ui_*`, `model_turn` and `judge` variants are UI operations: they need a
/// browser driver, and a build without one refuses any scenario that names
/// them before step 1 (see [`TestScenario::ui_refusal_message`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum Operation {
    /// Call a tool with arguments
    #[serde(rename = "tool_call")]
    ToolCall {
        tool: String,
        #[serde(default)]
        arguments: Value,
    },

    /// List available tools
    #[serde(rename = "list_tools")]
    ListTools,

    /// List available resources
    #[serde(rename = "list_resources")]
    ListResources,

    /// Read a resource
    #[serde(rename = "read_resource")]
    ReadResource { uri: String },

    /// List available prompts
    #[serde(rename = "list_prompts")]
    ListPrompts,

    /// Get a prompt
    #[serde(rename = "get_prompt")]
    GetPrompt {
        name: String,
        #[serde(default)]
        arguments: Value,
    },

    /// Send a custom JSON-RPC request
    #[serde(rename = "custom")]
    Custom {
        method: String,
        #[serde(default)]
        params: Value,
    },

    /// Wait for a specified duration
    #[serde(rename = "wait")]
    Wait { seconds: f64 },

    /// Set a variable
    #[serde(rename = "set_variable")]
    SetVariable { name: String, value: Value },

    /// Call a tool whose result renders a widget, and wait until `ready`
    /// (a selector name) matches exactly one element in the widget frame
    #[serde(rename = "ui_open")]
    UiOpen {
        tool: String,
        #[serde(default)]
        arguments: Value,
        ready: String,
    },

    /// Tap (click) the element a named selector resolves to
    #[serde(rename = "ui_tap")]
    UiTap {
        target: String,
        #[serde(default, rename = "with", skip_serializing_if = "BTreeMap::is_empty")]
        with_: BTreeMap<String, Value>,
    },

    /// Record every value an attribute took since the step began
    #[serde(rename = "ui_observe_states")]
    UiObserveStates {
        target: String,
        #[serde(default, rename = "with", skip_serializing_if = "BTreeMap::is_empty")]
        with_: BTreeMap<String, Value>,
        attr: String,
    },

    /// Read the current value of an attribute
    #[serde(rename = "ui_observe_attr")]
    UiObserveAttr {
        target: String,
        #[serde(default, rename = "with", skip_serializing_if = "BTreeMap::is_empty")]
        with_: BTreeMap<String, Value>,
        attr: String,
    },

    /// Read the text content of an element
    #[serde(rename = "ui_observe_text")]
    UiObserveText {
        target: String,
        #[serde(default, rename = "with", skip_serializing_if = "BTreeMap::is_empty")]
        with_: BTreeMap<String, Value>,
    },

    /// Read the host/widget bridge messages for one method
    #[serde(rename = "ui_observe_bridge")]
    UiObserveBridge { method: String },

    /// A user chat turn. Real hosts send `say` to the model; the preview
    /// binding replays `preview_script` instead (no model call)
    #[serde(rename = "model_turn")]
    ModelTurn {
        say: String,
        #[serde(default)]
        preview_script: Vec<PreviewCall>,
    },

    /// A question for a human or a real-host run; never passes in preview
    #[serde(rename = "judge")]
    Judge { question: String },
}

/// One scripted tool call that stands in for a model's action in preview
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewCall {
    /// Tool to call
    pub tool: String,
    /// Arguments for the call
    #[serde(default)]
    pub arguments: Value,
}

impl Operation {
    /// True for the operations that need a browser driver
    pub fn is_ui(&self) -> bool {
        matches!(
            self,
            Self::UiOpen { .. }
                | Self::UiTap { .. }
                | Self::UiObserveStates { .. }
                | Self::UiObserveAttr { .. }
                | Self::UiObserveText { .. }
                | Self::UiObserveBridge { .. }
                | Self::ModelTurn { .. }
                | Self::Judge { .. }
        )
    }

    /// The serde tag of this operation (its `type` in a scenario file)
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::ToolCall { .. } => "tool_call",
            Self::ListTools => "list_tools",
            Self::ListResources => "list_resources",
            Self::ReadResource { .. } => "read_resource",
            Self::ListPrompts => "list_prompts",
            Self::GetPrompt { .. } => "get_prompt",
            Self::Custom { .. } => "custom",
            Self::Wait { .. } => "wait",
            Self::SetVariable { .. } => "set_variable",
            Self::UiOpen { .. } => "ui_open",
            Self::UiTap { .. } => "ui_tap",
            Self::UiObserveStates { .. } => "ui_observe_states",
            Self::UiObserveAttr { .. } => "ui_observe_attr",
            Self::UiObserveText { .. } => "ui_observe_text",
            Self::UiObserveBridge { .. } => "ui_observe_bridge",
            Self::ModelTurn { .. } => "model_turn",
            Self::Judge { .. } => "judge",
        }
    }

    /// The selector names this operation refers to (`ready` or `target`)
    fn selector_names(&self) -> Vec<&str> {
        match self {
            Self::UiOpen { ready, .. } => vec![ready.as_str()],
            Self::UiTap { target, .. }
            | Self::UiObserveStates { target, .. }
            | Self::UiObserveAttr { target, .. }
            | Self::UiObserveText { target, .. } => vec![target.as_str()],
            _ => Vec::new(),
        }
    }
}

/// The D-05 refusal text for a build without a browser driver.
///
/// This is the ONE place the wording lives; the scenario-level check and the
/// executor's per-operation guard both build their message here.
pub fn no_browser_driver_refusal(op_type: &str, step_name: Option<&str>) -> String {
    let location = match step_name {
        Some(name) => format!("{op_type} at step '{name}'"),
        None => op_type.to_string(),
    };
    format!(
        "this scenario has UI steps ({location}); this mcp-tester build has no browser driver \
         — run it with `cargo pmcp test run`"
    )
}

/// Types of assertions that can be made on responses
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Assertion {
    /// Check if a field equals a specific value
    #[serde(rename = "equals")]
    Equals {
        path: String,
        value: Value,
        #[serde(default)]
        ignore_case: bool,
    },

    /// Check if a field contains a substring
    #[serde(rename = "contains")]
    Contains {
        path: String,
        value: String,
        #[serde(default)]
        ignore_case: bool,
    },

    /// Check if a field matches a regex pattern
    #[serde(rename = "matches")]
    Matches { path: String, pattern: String },

    /// Check if a field exists (is not null/undefined)
    #[serde(rename = "exists")]
    Exists { path: String },

    /// Check if a field does not exist (is null/undefined)
    #[serde(rename = "not_exists")]
    NotExists { path: String },

    /// Check if response indicates success (no error field)
    #[serde(rename = "success")]
    Success,

    /// Check if response indicates failure (has error field)
    #[serde(rename = "failure")]
    Failure,

    /// Check array length
    #[serde(rename = "array_length")]
    ArrayLength {
        path: String,
        #[serde(flatten)]
        comparison: Comparison,
    },

    /// Check numeric value
    #[serde(rename = "numeric")]
    Numeric {
        path: String,
        #[serde(flatten)]
        comparison: Comparison,
    },

    /// Custom JSONPath assertion
    #[serde(rename = "jsonpath")]
    JsonPath {
        expression: String,
        expected: Option<Value>,
    },
}

/// Numeric comparison operators
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Equals(f64),
    NotEquals(f64),
    GreaterThan(f64),
    GreaterThanOrEqual(f64),
    LessThan(f64),
    LessThanOrEqual(f64),
    Between { min: f64, max: f64 },
}

/// Result of running a test scenario
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioResult {
    pub scenario_name: String,
    pub success: bool,
    pub duration: Duration,
    pub steps_completed: usize,
    pub steps_total: usize,
    pub step_results: Vec<StepResult>,
    pub error: Option<String>,
}

/// Result of running a single test step
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepResult {
    pub step_name: String,
    pub success: bool,
    pub duration: Duration,
    pub response: Option<Value>,
    pub assertion_results: Vec<AssertionResult>,
    pub error: Option<String>,
    /// The D-03 status. Set by `execute_reported`; legacy `execute` leaves
    /// it unset on every executed step so its output is unchanged, and sets
    /// it to `real_host_only` on a step it did not run because only a real
    /// host can run it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StepStatus>,
    /// The step's `intent`, copied from the scenario
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    /// The step's `hosts`, copied from the scenario
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// Evidence files for this step, relative to the run directory (D-15)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<String>,
}

/// Result of evaluating an assertion
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssertionResult {
    pub assertion: String,
    pub passed: bool,
    pub actual_value: Option<Value>,
    pub expected_value: Option<Value>,
    pub message: Option<String>,
}

impl TestScenario {
    /// Load a test scenario from a YAML file
    pub fn from_yaml_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let content = fs::read_to_string(path.as_ref())
            .with_context(|| format!("Failed to read scenario file: {:?}", path.as_ref()))?;
        serde_yaml::from_str(&content)
            .with_context(|| format!("Failed to parse YAML scenario: {:?}", path.as_ref()))
    }

    /// Load a test scenario from a JSON file
    pub fn from_json_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let content = fs::read_to_string(path.as_ref())
            .with_context(|| format!("Failed to read scenario file: {:?}", path.as_ref()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse JSON scenario: {:?}", path.as_ref()))
    }

    /// Load a test scenario from a file (auto-detect format)
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path_ref = path.as_ref();
        match path_ref.extension().and_then(|s| s.to_str()) {
            Some("yaml") | Some("yml") => Self::from_yaml_file(path),
            Some("json") => Self::from_json_file(path),
            _ => {
                // Try YAML first, then JSON
                Self::from_yaml_file(path_ref)
                    .or_else(|_| Self::from_json_file(path_ref))
                    .context("Failed to parse scenario file as YAML or JSON")
            },
        }
    }

    /// Validate the scenario structure
    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            anyhow::bail!("Scenario name cannot be empty");
        }

        if self.steps.is_empty() {
            anyhow::bail!("Scenario must have at least one step");
        }

        // Validate variable references
        for step in &self.steps {
            if let Some(var_name) = &step.store_result {
                if var_name.is_empty() {
                    anyhow::bail!("Variable name for storing result cannot be empty");
                }
            }
        }

        for (section, steps) in self.sections() {
            for step in steps {
                self.validate_step_selectors(section, step)?;
                validate_step_hosts(section, step)?;
            }
        }

        if self.requires_ui() {
            self.validate_visual_cascade()?;
        }

        Ok(())
    }

    /// The three step lists in execution order, with their section names
    pub(crate) fn sections(&self) -> [(&'static str, &[TestStep]); 3] {
        [
            ("setup", self.setup.as_slice()),
            ("steps", self.steps.as_slice()),
            ("cleanup", self.cleanup.as_slice()),
        ]
    }

    /// Every `target` and `ready` must name a key of `selectors`
    fn validate_step_selectors(&self, section: &str, step: &TestStep) -> Result<()> {
        for name in step.operation.selector_names() {
            if !self.selectors.contains_key(name) {
                anyhow::bail!(
                    "{section} step '{}': selector '{name}' is not defined in `selectors`",
                    step.name
                );
            }
        }
        Ok(())
    }

    /// D-13 governs a visual scenario: the first failure halts the step list,
    /// so the flags that would let steps run on after a failure are rejected
    fn validate_visual_cascade(&self) -> Result<()> {
        if !self.stop_on_failure {
            anyhow::bail!(
                "`stop_on_failure: false` is not allowed in a scenario with UI steps: \
                 D-13 halts a visual scenario at its first failure"
            );
        }
        for (section, steps) in self.sections() {
            if let Some(step) = steps.iter().find(|s| s.continue_on_failure) {
                anyhow::bail!(
                    "{section} step '{}': `continue_on_failure: true` is not allowed in a \
                     scenario with UI steps: D-13 halts a visual scenario at its first failure",
                    step.name
                );
            }
        }
        Ok(())
    }

    /// True when any setup, main or cleanup step is a UI operation
    pub fn requires_ui(&self) -> bool {
        self.first_ui_step().is_some()
    }

    /// The first UI operation, scanning setup, then steps, then cleanup:
    /// `(operation type, step name)`
    pub fn first_ui_step(&self) -> Option<(&'static str, &str)> {
        self.sections()
            .into_iter()
            .flat_map(|(_, steps)| steps.iter())
            .find(|step| step.operation.is_ui())
            .map(|step| (step.operation.type_name(), step.name.as_str()))
    }

    /// The D-05 refusal for a build without a browser driver, or `None` when
    /// the scenario has no UI step
    pub fn ui_refusal_message(&self) -> Option<String> {
        self.first_ui_step()
            .map(|(op_type, step)| no_browser_driver_refusal(op_type, Some(step)))
    }
}

/// A `hosts` entry must name a host
fn validate_step_hosts(section: &str, step: &TestStep) -> Result<()> {
    if step.hosts.iter().any(|h| h.trim().is_empty()) {
        anyhow::bail!(
            "{section} step '{}': `hosts` contains an empty entry",
            step.name
        );
    }
    Ok(())
}

fn default_timeout() -> u64 {
    60
}

fn default_stop_on_failure() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_scenario() {
        let yaml = r#"
name: Simple Tool Test
description: Test basic tool functionality
steps:
  - name: List available tools
    operation:
      type: list_tools
    assertions:
      - type: success
      - type: exists
        path: tools
        
  - name: Call echo tool
    operation:
      type: tool_call
      tool: echo
      arguments:
        message: "Hello, World!"
    assertions:
      - type: success
      - type: contains
        path: result
        value: "Hello, World!"
"#;

        let scenario: TestScenario = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(scenario.name, "Simple Tool Test");
        assert_eq!(scenario.steps.len(), 2);
        scenario.validate().unwrap();
    }

    #[test]
    fn test_parse_complex_scenario() {
        let yaml = r#"
name: Complex Scenario
timeout: 120
variables:
  test_message: "Test message"
  expected_count: 5

setup:
  - name: Initialize test data
    operation:
      type: set_variable
      name: test_id
      value: "test_123"

steps:
  - name: Test with variable
    operation:
      type: tool_call
      tool: process
      arguments:
        id: "${test_id}"
        message: "${test_message}"
    store_result: process_result
    assertions:
      - type: success
      - type: numeric
        path: count
        greater_than_or_equal: 5

cleanup:
  - name: Clean up test data
    operation:
      type: tool_call
      tool: cleanup
      arguments:
        id: "${test_id}"
"#;

        let scenario: TestScenario = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(scenario.name, "Complex Scenario");
        assert_eq!(scenario.timeout, 120);
        assert_eq!(scenario.setup.len(), 1);
        assert_eq!(scenario.steps.len(), 1);
        assert_eq!(scenario.cleanup.len(), 1);
        scenario.validate().unwrap();
    }

    const W6_W8: &str = include_str!("../tests/fixtures/visual/shortlist-w6-w8.visual.yaml");

    fn w6_w8() -> TestScenario {
        serde_yaml::from_str(W6_W8).expect("spike 021 W6-W8 must parse")
    }

    /// A minimal visual scenario with one `ui_tap` step in `section`
    fn visual_with_tap_in(section: &str, target: &str) -> TestScenario {
        let tap = format!(
            "  - name: tap it\n    operation: {{ type: ui_tap, target: {target}, with: {{ n: 1 }} }}\n"
        );
        let open =
            "  - name: open\n    operation: { type: ui_open, tool: show, ready: shortlist }\n";
        let body = match section {
            "setup" => format!("setup:\n{tap}steps:\n{open}"),
            "cleanup" => format!("steps:\n{open}cleanup:\n{tap}"),
            _ => format!("steps:\n{open}{tap}"),
        };
        let yaml = format!(
            "name: v\nselectors:\n  shortlist: '[data-testid=\"shortlist\"]'\n  toggle: '[data-testid=\"t\"]:nth-of-type({{n}})'\n{body}"
        );
        serde_yaml::from_str(&yaml).expect("visual test scenario must parse")
    }

    #[test]
    fn visual_schema_parse_w6_w8() {
        let scenario = w6_w8();
        assert_eq!(scenario.setup.len(), 2);
        assert_eq!(scenario.steps.len(), 13);
        let judges = scenario
            .steps
            .iter()
            .filter(|s| matches!(s.operation, Operation::Judge { .. }))
            .count();
        assert_eq!(judges, 4);
        assert_eq!(scenario.selectors.len(), 5);
        assert!(scenario.requires_ui());
        let has_indexed_path = scenario.steps.iter().any(|step| {
            step.assertions.iter().any(
                |a| matches!(a, Assertion::Equals { path, .. } if path == "messages.0.params.name"),
            )
        });
        assert!(
            has_indexed_path,
            "messages.0.params.name must survive as an assertion path"
        );
        scenario.validate().expect("W6-W8 must validate");
    }

    #[test]
    fn visual_schema_json_scenario_not_ui() {
        let yaml = r#"
name: JSON only
steps:
  - name: Call echo
    operation:
      type: tool_call
      tool: echo
      arguments: { message: hi }
"#;
        let scenario: TestScenario = serde_yaml::from_str(yaml).unwrap();
        assert!(!scenario.requires_ui());
        assert!(scenario.ui_refusal_message().is_none());
        let json = serde_json::to_value(&scenario).unwrap();
        assert!(
            json.get("selectors").is_none(),
            "selectors must not be emitted"
        );
        let step = &json["steps"][0];
        assert!(step.get("intent").is_none(), "intent must not be emitted");
        assert!(step.get("hosts").is_none(), "hosts must not be emitted");
        let yaml_out = serde_yaml::to_string(&scenario).unwrap();
        for key in ["selectors", "intent", "hosts"] {
            assert!(!yaml_out.contains(key), "{key} must not be emitted in YAML");
        }
    }

    #[test]
    fn visual_schema_unknown_target_rejected() {
        let err = visual_with_tap_in("steps", "togle").validate().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("steps step 'tap it'"), "{msg}");
        assert!(msg.contains("'togle'"), "{msg}");
        visual_with_tap_in("steps", "toggle").validate().unwrap();
    }

    #[test]
    fn visual_schema_unknown_target_in_setup_rejected() {
        let err = visual_with_tap_in("setup", "togle").validate().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("setup step 'tap it'"), "{msg}");
        assert!(msg.contains("'togle'"), "{msg}");
    }

    #[test]
    fn visual_schema_unknown_target_in_cleanup_rejected() {
        let err = visual_with_tap_in("cleanup", "togle")
            .validate()
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("cleanup step 'tap it'"), "{msg}");
        assert!(msg.contains("'togle'"), "{msg}");
    }

    #[test]
    fn visual_schema_unknown_ready_rejected() {
        let mut scenario = w6_w8();
        scenario.selectors.remove("shortlist");
        let msg = scenario.validate().unwrap_err().to_string();
        assert!(msg.contains("setup step 'Show the shortlist'"), "{msg}");
        assert!(msg.contains("'shortlist'"), "{msg}");
    }

    #[test]
    fn visual_schema_continue_on_failure_rejected_in_visual() {
        let mut visual = visual_with_tap_in("steps", "toggle");
        visual.steps[1].continue_on_failure = true;
        let msg = visual.validate().unwrap_err().to_string();
        assert!(msg.contains("D-13"), "{msg}");
        assert!(msg.contains("tap it"), "{msg}");

        let yaml = r#"
name: legacy
steps:
  - name: list
    continue_on_failure: true
    operation: { type: list_tools }
"#;
        let legacy: TestScenario = serde_yaml::from_str(yaml).unwrap();
        legacy
            .validate()
            .expect("legacy scenarios keep continue_on_failure");
    }

    #[test]
    fn visual_schema_stop_on_failure_false_rejected_in_visual() {
        let mut visual = visual_with_tap_in("steps", "toggle");
        visual.stop_on_failure = false;
        let msg = visual.validate().unwrap_err().to_string();
        assert!(msg.contains("D-13"), "{msg}");

        let yaml = "name: legacy\nstop_on_failure: false\nsteps:\n  - name: list\n    operation: { type: list_tools }\n";
        let legacy: TestScenario = serde_yaml::from_str(yaml).unwrap();
        legacy
            .validate()
            .expect("legacy scenarios keep stop_on_failure: false");
    }

    #[test]
    fn visual_schema_empty_host_rejected() {
        let mut visual = visual_with_tap_in("steps", "toggle");
        visual.steps[1].hosts = vec!["preview".to_string(), " ".to_string()];
        let msg = visual.validate().unwrap_err().to_string();
        assert!(msg.contains("hosts"), "{msg}");
        assert!(msg.contains("tap it"), "{msg}");
    }

    #[test]
    fn visual_schema_type_name_matches_serde_tag() {
        for step in w6_w8().setup.iter().chain(w6_w8().steps.iter()) {
            let json = serde_json::to_value(&step.operation).unwrap();
            assert_eq!(json["type"], step.operation.type_name());
            assert!(step.operation.is_ui());
        }
        assert!(!Operation::ListTools.is_ui());
    }
}
