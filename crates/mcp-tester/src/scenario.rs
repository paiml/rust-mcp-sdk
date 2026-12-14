use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::visual_core::{
    step_runs_on_preview, HostEnvironment, StepStatus, SyntheticDelivery, SyntheticOpen,
    WidgetSource,
};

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

    /// The widget frame size the host gives the widget (G-130-R3-01), in CSS
    /// pixels: `{ width, height? }`. Visual only. Absent means the frame
    /// fills the preview's container, as it always did; never serialized then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,

    /// The theme the host gives the widget (G-130-R3-02). Visual only.
    /// Absent leaves the preview's theme as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,

    /// The text direction of the widget document (G-130-R3-02). Visual
    /// only. Absent leaves the direction as the locale implies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<TextDirection>,
}

/// The smallest frame width or height a scenario may ask for, in CSS pixels.
pub const MIN_FRAME_PX: u32 = 100;

/// The largest frame width or height a scenario may ask for, in CSS pixels.
pub const MAX_FRAME_PX: u32 = 4096;

/// A widget frame size (G-130-R3-01): the width, and optionally the height,
/// a host gives its iframe, each `MIN_FRAME_PX..=MAX_FRAME_PX`.
///
/// No width here claims to match a real host: the inline widths claude.ai
/// and ChatGPT use are unmeasured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    /// Frame width in CSS pixels
    pub width: u32,
    /// Frame height in CSS pixels; absent fills the container
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl Viewport {
    /// Each frame size must be `MIN_FRAME_PX..=MAX_FRAME_PX`; the error names
    /// the field (`viewport.width` or `viewport.height`).
    pub fn check(&self) -> Result<()> {
        check_frame_px("viewport.width", self.width)?;
        self.height
            .map_or(Ok(()), |h| check_frame_px("viewport.height", h))
    }
}

/// The theme a host gives a widget (G-130-R3-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// `light`
    Light,
    /// `dark`
    Dark,
}

/// The text direction of a widget document (G-130-R3-02): `ltr` or `rtl`.
///
/// Also the value type of `cargo pmcp preview --dir`, which is why it derives
/// [`clap::ValueEnum`]; each variant's doc line is that flag's value help.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum TextDirection {
    /// Left to right
    Ltr,
    /// Right to left
    Rtl,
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

    /// Render a widget, and wait until `ready` (a selector name) matches
    /// exactly one element in the widget frame.
    ///
    /// The tool form (`tool`) calls a tool whose result renders the widget.
    /// The widget form (`widget`, a resource URI) renders that widget with a
    /// synthetic tool result and calls NO tool (G-130-R3-03): `arguments` is
    /// delivered as the tool input, then exactly one of `result` (the parts a
    /// server returns), `malformed_result` (sent verbatim as the tool-result
    /// params) or `loading: true` (no tool result at all). Exactly one of
    /// `tool` and `widget` is given; [`TestScenario::validate`] checks both
    /// rules.
    #[serde(rename = "ui_open")]
    UiOpen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        widget: Option<String>,
        #[serde(default)]
        arguments: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<SyntheticResult>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        malformed_result: Option<Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loading: bool,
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

    /// Check the widget's layout (G-130-R3-04): every check in `checks` is
    /// evaluated inside the widget frame, read-only, over the element the
    /// `target` selector name resolves to (exactly one; `with` fills its
    /// placeholders), or over the whole widget document without one. With
    /// `viewport` the frame takes that size for this step only and the
    /// scenario's own size is restored after it.
    ///
    /// The observation is `{width, height, count, findings, truncated}`,
    /// each finding `{check, element, detail, measured, limit}`. Findings
    /// never fail a step unless the run is strict
    /// (`ScenarioExecutor::with_strict`); otherwise each one is also a run
    /// warning.
    #[serde(rename = "ui_layout")]
    UiLayout {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, rename = "with", skip_serializing_if = "BTreeMap::is_empty")]
        with_: BTreeMap<String, Value>,
        checks: Vec<LayoutCheck>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewport: Option<Viewport>,
    },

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

/// The tool-result parts a widget-form `ui_open` delivers (G-130-R3-03): what
/// a server returns from `tools/call`. The host builds the tool-result params
/// from them with the rule it applies to a host-run result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyntheticResult {
    /// The result's `structuredContent`
    #[serde(
        default,
        rename = "structuredContent",
        skip_serializing_if = "Option::is_none"
    )]
    pub structured_content: Option<Value>,
    /// The result's `content` blocks
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
    /// The result's `_meta`
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    /// The result's `isError` flag
    #[serde(
        default,
        rename = "isError",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub is_error: bool,
}

