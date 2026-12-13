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

    /// A visual scenario whose one step is `ui_open` with these YAML fields
    fn with_open(fields: &str) -> TestScenario {
        let yaml = format!(
            "name: v\nselectors:\n  list: '[data-testid=\"list\"]'\nsteps:\n  - name: open it\n    operation: {{ type: ui_open, {fields}, ready: list }}\n"
        );
        serde_yaml::from_str(&yaml).unwrap_or_else(|e| panic!("{yaml}: {e}"))
    }

    fn open_error(fields: &str) -> String {
        with_open(fields).validate().expect_err(fields).to_string()
    }

    #[test]
    fn visual_ui_open_needs_exactly_one_source() {
        for fields in [
            "tool: show, widget: 'ui://app/cards', loading: true",
            "arguments: {}",
        ] {
            let msg = open_error(fields);
            assert!(msg.contains("exactly one of"), "{fields}: {msg}");
            assert!(msg.contains("'open it'"), "{fields}: {msg}");
        }
        with_open("tool: show").validate().expect("the tool form");
        with_open("widget: 'ui://app/cards', loading: true")
            .validate()
            .expect("the widget form");
    }

    #[test]
    fn visual_ui_open_widget_needs_one_delivery() {
        let rule = "exactly one of result, malformed_result or loading";
        for fields in [
            "widget: 'ui://app/cards'",
            "widget: 'ui://app/cards', result: { structuredContent: {} }, loading: true",
            "widget: 'ui://app/cards', result: {}, malformed_result: 1",
            "widget: 'ui://app/cards', malformed_result: 'x', loading: true",
        ] {
            let msg = open_error(fields);
            assert!(msg.contains(rule), "{fields}: {msg}");
            assert!(msg.contains("'open it'"), "{fields}: {msg}");
        }
        for fields in [
            "widget: 'ui://app/cards', result: { structuredContent: { items: [] } }",
            "widget: 'ui://app/cards', malformed_result: [1, 2]",
            "widget: 'ui://app/cards', loading: true",
        ] {
            with_open(fields)
                .validate()
                .unwrap_or_else(|e| panic!("{fields}: {e}"));
        }
    }

    #[test]
    fn visual_ui_open_tool_form_rejects_delivery_fields() {
        for (fields, field) in [
            ("tool: show, result: { structuredContent: {} }", "`result`"),
            ("tool: show, malformed_result: 1", "`malformed_result`"),
            ("tool: show, loading: true", "`loading`"),
        ] {
            let msg = open_error(fields);
            assert!(msg.contains(field), "{fields}: {msg}");
            assert!(msg.contains("'open it'"), "{fields}: {msg}");
        }
    }

    #[test]
    fn visual_ui_open_app_widget_name_is_a_plain_stem() {
        for widget in [
            "ui://app/../secret",
            "ui://app/a/b",
            "ui://app/.hidden",
            "ui://app/",
        ] {
            let msg = open_error(&format!("widget: '{widget}', loading: true"));
            assert!(msg.contains("plain file stem"), "{widget}: {msg}");
            assert!(msg.contains("'open it'"), "{widget}: {msg}");
        }
        for widget in ["ui://app/episode-card_2", "ui://other/x"] {
            with_open(&format!("widget: '{widget}', loading: true"))
                .validate()
                .unwrap_or_else(|e| panic!("{widget}: {e}"));
        }
        let msg = open_error("widget: cards, loading: true");
        assert!(msg.contains("widget must be a URI"), "{msg}");
    }

    #[test]
    fn visual_ui_open_tool_form_serializes_unchanged() {
        let scenario = w6_w8();
        let open = scenario
            .setup
            .iter()
            .find(|s| matches!(s.operation, Operation::UiOpen { .. }))
            .expect("W6-W8 has a setup ui_open");
        let json = serde_json::to_value(&open.operation).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["arguments", "ready", "tool", "type"], "{json}");

        let widget = with_open(
            "widget: 'ui://app/cards', arguments: { q: rust }, result: { structuredContent: { items: [a] }, content: [{ type: text, text: hi }], _meta: { k: 1 }, isError: true }",
        );
        let op = &widget.steps[0].operation;
        let json = serde_json::to_value(op).unwrap();
        assert_eq!(
            json["result"],
            serde_json::json!({
                "structuredContent": {"items": ["a"]},
                "content": [{"type": "text", "text": "hi"}],
                "_meta": {"k": 1},
                "isError": true
            })
        );
        assert!(
            json.get("tool").is_none() && json.get("loading").is_none(),
            "{json}"
        );
        let back: Operation = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), json, "round trip");
    }

    #[test]
    fn visual_needs_server() {
        let widget_only = r#"
name: widget only
selectors:
  list: '[data-testid="list"]'
setup:
  - name: open
    operation: { type: ui_open, widget: 'ui://app/cards', loading: true, ready: list }
steps:
  - name: tap
    operation: { type: ui_tap, target: list }
  - name: states
    operation: { type: ui_observe_states, target: list, attr: data-state }
  - name: attr
    operation: { type: ui_observe_attr, target: list, attr: data-state }
  - name: text
    operation: { type: ui_observe_text, target: list }
  - name: ask
    operation: { type: judge, question: ok? }
  - name: pause
    operation: { type: wait, seconds: 0.1 }
  - name: say
    operation: { type: model_turn, say: hi }
  - name: elsewhere
    hosts: [chatgpt]
    operation: { type: tool_call, tool: t }
"#;
        let scenario: TestScenario = serde_yaml::from_str(widget_only).unwrap();
        scenario.validate().expect("valid");
        assert_eq!(scenario.server_step(), None);

        for (op, kind) in [
            ("{ type: tool_call, tool: t }", "tool_call"),
            ("{ type: list_tools }", "list_tools"),
            ("{ type: read_resource, uri: 'ui://x' }", "read_resource"),
            ("{ type: custom, method: ping }", "custom"),
            ("{ type: ui_open, tool: show, ready: list }", "ui_open"),
            (
                "{ type: model_turn, say: hi, preview_script: [{ tool: t }] }",
                "model_turn",
            ),
        ] {
            let yaml = format!(
                "{widget_only}  - name: needs it\n    hosts: [preview]\n    operation: {op}\n"
            );
            let scenario: TestScenario = serde_yaml::from_str(&yaml).unwrap();
            assert_eq!(scenario.server_step(), Some(("needs it", kind)), "{op}");
        }
        assert_eq!(
            w6_w8().server_step(),
            Some(("Show the shortlist", "ui_open"))
        );
    }

    /// `uri_widgets` yields each preview-run widget-form URI widget in
    /// setup, steps, cleanup order, `${var}` ones included; path widgets,
    /// tool-form opens and steps whose `hosts` exclude preview are skipped.
    /// `uri_widget_refusal` names the scenario, the file and the widget.
    #[test]
    fn visual_uri_widgets_order_and_refusal() {
        let yaml = r#"
name: uris
selectors:
  list: '[data-testid="list"]'
setup:
  - name: path
    operation: { type: ui_open, widget: card.html, loading: true, ready: list }
steps:
  - name: var
    operation: { type: ui_open, widget: 'ui://other/${w}', loading: true, ready: list }
  - name: elsewhere
    hosts: [chatgpt]
    operation: { type: ui_open, widget: 'ui://app/skip', loading: true, ready: list }
  - name: tool
    operation: { type: ui_open, tool: show, ready: list }
cleanup:
  - name: plain
    operation: { type: ui_open, widget: 'ui://app/cards', loading: true, ready: list }
"#;
        let scenario: TestScenario = serde_yaml::from_str(yaml).unwrap();
        scenario.validate().expect("valid");
        let uris: Vec<&str> = scenario.uri_widgets().collect();
        assert_eq!(uris, ["ui://other/${w}", "ui://app/cards"]);
        assert_eq!(
            scenario.uri_widget_refusal(Path::new("s.yaml"), "ui://app/cards"),
            "scenario `uris` (s.yaml) renders `ui://app/cards`, which needs --widgets-dir or \
             a server URL"
        );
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

    /// G-130-R3-03 (130-24): a `widget` without `://` is a path to an
    /// `.html` / `.htm` file; anything else is neither form.
    #[test]
    fn visual_ui_open_widget_path_form() {
        for widget in [
            "card.html",
            "widgets/card.htm",
            "/tmp/x/card.html",
            "w/Card.HTML",
        ] {
            with_open(&format!("widget: '{widget}', loading: true"))
                .validate()
                .unwrap_or_else(|e| panic!("{widget}: {e}"));
            assert!(is_widget_path(widget), "{widget}");
        }
        for widget in ["card.txt", ""] {
            let msg = open_error(&format!("widget: '{widget}', loading: true"));
            assert!(
                msg.contains("widget must be a URI or an .html file path"),
                "{widget}: {msg}"
            );
            assert!(!is_widget_path(widget), "{widget}");
        }
        assert!(!is_widget_path("ui://app/card.html"));
    }

    /// G-130-R3-03 (130-24): relative widget paths resolve against the
    /// scenario's directory in every section; absolute paths and URIs stay;
    /// a missing file is an error naming the resolved path.
    #[test]
    fn visual_resolve_widget_paths() {
        let base = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(base.path().join("widgets")).expect("mkdir");
        let card = base.path().join("widgets/card.html");
        std::fs::write(&card, "<p>card</p>").expect("write card");
        let absolute = card.display().to_string();
        let open = |name: &str, widget: &str| {
            format!(
                "  - name: {name}\n    operation: {{ type: ui_open, widget: '{widget}', loading: true, ready: list }}\n"
            )
        };
        let yaml = format!(
            "name: v\nselectors:\n  list: '[data-testid=\"list\"]'\nsetup:\n{}steps:\n{}{}cleanup:\n{}",
            open("s", "widgets/card.html"),
            open("m", &absolute),
            open("u", "ui://app/card"),
            open("c", "widgets/card.html"),
        );
        let mut scenario: TestScenario = serde_yaml::from_str(&yaml).expect("parse");
        scenario.validate().expect("valid");
        scenario
            .resolve_widget_paths(base.path())
            .expect("all files exist");
        let widgets: Vec<String> = [&scenario.setup, &scenario.steps, &scenario.cleanup]
            .into_iter()
            .flatten()
            .map(|step| match &step.operation {
                Operation::UiOpen {
                    widget: Some(w), ..
                } => w.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        let resolved = base.path().join("widgets/card.html").display().to_string();
        assert_eq!(
            widgets,
            [
                resolved.clone(),
                absolute.clone(),
                "ui://app/card".to_string(),
                resolved
            ]
        );

        let mut missing: TestScenario = serde_yaml::from_str(&yaml.replace(
            "  - name: c\n    operation: { type: ui_open, widget: 'widgets/card.html'",
            "  - name: c\n    operation: { type: ui_open, widget: 'widgets/gone.html'",
        ))
        .expect("parse");
        let err = missing
            .resolve_widget_paths(base.path())
            .expect_err("a missing file");
        let gone = base.path().join("widgets/gone.html").display().to_string();
        assert!(err.contains(&gone), "{err}");
        assert!(err.contains("not found"), "{err}");
        assert!(err.contains("`c`"), "{err}");
    }

    /// A UI scenario (one widget-form `ui_open` of the probe) with `extra`
    /// top-level YAML lines, parsed and validated.
    fn env_ui_scenario(extra: &str) -> std::result::Result<TestScenario, String> {
        let yaml = format!(
            "name: Env\n{extra}\nselectors:\n  probe: '[data-testid=\"probe\"][data-rendered]'\n\
             steps:\n  - name: open\n    operation:\n      type: ui_open\n      \
             widget: ui://app/probe\n      result: {{ structuredContent: {{}} }}\n      \
             ready: probe\n"
        );
        let scenario: TestScenario =
            serde_yaml::from_str(&yaml).map_err(|e| format!("parse: {e}"))?;
        scenario
            .validate()
            .map_err(|e| format!("validate: {e:#}"))?;
        Ok(scenario)
    }

    /// G-130-R3-01/02 (130-25): `viewport`, `theme` and `dir` validate within
    /// their bounds and closed sets, and fail outside them naming the field.
    #[test]
    fn visual_environment_fields_validate() {
        for ok in [
            "viewport: { width: 320 }",
            "viewport: { width: 100, height: 4096 }",
            "theme: dark",
            "theme: light",
            "dir: rtl",
            "dir: ltr",
            "viewport: { width: 320 }\ntheme: dark\ndir: rtl",
        ] {
            env_ui_scenario(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for (bad, field) in [
            ("viewport: { width: 99 }", "viewport.width"),
            ("viewport: { width: 4097 }", "viewport.width"),
            ("viewport: { width: 320, height: 50 }", "viewport.height"),
            ("viewport: { height: 320 }", "width"),
            ("viewport: { width: 320, depth: 2 }", "depth"),
            ("theme: blue", "theme"),
            ("dir: up", "dir"),
        ] {
            let err = env_ui_scenario(bad).expect_err(bad);
            assert!(err.contains(field), "{bad}: {err}");
        }
        let err = env_ui_scenario("viewport: { width: 99 }").unwrap_err();
        assert!(err.contains("100..=4096"), "{err}");
    }

    /// G-130-R3-01/02 (130-25): the environment fields are visual-only.
    #[test]
    fn visual_environment_fields_need_ui() {
        for (extra, field) in [
            ("viewport: { width: 320 }", "viewport"),
            ("theme: dark", "theme"),
            ("dir: rtl", "dir"),
        ] {
            let yaml = format!(
                "name: JSON only\n{extra}\nsteps:\n  - name: Call echo\n    operation:\n      \
                 type: tool_call\n      tool: echo\n      arguments: {{ message: hi }}\n"
            );
            let scenario: TestScenario = serde_yaml::from_str(&yaml).expect(extra);
            let err = format!("{:#}", scenario.validate().expect_err(extra));
            assert!(
                err.contains("applies only to scenarios with UI steps"),
                "{extra}: {err}"
            );
            assert!(err.contains(field), "{extra}: {err}");
        }
    }

    /// G-130-R3-01/02 (130-25): a scenario without the fields serializes
    /// without them and has no environment; one with all three round-trips.
    #[test]
    fn visual_environment_absent_not_serialized() {
        let scenario = w6_w8();
        assert_eq!(scenario.environment(), None);
        let json = serde_json::to_value(&scenario).unwrap();
        for key in ["viewport", "theme", "dir"] {
            assert!(json.get(key).is_none(), "{key} must not be emitted");
        }
        let all = env_ui_scenario("viewport: { width: 320, height: 640 }\ntheme: dark\ndir: rtl")
            .expect("all three");
        let json = serde_json::to_value(&all).unwrap();
        assert_eq!(
            json["viewport"],
            serde_json::json!({"width": 320, "height": 640})
        );
        assert_eq!(json["theme"], "dark");
        assert_eq!(json["dir"], "rtl");
        let back: TestScenario =
            serde_yaml::from_str(&serde_yaml::to_string(&all).unwrap()).expect("round-trip");
        assert_eq!(back.environment(), all.environment());
        assert_eq!(
            all.environment(),
            Some(crate::visual_core::HostEnvironment {
                width: Some(320),
                height: Some(640),
                theme: Some(Theme::Dark),
                dir: Some(TextDirection::Rtl),
            })
        );
        let width_only = env_ui_scenario("viewport: { width: 320 }").expect("width only");
        let json = serde_json::to_value(&width_only).unwrap();
        assert_eq!(json["viewport"], serde_json::json!({"width": 320}));
        assert_eq!(
            width_only.environment(),
            Some(crate::visual_core::HostEnvironment {
                width: Some(320),
                ..Default::default()
            })
        );
    }

    /// A UI scenario that opens the probe and then runs one `ui_layout` step
    /// whose operation body is `layout` (YAML flow-map contents), parsed and
    /// validated.
    fn layout_scenario(layout: &str) -> std::result::Result<TestScenario, String> {
        let yaml = format!(
            "name: Layout\nselectors:\n  probe: '[data-testid=\"probe\"]'\n  \
             title: '[data-testid=\"title\"]'\nsteps:\n  - name: open\n    operation:\n      \
             type: ui_open\n      widget: ui://app/probe\n      \
             result: {{ structuredContent: {{}} }}\n      ready: probe\n  \
             - name: layout\n    operation: {{ type: ui_layout, {layout} }}\n"
        );
        let scenario: TestScenario =
            serde_yaml::from_str(&yaml).map_err(|e| format!("parse: {e}"))?;
        scenario
            .validate()
            .map_err(|e| format!("validate: {e:#}"))?;
        Ok(scenario)
    }

    /// G-130-R3-04 (130-27): a `ui_layout` step parses, is a UI step named
    /// `ui_layout`, needs at least one known check, and its `target` must be
    /// a selector name like any other.
    #[test]
    fn visual_ui_layout_parses_and_validates() {
        let scenario = layout_scenario("checks: [{ check: root_overflow }]").expect("valid");
        let op = &scenario.steps[1].operation;
        assert!(op.is_ui());
        assert_eq!(op.type_name(), "ui_layout");
        assert!(!op.needs_server());
        assert_eq!(serde_json::to_value(op).unwrap()["type"], "ui_layout");
        let Operation::UiLayout { checks, target, .. } = op else {
            panic!("a ui_layout, got {op:?}");
        };
        assert_eq!(checks, &vec![LayoutCheck::RootOverflow {}]);
        assert_eq!(target, &None);

        layout_scenario("target: probe, checks: [{ check: root_overflow }]")
            .expect("a known target");
        let err = layout_scenario("checks: []").expect_err("empty checks");
        assert!(err.contains("at least one check"), "{err}");
        let err = layout_scenario("checks: [{ check: bogus }]").expect_err("unknown check");
        assert!(err.contains("bogus"), "{err}");
        let err = layout_scenario("target: nope, checks: [{ check: root_overflow }]")
            .expect_err("unknown target");
        assert!(
            err.contains("selector 'nope' is not defined in `selectors`"),
            "{err}"
        );
        let err = layout_scenario("checks: [{ check: root_overflow, depth: 2 }]")
            .expect_err("an unknown field of a check");
        assert!(err.contains("depth"), "{err}");
    }

    /// G-130-R3-04 (130-27): every threshold is stated by the step (owner
    /// decision 5): a missing one fails naming the field, and each must lie in
    /// its range; a clamp target must be a selector name.
    #[test]
    fn visual_layout_thresholds_are_explicit() {
        for (bad, field) in [
            ("checks: [{ check: tap_targets }]", "min_tap_px"),
            ("checks: [{ check: clamp, target: title }]", "max_lines"),
            ("checks: [{ check: clamp, max_lines: 2 }]", "target"),
            (
                "checks: [{ check: tap_targets, min_tap_px: 0 }]",
                "min_tap_px",
            ),
            (
                "checks: [{ check: tap_targets, min_tap_px: 201 }]",
                "min_tap_px",
            ),
            (
                "checks: [{ check: clamp, target: title, max_lines: 0 }]",
                "max_lines",
            ),
            (
                "checks: [{ check: clamp, target: title, max_lines: 101 }]",
                "max_lines",
            ),
            (
                "checks: [{ check: clamp, target: nope, max_lines: 2 }]",
                "'nope'",
            ),
            (
                "checks: [{ check: interactive_visible, min_tap_px: 24 }]",
                "min_tap_px",
            ),
        ] {
            let err = layout_scenario(bad).expect_err(bad);
            assert!(err.contains(field), "{bad}: {err}");
        }
        let err = layout_scenario("checks: [{ check: tap_targets, min_tap_px: 201 }]").unwrap_err();
        assert!(err.contains("1..=200"), "{err}");
        let err = layout_scenario("checks: [{ check: clamp, target: title, max_lines: 101 }]")
            .unwrap_err();
        assert!(err.contains("1..=100"), "{err}");
        let all = layout_scenario(
            "checks: [{ check: root_overflow }, { check: interactive_visible }, \
             { check: tap_targets, min_tap_px: 1 }, { check: tap_targets, min_tap_px: 200 }, \
             { check: clamp, target: title, max_lines: 1 }, \
             { check: clamp, target: title, max_lines: 100 }, { check: accessible_names }]",
        )
        .expect("every check within range");
        let Operation::UiLayout { checks, .. } = &all.steps[1].operation else {
            panic!("a ui_layout");
        };
        assert_eq!(checks.len(), 7);
        assert_eq!(
            checks[4],
            LayoutCheck::Clamp {
                target: "title".into(),
                max_lines: 1
            }
        );
    }

    /// G-130-R3-04 (130-27): a step `viewport` uses the scenario bounds
    /// (`MIN_FRAME_PX..=MAX_FRAME_PX`) for its width and height.
    #[test]
    fn visual_layout_step_viewport_bounds() {
        for ok in [
            "viewport: { width: 100 }",
            "viewport: { width: 4096 }",
            "viewport: { width: 320, height: 100 }",
            "viewport: { width: 320, height: 4096 }",
        ] {
            let layout = format!("{ok}, checks: [{{ check: root_overflow }}]");
            layout_scenario(&layout).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for (bad, field) in [
            ("viewport: { width: 99 }", "viewport.width"),
            ("viewport: { width: 4097 }", "viewport.width"),
            ("viewport: { width: 320, height: 99 }", "viewport.height"),
            ("viewport: { width: 320, height: 4097 }", "viewport.height"),
            ("viewport: { height: 320 }", "width"),
        ] {
            let layout = format!("{bad}, checks: [{{ check: root_overflow }}]");
            let err = layout_scenario(&layout).expect_err(bad);
            assert!(err.contains(field), "{bad}: {err}");
        }
        let err = layout_scenario("viewport: { width: 99 }, checks: [{ check: root_overflow }]")
            .unwrap_err();
        assert!(err.contains("100..=4096"), "{err}");
    }

    /// The shipped Podcast Coach episode-states scenario (cargo-pmcp's
    /// fixture, read at run time).
    fn episode_states_path() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../cargo-pmcp/examples/fixtures/visual/episode-states.visual.yaml")
    }

    /// G-130-R3-03 (130-29): `synthetic_opens` lists every server-less
    /// `ui_open` in file order, labelled by step name; tool-form opens and
    /// other steps are skipped; a path-form widget yields its file's HTML;
    /// an open that cannot be built names its step.
    #[test]
    fn visual_synthetic_opens_lists_server_less_opens() {
        let path = episode_states_path();
        let mut scenario = TestScenario::from_yaml_file(&path).expect("parse episode-states");
        scenario.validate().expect("a valid scenario");
        scenario
            .resolve_widget_paths(path.parent().expect("a parent dir"))
            .expect("resolve widget paths");
        let opens = scenario.synthetic_opens().expect("build the opens");
        let names: Vec<&str> = opens.iter().map(|(name, _)| name.as_str()).collect();
        let expected: Vec<&str> = scenario
            .steps
            .iter()
            .filter(|s| matches!(s.operation, Operation::UiOpen { .. }))
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(opens.len(), 11, "{names:?}");
        assert_eq!(names, expected, "file order, labelled by step name");
        assert_eq!(names[0], "1 open a long title");
        for (name, open) in &opens {
            assert_eq!(
                open.source,
                WidgetSource::Uri("ui://app/episode".into()),
                "{name}"
            );
        }
        assert_eq!(
            opens[8].1.delivery,
            SyntheticDelivery::Malformed(serde_json::json!({ "structuredContent": "oops" }))
        );
        assert_eq!(opens[10].1.delivery, SyntheticDelivery::Loading);
        assert_eq!(
            opens[10].1.arguments,
            serde_json::json!({ "query": "rust podcasts" })
        );
        let SyntheticDelivery::Result(failed) = &opens[9].1.delivery else {
            panic!("step 10 is a result: {:?}", opens[9]);
        };
        assert_eq!(failed["isError"], serde_json::json!(true));

        // Mixed: a tool-form open and a tap are skipped; a path-form widget
        // resolved against the file's directory yields the file's HTML.
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("card.html"), "<main>card</main>").expect("write card");
        let yaml = r#"
name: mixed
selectors: { list: '[data-testid="list"]' }
steps:
  - name: tool open
    operation: { type: ui_open, tool: show, ready: list }
  - name: tap
    operation: { type: ui_tap, target: list }
  - name: file open
    operation: { type: ui_open, widget: card.html, result: { structuredContent: { n: 1 } }, ready: list }
"#;
        let mut mixed: TestScenario = serde_yaml::from_str(yaml).expect("parse mixed");
        mixed.validate().expect("a valid mixed scenario");
        mixed.resolve_widget_paths(dir.path()).expect("resolve");
        let opens = mixed.synthetic_opens().expect("build the opens");
        assert_eq!(opens.len(), 1, "{opens:?}");
        assert_eq!(opens[0].0, "file open");
        assert_eq!(
            opens[0].1.source,
            WidgetSource::Html("<main>card</main>".into())
        );
        assert_eq!(
            opens[0].1.delivery,
            SyntheticDelivery::Result(serde_json::json!({ "structuredContent": { "n": 1 } }))
        );

        // An unsubstituted variable cannot name a widget for preview; the
        // error names the step.
        let yaml = r#"
name: variable widget
selectors: { list: '[data-testid="list"]' }
steps:
  - name: var open
    operation: { type: ui_open, widget: 'ui://app/${w}', loading: true, ready: list }
"#;
        let var: TestScenario = serde_yaml::from_str(yaml).expect("parse");
        let err = var.synthetic_opens().expect_err("a variable widget");
        assert!(err.contains("var open"), "{err}");
    }
}