/// One check of a `ui_layout` step (G-130-R3-04), named by its `check` key.
///
/// A check that needs a threshold names it in the step: no check has a
/// numeric default (owner decision 5). Every variant is a struct variant,
/// the field-less ones empty, so that an unknown key in a check is refused
/// (serde ignores extra keys on an internally tagged unit variant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "check", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum LayoutCheck {
    /// The scope is wider than its box (`scrollWidth > clientWidth`); the
    /// elements that cross its edge, outside any scroller, are listed
    RootOverflow {},
    /// A rendered interactive element is cut off by an ancestor whose
    /// overflow is `hidden` or `clip`, or lies left or right of the frame
    /// outside any horizontal scroller (at least 1 CSS pixel)
    InteractiveVisible {},
    /// A rendered interactive element whose smaller side is below
    /// `min_tap_px` CSS pixels (`MIN_TAP_PX_RANGE`)
    TapTargets {
        /// The smallest tap size accepted, in CSS pixels
        min_tap_px: u32,
    },
    /// An element of the `target` selector name (at least one match) taller
    /// than `max_lines` line boxes (`MAX_LINES_RANGE`)
    Clamp {
        /// The selector name of the elements to measure
        target: String,
        /// The most line boxes accepted
        max_lines: u32,
    },
    /// A rendered interactive element without an accessible name (an
    /// approximation of the accessible-name computation)
    AccessibleNames {},
}

/// The `min_tap_px` values a `tap_targets` check accepts, in CSS pixels.
pub const MIN_TAP_PX_RANGE: std::ops::RangeInclusive<u32> = 1..=200;

/// The `max_lines` values a `clamp` check accepts.
pub const MAX_LINES_RANGE: std::ops::RangeInclusive<u32> = 1..=100;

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
                | Self::UiLayout { .. }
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
            Self::UiLayout { .. } => "ui_layout",
            Self::ModelTurn { .. } => "model_turn",
            Self::Judge { .. } => "judge",
        }
    }

    /// True when running this operation on preview needs an MCP server: a
    /// JSON-RPC operation, a tool-form `ui_open` or a `model_turn` whose
    /// `preview_script` calls a tool. A widget-form `ui_open` and the other
    /// UI operations act on the widget only.
    // Why the allow: the mcp-tester binary compiles this module as a separate
    // crate and never runs a server-less scenario; the library entry point is
    // the cargo-pmcp runner (130-24) and preview replay (130-29). Scoped to
    // this item, as `main.rs` does for whole library-only modules.
    #[allow(dead_code)]
    pub fn needs_server(&self) -> bool {
        match self {
            Self::ToolCall { .. }
            | Self::ListTools
            | Self::ListResources
            | Self::ReadResource { .. }
            | Self::ListPrompts
            | Self::GetPrompt { .. }
            | Self::Custom { .. } => true,
            Self::UiOpen { widget, .. } => widget.is_none(),
            Self::ModelTurn { preview_script, .. } => !preview_script.is_empty(),
            Self::Wait { .. }
            | Self::SetVariable { .. }
            | Self::UiTap { .. }
            | Self::UiObserveStates { .. }
            | Self::UiObserveAttr { .. }
            | Self::UiObserveText { .. }
            | Self::UiObserveBridge { .. }
            | Self::UiLayout { .. }
            | Self::Judge { .. } => false,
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
            Self::UiLayout { target, checks, .. } => target
                .iter()
                .map(String::as_str)
                .chain(checks.iter().filter_map(|check| match check {
                    LayoutCheck::Clamp { target, .. } => Some(target.as_str()),
                    _ => None,
                }))
                .collect(),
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
                validate_ui_open(section, step)?;
                validate_ui_layout(section, step)?;
            }
        }

        if self.requires_ui() {
            self.validate_visual_cascade()?;
        }
        self.validate_environment()?;

        Ok(())
    }

    /// The environment fields (G-130-R3-01, G-130-R3-02) are visual only and
    /// bounded: each frame size is `MIN_FRAME_PX..=MAX_FRAME_PX`, and a
    /// scenario without UI steps may not set any of them.
    fn validate_environment(&self) -> Result<()> {
        if let Some(viewport) = &self.viewport {
            viewport.check()?;
        }
        let set = [
            ("viewport", self.viewport.is_some()),
            ("theme", self.theme.is_some()),
            ("dir", self.dir.is_some()),
        ];
        if let Some((field, _)) = set.iter().find(|(_, is_set)| *is_set) {
            if !self.requires_ui() {
                anyhow::bail!("`{field}` applies only to scenarios with UI steps");
            }
        }
        Ok(())
    }

    /// The host environment this scenario asks for, or `None` when it sets
    /// none of `viewport`, `theme` and `dir`.
    pub fn environment(&self) -> Option<HostEnvironment> {
        if self.viewport.is_none() && self.theme.is_none() && self.dir.is_none() {
            return None;
        }
        Some(HostEnvironment {
            theme: self.theme,
            dir: self.dir,
            ..HostEnvironment::from(self.viewport)
        })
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

// Why the allow: the mcp-tester binary compiles this module as a separate
// crate (`main.rs` mounts it by path) and never runs a server-less scenario,
// resolves widget files or lists synthetic opens. The library callers are the
// cargo-pmcp runner (130-24) and `cargo pmcp preview --scenarios` (130-29).
// Scoped to this impl block, as `main.rs` does for whole library-only modules.
#[allow(dead_code)]
impl TestScenario {
    /// The first step that needs an MCP server when this scenario runs on
    /// preview, scanning setup, then steps, then cleanup: `(step name,
    /// operation type)`. Such a step runs on preview (its `hosts` is empty or
    /// names `preview`, and it is not a `judge`) and calls a server, per
    /// [`Operation::needs_server`]. `None` for a scenario of widget-form
    /// `ui_open`s and widget operations, which needs no server (G-130-R3-03).
    pub fn server_step(&self) -> Option<(&str, &'static str)> {
        self.sections()
            .into_iter()
            .flat_map(|(_, steps)| steps.iter())
            .find(|step| {
                step_runs_on_preview(&step.hosts, &step.operation) && step.operation.needs_server()
            })
            .map(|step| (step.name.as_str(), step.operation.type_name()))
    }

    /// Every URI widget (it contains `://`, so [`is_widget_path`] is false) of a widget-form
    /// `ui_open` that runs on preview, in setup, steps, then cleanup order.
    /// Such a widget is read through `--widgets-dir` or the MCP server, so a
    /// run with neither refuses the scenario ([`TestScenario::uri_widget_refusal`]).
    /// A widget still holding a `${var}` is yielded too: `test run` skips it
    /// (its value is known only at run time), `preview` (which substitutes
    /// nothing) does not.
    pub fn uri_widgets(&self) -> impl Iterator<Item = &str> {
        self.sections()
            .into_iter()
            .flat_map(|(_, steps)| steps.iter())
            .filter(|step| step_runs_on_preview(&step.hosts, &step.operation))
            .filter_map(|step| match &step.operation {
                Operation::UiOpen {
                    widget: Some(widget),
                    ..
                } if widget.contains("://") => Some(widget.as_str()),
                _ => None,
            })
    }

    /// The refusal of this scenario, loaded from `file`, when it renders the
    /// URI widget `uri` and there is neither `--widgets-dir` nor a server URL.
    pub fn uri_widget_refusal(&self, file: &Path, uri: &str) -> String {
        format!(
            "scenario `{}` ({}) renders `{uri}`, which needs --widgets-dir or a server URL",
            self.name,
            file.display()
        )
    }

    /// Resolve every path-form widget ([`is_widget_path`]) of every section
    /// against `base_dir`, the directory of the scenario file
    /// (G-130-R3-03): a relative path becomes `base_dir.join(path)`, an
    /// absolute path stays, and a URI or a widget holding a `${var}` is left
    /// alone. Every path-form widget must then name an existing file; the
    /// first that does not is the error, naming the resolved path and step.
    pub fn resolve_widget_paths(&mut self, base_dir: &Path) -> std::result::Result<(), String> {
        for step in self
            .setup
            .iter_mut()
            .chain(self.steps.iter_mut())
            .chain(self.cleanup.iter_mut())
        {
            let TestStep {
                name, operation, ..
            } = step;
            let Operation::UiOpen {
                widget: Some(widget),
                ..
            } = operation
            else {
                continue;
            };
            if !is_widget_path(widget) || widget.contains("${") {
                continue;
            }
            let resolved = base_dir.join(widget.as_str());
            if !resolved.is_file() {
                return Err(format!(
                    "widget file {} not found (step `{name}`)",
                    resolved.display()
                ));
            }
            *widget = resolved.to_string_lossy().into_owned();
        }
        Ok(())
    }

    /// Every server-less `ui_open` (the widget form) a preview run renders,
    /// in file order over setup, steps and cleanup, as `(step name, open)`
    /// pairs (G-130-R3-03). Each open is built by [`synthetic_open`], the
    /// conversion the executor uses, so `cargo pmcp preview --scenarios`
    /// delivers a state exactly as a CI run does. Tool-form opens, other
    /// operations and steps whose `hosts` exclude preview are skipped.
    /// Call [`TestScenario::resolve_widget_paths`] first so a path-form widget
    /// names its file; the first open that cannot be built is the error,
    /// naming its step.
    pub fn synthetic_opens(&self) -> std::result::Result<Vec<(String, SyntheticOpen)>, String> {
        let mut opens = Vec::new();
        for step in self.sections().into_iter().flat_map(|(_, steps)| steps) {
            if !step_runs_on_preview(&step.hosts, &step.operation) {
                continue;
            }
            if let Some(open) = synthetic_open(&step.operation) {
                let open = open.map_err(|e| format!("step `{}`: {e}", step.name))?;
                opens.push((step.name.clone(), open));
            }
        }
        Ok(opens)
    }
}

/// The synthetic open a widget-form `ui_open` renders (G-130-R3-03): `None`
/// for any other operation (a tool-form `ui_open` included). The one
/// conversion from a `ui_open` to a [`SyntheticOpen`], shared by the executor
/// and `cargo pmcp preview --scenarios`.
///
/// The delivery is exactly one of `result` (its parts as written),
/// `malformed_result` (verbatim) or `loading`. A path-form widget
/// ([`is_widget_path`]) is read now into [`WidgetSource::Html`] (a read error
/// names the path); any other widget must pass [`check_widget_uri`] and
/// becomes [`WidgetSource::Uri`]. Variables are not substituted here: the
/// executor substitutes them before it calls this.
pub fn synthetic_open(op: &Operation) -> Option<std::result::Result<SyntheticOpen, String>> {
    let Operation::UiOpen {
        widget: Some(widget),
        arguments,
        result,
        malformed_result,
        loading,
        ..
    } = op
    else {
        return None;
    };
    let open = synthetic_delivery(result.as_ref(), malformed_result.as_ref(), *loading).and_then(
        |delivery| {
            Ok(SyntheticOpen {
                source: widget_source(widget)?,
                arguments: arguments.clone(),
                delivery,
            })
        },
    );
    Some(open)
}

/// The delivery a widget-form `ui_open` names: exactly one of `result`
/// (its parts as written), `malformed_result` (verbatim) or `loading`.
fn synthetic_delivery(
    result: Option<&SyntheticResult>,
    malformed: Option<&Value>,
    loading: bool,
) -> std::result::Result<SyntheticDelivery, String> {
    match (result, malformed, loading) {
        (Some(parts), None, false) => serde_json::to_value(parts)
            .map(SyntheticDelivery::Result)
            .map_err(|e| e.to_string()),
        (None, Some(raw), false) => Ok(SyntheticDelivery::Malformed(raw.clone())),
        (None, None, true) => Ok(SyntheticDelivery::Loading),
        _ => Err(
            "the widget form of `ui_open` takes exactly one of result, malformed_result or loading"
                .to_string(),
        ),
    }
}

/// Where a widget-form `ui_open`'s widget comes from: a path-form widget is
/// read now (a read error names the path); any other value must pass
/// [`check_widget_uri`].
fn widget_source(widget: &str) -> std::result::Result<WidgetSource, String> {
    if is_widget_path(widget) {
        return std::fs::read_to_string(widget)
            .map(WidgetSource::Html)
            .map_err(|e| format!("cannot read widget file {widget}: {e}"));
    }
    check_widget_uri(widget)?;
    Ok(WidgetSource::Uri(widget.to_string()))
}

/// A frame size must be `MIN_FRAME_PX..=MAX_FRAME_PX`.
fn check_frame_px(field: &str, px: u32) -> Result<()> {
    if !(MIN_FRAME_PX..=MAX_FRAME_PX).contains(&px) {
        anyhow::bail!("`{field}` is {px}; it must be {MIN_FRAME_PX}..={MAX_FRAME_PX} CSS pixels");
    }
    Ok(())
}

/// The form rules of a `ui_open` step (G-130-R3-03): exactly one of `tool`
/// and `widget`; the delivery fields only in the widget form, and there
/// exactly one of `result`, `malformed_result` or `loading: true`; `widget`
/// a URI whose `ui://app/` name is a plain stem ([`check_widget_uri`]).
fn validate_ui_open(section: &str, step: &TestStep) -> Result<()> {
    let Operation::UiOpen {
        tool,
        widget,
        result,
        malformed_result,
        loading,
        ..
    } = &step.operation
    else {
        return Ok(());
    };
    let name = &step.name;
    let deliveries = [
        ("result", result.is_some()),
        ("malformed_result", malformed_result.is_some()),
        ("loading", *loading),
    ];
    match (tool, widget) {
        (Some(_), None) => match deliveries.iter().find(|(_, given)| *given) {
            Some((field, _)) => anyhow::bail!(
                "{section} step '{name}': `{field}` belongs to the widget form of `ui_open` \
                 (`widget`), not the tool form (`tool`)"
            ),
            None => Ok(()),
        },
        (None, Some(widget)) => {
            synthetic_delivery(result.as_ref(), malformed_result.as_ref(), *loading)
                .map_err(|reason| anyhow::anyhow!("{section} step '{name}': {reason}"))?;
            // A `${var}` is checked after substitution, by the executor.
            if widget.contains("${") || is_widget_path(widget) {
                return Ok(());
            }
            check_widget_uri(widget)
                .map_err(|reason| anyhow::anyhow!("{section} step '{name}': {reason}"))
        },
        _ => anyhow::bail!(
            "{section} step '{name}': `ui_open` takes exactly one of `tool` and `widget`"
        ),
    }
}

/// The rules of a `ui_layout` step (G-130-R3-04): at least one check, every
/// threshold within its range (owner decision 5: each is stated by the step),
/// and a step `viewport` within the frame bounds. Selector names (`target`
/// and each `clamp` target) are checked with every other step's.
fn validate_ui_layout(section: &str, step: &TestStep) -> Result<()> {
    let Operation::UiLayout {
        checks, viewport, ..
    } = &step.operation
    else {
        return Ok(());
    };
    let name = &step.name;
    if checks.is_empty() {
        anyhow::bail!("{section} step '{name}': `ui_layout` needs at least one check in `checks`");
    }
    for check in checks {
        check_layout_threshold(check)
            .map_err(|reason| anyhow::anyhow!("{section} step '{name}': {reason}"))?;
    }
    if let Some(viewport) = viewport {
        viewport
            .check()
            .map_err(|e| anyhow::anyhow!("{section} step '{name}': {e}"))?;
    }
    Ok(())
}

/// A layout check's threshold must lie in its range; the reason otherwise.
fn check_layout_threshold(check: &LayoutCheck) -> std::result::Result<(), String> {
    let (field, value, range) = match check {
        LayoutCheck::TapTargets { min_tap_px } => ("min_tap_px", *min_tap_px, MIN_TAP_PX_RANGE),
        LayoutCheck::Clamp { max_lines, .. } => ("max_lines", *max_lines, MAX_LINES_RANGE),
        _ => return Ok(()),
    };
    if range.contains(&value) {
        Ok(())
    } else {
        Err(format!(
            "`{field}` is {value}; it must be {}..={}",
            range.start(),
            range.end()
        ))
    }
}

/// The URI rule for a widget-form `ui_open`'s `widget` (T-130-100): a URI
/// (it contains `://`), and under `ui://app/` a plain stem of ASCII letters,
/// digits, `.`, `_` and `-` that does not start with `.`, because the preview
/// joins that name onto its widgets directory. Returns the reason on failure.
pub fn check_widget_uri(widget: &str) -> std::result::Result<(), String> {
    if !widget.contains("://") {
        return Err(format!(
            "widget must be a URI or an .html file path (for example `ui://app/<name>` or \
             `widgets/<name>.html`), got '{widget}'"
        ));
    }
    let Some(stem) = widget.strip_prefix("ui://app/") else {
        return Ok(());
    };
    let plain = !stem.is_empty()
        && !stem.starts_with('.')
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if plain {
        Ok(())
    } else {
        Err(format!(
            "widget '{widget}': a `ui://app/` name must be a plain file stem (letters, digits, \
             '.', '_' or '-', not starting with '.')"
        ))
    }
}

/// True when a widget-form `ui_open`'s `widget` is a file path (G-130-R3-03):
/// it has no `://` and names an `.html` or `.htm` file (any case). Such a
/// widget is resolved against its scenario file's directory
/// ([`TestScenario::resolve_widget_paths`]) and rendered from the file's HTML.
pub fn is_widget_path(widget: &str) -> bool {
    if widget.contains("://") {
        return false;
    }
    let lower = widget.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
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
mod tests;
