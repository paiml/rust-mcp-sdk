//! The always-compiled half of visual scenario execution (Phase 130).
//!
//! This module defines the browser-driver seam ([`UiDriver`]), the per-step
//! status vocabulary ([`StepStatus`], D-03), the shared bridge-log schema
//! ([`LogEntry`], [`BridgeLogSlice`]), the run report ([`ScenarioRunReport`],
//! D-14) and every decision the visual runner makes that can be a pure
//! function: selector resolution and the exactly-one rule, which steps run on
//! preview, the bridge observation shape and the exit code (D-16).
//!
//! It names no browser crate (D-05): a Chrome driver implements [`UiDriver`]
//! elsewhere, behind a cargo feature, and this crate's default build compiles
//! the seam without it. Futures are boxed ([`UiFuture`]) so that the trait is
//! object safe without an `async-trait` dependency.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use crate::assertions::SubstitutionMode;
use crate::scenario::{Operation, ScenarioResult, TextDirection, Theme, Viewport};

/// The boxed future every [`UiDriver`] method returns.
pub type UiFuture<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

/// Where a tap landed, in CSS pixels of the widget frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TapPoint {
    /// Horizontal position
    pub x: f64,
    /// Vertical position
    pub y: f64,
}

/// The JSON-RPC shape of one bridge-log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// Carries an `id` and a `method`
    Request,
    /// Carries an `id` and a `result` or `error`
    Response,
    /// Carries a `method` and no `id`
    Notification,
}

/// One message that crossed the host/widget bridge.
///
/// This is the ONE bridge-log schema shared by mcp-tester (this module), the
/// mcp-preview host page's automation API and the Chrome driver. Decisions
/// read `method`, never `label`, which is display text only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Monotonically increasing per page, never reused
    pub seq: u64,
    /// Page-clock time in milliseconds
    pub t: u64,
    /// Widget document generation; the host increments it on every `srcdoc` load
    pub epoch: u64,
    /// True for widget-to-host traffic
    pub incoming: bool,
    /// Request, response or notification
    pub kind: EntryKind,
    /// The JSON-RPC id, or `None`
    #[serde(default)]
    pub id: Option<Value>,
    /// The protocol method; on a response, the method of the request it
    /// answers when the host knows it
    #[serde(default)]
    pub method: Option<String>,
    /// Display text only; no decision reads it
    #[serde(default)]
    pub label: Option<String>,
    /// The message itself
    #[serde(default)]
    pub raw: Value,
}

/// A read of the bridge log from some `seq` onward.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BridgeLogSlice {
    /// Entries at or after the requested `seq`, in `seq` order
    pub entries: Vec<LogEntry>,
    /// Entries at or after the requested `seq` that the host evicted from its
    /// capped buffer
    #[serde(default)]
    pub dropped: u64,
    /// The `seq` the next entry will carry
    pub next_seq: u64,
}

/// The browser primitives a visual scenario needs.
///
/// Implementations live outside this crate's default build (D-05). Every
/// method returns a boxed future so that the trait is object safe; the
/// executor borrows a driver as `&mut dyn UiDriver`.
pub trait UiDriver: Send {
    /// Call `tool` so that its widget renders, then wait, IN THE NEW widget
    /// document, until exactly one element matches `ready_css`. When the
    /// timeout ends, fail with a [`SelectorError`] of kind
    /// [`SelectorErrorKind::NotFound`] or [`SelectorErrorKind::Ambiguous`].
    /// When the host finished the call without loading a new widget
    /// document, fail at once with kind [`SelectorErrorKind::NotFound`].
    ///
    /// `ready_css` is checked only here and in a [`UiDriver::host_call`] that
    /// loads a new document: every later operation acts on the live widget
    /// document without re-checking it, so a widget that changes view keeps
    /// working.
    fn open<'a>(
        &'a mut self,
        tool: &'a str,
        arguments: &'a Value,
        ready_css: &'a str,
    ) -> UiFuture<'a, ()>;

    /// How many elements of the widget document match `css`. Fails with a
    /// [`SelectorError`] of kind [`SelectorErrorKind::Syntax`] when the
    /// browser rejects the CSS.
    fn count<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, usize>;

    /// Tap the one element matching `css`, then settle (D-04).
    fn tap<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, TapPoint>;

    /// Every value `attr` took on the element since the step began.
    fn states<'a>(&'a mut self, css: &'a str, attr: &'a str) -> UiFuture<'a, Vec<Value>>;

    /// The current value of `attr` on the element (`null` when absent).
    fn attr<'a>(&'a mut self, css: &'a str, attr: &'a str) -> UiFuture<'a, Value>;

    /// The trimmed text content of the element.
    fn text<'a>(&'a mut self, css: &'a str) -> UiFuture<'a, String>;

    /// The bridge log from `since_seq` onward, across every epoch.
    fn bridge_log(&mut self, since_seq: u64) -> UiFuture<'_, BridgeLogSlice>;

    /// A host-initiated tool call (what a model would do), then settle.
    ///
    /// When the call loads a new widget document, the `ready` of the last
    /// successful [`UiDriver::open`] must match exactly once in it; when it
    /// loads none (a tool with no widget, an error result), the current
    /// widget stays in use and later operations keep working.
    fn host_call<'a>(&'a mut self, tool: &'a str, arguments: &'a Value) -> UiFuture<'a, ()>;

    /// True whenever a widget document exists in the host, including after
    /// an [`UiDriver::open`] whose `ready` matched zero or several elements,
    /// so a failing `open` still gets its evidence (D-15).
    fn has_frame(&mut self) -> UiFuture<'_, bool>;

    /// Mark the start of a step: returns the cursor to pass to
    /// [`UiDriver::bridge_log`], which is the host's `lastSeq()`. mcp-preview's
    /// `since` is exclusive: it returns the entries whose `seq` is greater than
    /// the cursor.
    fn begin_step(&mut self) -> UiFuture<'_, u64>;

    /// Write evidence for a step into `dir` (screenshot, DOM, the bridge-log
    /// slice since `since_seq`, and the target's state history when
    /// `target_css` is given). Returns the paths written.
    fn capture_evidence<'a>(
        &'a mut self,
        dir: &'a Path,
        target_css: Option<&'a str>,
        since_seq: u64,
    ) -> UiFuture<'a, Vec<PathBuf>>;

    /// Render a widget and hand it a tool result WITHOUT calling a tool
    /// (G-130-R3-03): the host loads `spec.source`, delivers `spec.arguments`
    /// as the tool input and then `spec.delivery`, through the same code
    /// that delivers a host-run tool result. Then wait, IN THE NEW widget
    /// document, until exactly one element matches `ready_css`, exactly as
    /// [`UiDriver::open`] does: when the timeout ends, fail with a
    /// [`SelectorError`] of kind [`SelectorErrorKind::NotFound`] or
    /// [`SelectorErrorKind::Ambiguous`]; when the host loaded no new widget
    /// document, fail at once with kind [`SelectorErrorKind::NotFound`].
    ///
    /// The default implementation refuses: a driver that cannot render a
    /// synthetic result keeps compiling and fails the step that asks for one.
    fn open_synthetic<'a>(
        &'a mut self,
        spec: &'a SyntheticOpen,
        ready_css: &'a str,
    ) -> UiFuture<'a, ()> {
        let _ = (spec, ready_css);
        Box::pin(async { Err(anyhow::anyhow!(NO_SYNTHETIC_RESULTS)) })
    }

    /// Set the host environment the widget runs in (G-130-R3-01,
    /// G-130-R3-02): the frame width and height a host gives its iframe, the
    /// theme and the text direction. It applies to the widget open now (live,
    /// without reloading it) and to every widget opened later in the same
    /// host page. See [`HostEnvironment`] for what each field means when it
    /// is absent.
    ///
    /// The default implementation refuses: a driver that cannot set the
    /// environment keeps compiling and fails a scenario that asks for one.
    fn set_environment<'a>(&'a mut self, env: &'a HostEnvironment) -> UiFuture<'a, ()> {
        let _ = env;
        Box::pin(async { Err(anyhow::anyhow!(NO_HOST_ENVIRONMENT)) })
    }

    /// Run the layout checks of `spec` inside the live widget document
    /// (G-130-R3-04), read-only, over the one element `scope_css` matches, or
    /// over the whole document when it is `None`. Answers
    /// `{width, height, count, findings, truncated}`: the frame's inner size
    /// in CSS pixels, how many findings were found, the first ones (each
    /// `{check, element, detail, measured, limit}`, `measured` and `limit`
    /// numbers) and whether some were left out. A scope that matches nothing
    /// fails with a [`SelectorError`] of kind [`SelectorErrorKind::NotFound`].
    ///
    /// The default implementation refuses: a driver that cannot check layout
    /// keeps compiling and fails the step that asks for it.
    fn layout<'a>(
        &'a mut self,
        scope_css: Option<&'a str>,
        spec: &'a LayoutSpec,
    ) -> UiFuture<'a, Value> {
        let _ = (scope_css, spec);
        Box::pin(async { Err(anyhow::anyhow!(NO_LAYOUT_CHECKS)) })
    }
}

/// The refusal of a [`UiDriver`] that cannot check layout.
pub const NO_LAYOUT_CHECKS: &str = "this UI driver cannot check layout";

/// The checks a `ui_layout` step hands to [`UiDriver::layout`], resolved:
/// each is the JSON the in-frame script reads (`{"check": "root_overflow"}`,
/// and for a check that names a target, its CSS instead of the name).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LayoutSpec {
    /// The resolved checks, in step order
    pub checks: Vec<Value>,
}

/// The refusal of a [`UiDriver`] that cannot render a synthetic result.
pub const NO_SYNTHETIC_RESULTS: &str = "this UI driver cannot render a synthetic result";

/// The refusal of a [`UiDriver`] that cannot set the host environment.
pub const NO_HOST_ENVIRONMENT: &str = "this UI driver cannot set the host environment";

/// The environment a host gives a widget (G-130-R3-01, G-130-R3-02), as
/// [`UiDriver::set_environment`] applies it.
///
/// Serialized for the host page's `automation.setEnvironment(env)`:
///
/// - `width` and `height` are ALWAYS present. A number is the frame size in
///   CSS pixels, the way a host constrains its iframe; `null` means no size:
///   the frame fills its container's width (or height), as it does by default.
/// - `theme` (`light` or `dark`) and `dir` (`ltr` or `rtl`) are present only
///   when set; an absent key leaves the host's current value as it is.
///
/// The width the frame gets is also reported to the widget as the host
/// context's `containerDimensions`. Real hosts' values are unmeasured, so no
/// width here claims to match claude.ai or ChatGPT.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HostEnvironment {
    /// The frame width in CSS pixels; `None` fills the container
    pub width: Option<u32>,
    /// The frame height in CSS pixels; `None` fills the container
    pub height: Option<u32>,
    /// `light` or `dark`; `None` leaves the theme as it is
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
    /// `ltr` or `rtl`; `None` leaves the direction as it is
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<TextDirection>,
}

/// The frame size `viewport` asks for (`None`: no size, the frame fills its
/// container), leaving the theme and direction as they are.
impl From<Option<Viewport>> for HostEnvironment {
    fn from(viewport: Option<Viewport>) -> Self {
        Self {
            width: viewport.map(|v| v.width),
            height: viewport.and_then(|v| v.height),
            ..Self::default()
        }
    }
}

impl HostEnvironment {
    /// The first field the host did not apply, compared with `got` (the
    /// host's `automation.environment()` after the change):
    /// `(key, asked, got)`. `width` and `height` are always compared (`null`
    /// asks for no size); `theme` and `dir` only when set.
    pub fn mismatch(&self, got: &Value) -> Option<(&'static str, Value, Value)> {
        let asked = [
            ("width", Some(json!(self.width))),
            ("height", Some(json!(self.height))),
            ("theme", self.theme.as_ref().map(|t| json!(t))),
            ("dir", self.dir.as_ref().map(|d| json!(d))),
        ];
        asked.into_iter().find_map(|(key, want)| {
            let want = want?;
            let have = got.get(key).cloned().unwrap_or(Value::Null);
            (want != have).then_some((key, want, have))
        })
    }
}

/// The widget a synthetic open renders.
#[derive(Debug, Clone, PartialEq)]
pub enum WidgetSource {
    /// A resource URI the host reads (`ui://app/{name}` reads `widgets_dir`)
    Uri(String),
    /// The widget document itself
    Html(String),
}

/// What a synthetic open delivers after the tool input.
#[derive(Debug, Clone, PartialEq)]
pub enum SyntheticDelivery {
    /// The parts a server returns (`structuredContent`, `content`, `_meta`,
    /// `isError`); the host builds the tool-result params from them with the
    /// rule it applies to a host-run result
    Result(Value),
    /// A value sent verbatim as the tool-result params
    Malformed(Value),
    /// No tool result at all: the widget stays in its loading state
    Loading,
}

impl SyntheticDelivery {
    /// The delivery's name in the host spec and the step observation:
    /// `result`, `malformed` or `loading`
    pub fn name(&self) -> &'static str {
        match self {
            Self::Result(_) => "result",
            Self::Malformed(_) => "malformed",
            Self::Loading => "loading",
        }
    }
}

/// A widget render with a synthetic tool result (G-130-R3-03).
#[derive(Debug, Clone, PartialEq)]
pub struct SyntheticOpen {
    /// The widget to render
    pub source: WidgetSource,
    /// Delivered as the tool input
    pub arguments: Value,
    /// Delivered after the tool input
    pub delivery: SyntheticDelivery,
}

impl SyntheticOpen {
    /// The JSON the host page's `automation.renderSynthetic(spec)` takes:
    /// `{source: {uri} | {html}, arguments, delivery, result?, raw?}`, with
    /// `result` only for a result delivery and `raw` only for a malformed one.
    pub fn host_spec(&self) -> Value {
        let source = match &self.source {
            WidgetSource::Uri(uri) => json!({ "uri": uri }),
            WidgetSource::Html(html) => json!({ "html": html }),
        };
        let mut spec = json!({
            "source": source,
            "arguments": self.arguments,
            "delivery": self.delivery.name(),
        });
        match &self.delivery {
            SyntheticDelivery::Result(parts) => spec["result"] = parts.clone(),
            SyntheticDelivery::Malformed(raw) => spec["raw"] = raw.clone(),
            SyntheticDelivery::Loading => {},
        }
        spec
    }
}

/// The status of one reported step (D-03, D-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    /// Executed, and every assertion held
    Pass,
    /// Executed, and an operation failed or an assertion did not hold
    Fail,
    /// A selector did not resolve to exactly one element ("fix the test")
    SelectorError,
    /// Not run on preview: a `judge`, or a step whose `hosts` excludes preview
    RealHostOnly,
    /// Not run, because an earlier step in the same scenario halted it
    Blocked,
}

impl StepStatus {
    /// True for the statuses of a step that actually ran
    pub fn is_executed(self) -> bool {
        matches!(self, Self::Pass | Self::Fail | Self::SelectorError)
    }
}

/// What is wrong with a selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorErrorKind {
    /// The name is not a key of `selectors`
    Undefined,
    /// A `{key}` placeholder was left unfilled by the step's `with`
    Unresolved,
    /// The browser rejected the CSS
    Syntax,
    /// No element matched
    NotFound,
    /// More than one element matched (the count)
    Ambiguous(usize),
}

/// The ONE typed path every selector problem takes to `selector_error`.
///
/// Drivers return it inside an `anyhow::Error`; the executor recognises it by
/// `downcast_ref::<SelectorError>()`. A driver that only knows the CSS may
/// leave `name` empty, and the executor fills in the selector's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorError {
    /// The selector's name in `selectors`
    pub name: String,
    /// The CSS it resolved to (the raw template when unresolved)
    pub css: String,
    /// What is wrong
    pub kind: SelectorErrorKind,
}

impl SelectorError {
    /// Build a selector error.
    pub fn new(name: impl Into<String>, css: impl Into<String>, kind: SelectorErrorKind) -> Self {
        Self {
            name: name.into(),
            css: css.into(),
            kind,
        }
    }
}

impl fmt::Display for SelectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, css) = (&self.name, &self.css);
        match self.kind {
            SelectorErrorKind::NotFound => write!(
                f,
                "selector `{name}` = {css} matched 0 elements, expected exactly 1"
            ),
            SelectorErrorKind::Ambiguous(n) => write!(
                f,
                "selector `{name}` = {css} matched {n} elements, expected exactly 1"
            ),
            SelectorErrorKind::Undefined => {
                write!(f, "selector `{name}` is not defined in `selectors`")
            },
            SelectorErrorKind::Unresolved => write!(
                f,
                "selector `{name}` = {css} has an unfilled placeholder; give it a value in the \
                 step's `with`"
            ),
            SelectorErrorKind::Syntax => {
                write!(f, "selector `{name}` = {css} is not valid CSS")
            },
        }
    }
}

impl std::error::Error for SelectorError {}

/// The text a `with` value contributes to a selector: numbers without quotes,
/// strings raw, anything else as JSON.
fn placeholder_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A placeholder name: one or more ASCII letters, digits, `_` or `-`.
fn is_placeholder_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Fill every `{key}` of `template` in ONE pass, so a filled value is never
/// itself scanned for placeholders. Returns the text and whether any
/// placeholder had no value.
fn fill_placeholders(template: &str, with_: &BTreeMap<String, Value>) -> (String, bool) {
    let mut out = String::with_capacity(template.len());
    let mut unresolved = false;
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if is_placeholder_name(&after[..close]) => {
                match with_.get(&after[..close]) {
                    Some(value) => out.push_str(&placeholder_text(value)),
                    None => {
                        unresolved = true;
                        out.push_str(&rest[open..open + close + 2]);
                    },
                }
                rest = &after[close + 1..];
            },
            _ => {
                out.push('{');
                rest = after;
            },
        }
    }
    out.push_str(rest);
    (out, unresolved)
}

/// Resolve a named selector to CSS, filling `{key}` placeholders from `with_`.
///
/// An unknown name is [`SelectorErrorKind::Undefined`]; a placeholder with no
/// value is [`SelectorErrorKind::Unresolved`].
pub fn resolve_selector(
    selectors: &BTreeMap<String, String>,
    name: &str,
    with_: &BTreeMap<String, Value>,
) -> Result<String, SelectorError> {
    let template = selectors
        .get(name)
        .ok_or_else(|| SelectorError::new(name, "", SelectorErrorKind::Undefined))?;
    let (css, unresolved) = fill_placeholders(template, with_);
    if unresolved {
        return Err(SelectorError::new(name, css, SelectorErrorKind::Unresolved));
    }
    Ok(css)
}

/// The exactly-one rule (D-03): Ok only when `count == 1`.
pub fn classify_match_count(name: &str, css: &str, count: usize) -> Result<(), SelectorError> {
    match count {
        1 => Ok(()),
        0 => Err(SelectorError::new(name, css, SelectorErrorKind::NotFound)),
        n => Err(SelectorError::new(
            name,
            css,
            SelectorErrorKind::Ambiguous(n),
        )),
    }
}

/// True when a step runs on the preview host: never for `judge` (D-03, D-06);
/// otherwise when `hosts` is empty or names `preview`.
pub fn step_runs_on_preview(hosts: &[String], op: &Operation) -> bool {
    !matches!(op, Operation::Judge { .. })
        && (hosts.is_empty() || hosts.iter().any(|h| h == "preview"))
}

/// A widget-sent request or notification for `method` (never a response, and
/// never matched on `label`).
fn is_widget_message(entry: &LogEntry, method: &str) -> bool {
    entry.incoming && entry.kind != EntryKind::Response && entry.method.as_deref() == Some(method)
}

/// The `ui_observe_bridge` output over every incoming widget message of the
/// page (all epochs): `{origin, method, count, messages,
/// tool_calls_after_last}`. `tool_calls_after_last` counts incoming
/// `tools/call` after the last matching message, and is null when none
/// matched.
pub fn bridge_observation(entries: &[LogEntry], method: &str) -> Value {
    let mut ordered: Vec<&LogEntry> = entries.iter().collect();
    ordered.sort_by_key(|e| e.seq);
    let messages: Vec<Value> = ordered
        .iter()
        .filter(|e| is_widget_message(e, method))
        .map(|e| e.raw.clone())
        .collect();
    let after = ordered
        .iter()
        .rposition(|e| is_widget_message(e, method))
        .map(|last| {
            ordered[last + 1..]
                .iter()
                .filter(|e| is_widget_message(e, "tools/call"))
                .count()
        });
    json!({
        "origin": "widget",
        "method": method,
        "count": messages.len(),
        "messages": messages,
        "tool_calls_after_last": after,
    })
}

/// Step counts for one run (D-14). `executed` is
/// `pass + fail + selector_error + tolerated`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTotals {
    /// Steps that passed
    pub pass: usize,
    /// Steps that failed (tolerated failures excluded)
    pub fail: usize,
    /// Steps whose selector did not match exactly one element
    pub selector_error: usize,
    /// Steps not run because an earlier step halted the scenario
    pub blocked: usize,
    /// Steps that only a real host can run
    pub real_host_only: usize,
    /// Failing legacy main steps marked `continue_on_failure` whose scenario
    /// still succeeded (WR-02). They count as executed but not as `fail`, so
    /// they never change the exit code.
    #[serde(default)]
    pub tolerated: usize,
    /// Steps that actually ran
    pub executed: usize,
}

impl RunTotals {
    /// Count one step status.
    pub fn record(&mut self, status: StepStatus) {
        match status {
            StepStatus::Pass => self.pass += 1,
            StepStatus::Fail => self.fail += 1,
            StepStatus::SelectorError => self.selector_error += 1,
            StepStatus::Blocked => self.blocked += 1,
            StepStatus::RealHostOnly => self.real_host_only += 1,
        }
        if status.is_executed() {
            self.executed += 1;
        }
    }

    /// The counts of one scenario: each step by [`status_of`], except that a
    /// `Fail` step in a scenario whose `success` is true is counted as
    /// `tolerated` (and executed), not as `fail`.
    ///
    /// The rule is sound because `execute_reported` sets a scenario's
    /// `success` to false for every failing step it does not tolerate: only a
    /// legacy main step carrying `continue_on_failure` may fail and leave the
    /// scenario successful. So a `Fail` step inside a successful scenario is
    /// exactly a tolerated one, and `success` and the exit code agree.
    pub fn of_scenario(scenario: &ScenarioResult) -> RunTotals {
        let mut totals = RunTotals::default();
        for step in &scenario.step_results {
            match status_of(step) {
                StepStatus::Fail if scenario.success => {
                    totals.tolerated += 1;
                    totals.executed += 1;
                },
                status => totals.record(status),
            }
        }
        totals
    }

    /// Add `other`'s counts to these.
    pub fn merge(&mut self, other: &RunTotals) {
        self.pass += other.pass;
        self.fail += other.fail;
        self.selector_error += other.selector_error;
        self.blocked += other.blocked;
        self.real_host_only += other.real_host_only;
        self.tolerated += other.tolerated;
        self.executed += other.executed;
    }
}

/// The process exit code (D-16).
///
/// - 2 ("fix the test or its invocation"): a selector error, a parse error,
///   or nothing ran (`executed == 0`): a run that tests nothing never passes
///   (D-10). An empty or missing scenario path, or a scenario whose every step
///   is `real_host_only`, lands here.
/// - 1 ("fix the app"): any fail or blocked step.
/// - 0 otherwise. `real_host_only` never changes it.
pub fn exit_code(totals: &RunTotals, parse_error: bool) -> i32 {
    if parse_error || totals.selector_error > 0 || totals.executed == 0 {
        2
    } else if totals.fail > 0 || totals.blocked > 0 {
        1
    } else {
        0
    }
}

/// The one report shape for a run, JSON steps and UI steps alike (D-14).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioRunReport {
    /// Always `"1"` for this shape
    pub schema_version: String,
    /// Identifies the run (also the evidence directory name)
    pub run_id: String,
    /// Where evidence was written, when anywhere
    pub run_dir: Option<String>,
    /// One result per scenario, in run order
    pub scenarios: Vec<ScenarioResult>,
    /// Step counts over every scenario
    pub totals: RunTotals,
    /// The D-16 exit code
    pub exit_code: i32,
    /// Run-level warnings (for example a failure with no widget frame)
    pub warnings: Vec<String>,
}

/// The status of a step result; a result without one (from legacy
/// `execute`) counts by its `success` flag.
pub fn status_of(step: &crate::scenario::StepResult) -> StepStatus {
    step.status.unwrap_or(if step.success {
        StepStatus::Pass
    } else {
        StepStatus::Fail
    })
}

impl ScenarioRunReport {
    /// Build the report, computing totals from the step statuses (per
    /// scenario, by [`RunTotals::of_scenario`]) and the exit code from the
    /// totals.
    pub fn from_results(
        run_id: impl Into<String>,
        run_dir: Option<String>,
        scenarios: Vec<ScenarioResult>,
        warnings: Vec<String>,
        parse_error: bool,
    ) -> Self {
        let mut totals = RunTotals::default();
        for scenario in &scenarios {
            totals.merge(&RunTotals::of_scenario(scenario));
        }
        Self {
            schema_version: "1".to_string(),
            run_id: run_id.into(),
            run_dir,
            scenarios,
            totals,
            exit_code: exit_code(&totals, parse_error),
            warnings,
        }
    }
}

/// True when a step with `status` halts the rest of its scenario.
///
/// The ONE halting rule, called by legacy `execute` and by `execute_reported`
/// so that the two paths cannot drift. A visual scenario halts on any `fail`
/// or `selector_error` (D-13). A legacy scenario keeps the rule `execute` has
/// always had: a `fail` halts when `stop_on_failure` is set and the step does
/// not carry `continue_on_failure` (Execution rule E3). Nothing else halts.
pub fn halts_after(
    mode: SubstitutionMode,
    stop_on_failure: bool,
    continue_on_failure: bool,
    status: StepStatus,
) -> bool {
    match mode {
        SubstitutionMode::Visual => {
            matches!(status, StepStatus::Fail | StepStatus::SelectorError)
        },
        SubstitutionMode::Legacy => {
            status == StepStatus::Fail && stop_on_failure && !continue_on_failure
        },
    }
}

/// What happens to a step (D-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Execute it
    Run,
    /// Record it `blocked` without running it
    Blocked,
    /// Record it `real_host_only` without running it
    RealHostOnly,
}

/// Decide a step's fate: a step that cannot run on preview stays
/// `real_host_only` whatever happened before it; once the scenario is halted,
/// every preview-runnable step is `blocked`.
pub fn disposition(halted: bool, runs_on_preview: bool) -> Disposition {
    if !runs_on_preview {
        Disposition::RealHostOnly
    } else if halted {
        Disposition::Blocked
    } else {
        Disposition::Run
    }
}

/// When evidence is captured (D-15).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactPolicy {
    /// Only for `fail` and `selector_error` steps (the default)
    #[default]
    OnFailure,
    /// For every executed step
    Always,
}

/// True when a step with `status` gets evidence under `policy`.
pub fn should_capture(policy: ArtifactPolicy, status: StepStatus) -> bool {
    match policy {
        ArtifactPolicy::OnFailure => {
            matches!(status, StepStatus::Fail | StepStatus::SelectorError)
        },
        ArtifactPolicy::Always => status.is_executed(),
    }
}

/// The longest slug [`path_slug`] returns.
pub const MAX_SLUG_LEN: usize = 60;

/// A path-safe slug of an untrusted name (T-130-07): lowercase ASCII letters
/// and digits, every run of anything else collapsed to one hyphen, no leading
/// or trailing hyphen, at most [`MAX_SLUG_LEN`] characters, and `step` when
/// nothing is left. It can never contain `/`, `.` or `..`.
pub fn path_slug(input: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in input.chars().map(|c| c.to_ascii_lowercase()) {
        if !(c.is_ascii_lowercase() || c.is_ascii_digit()) {
            gap = true;
            continue;
        }
        let needs_hyphen = gap && !out.is_empty();
        if out.len() + usize::from(needs_hyphen) + 1 > MAX_SLUG_LEN {
            break;
        }
        if needs_hyphen {
            out.push('-');
        }
        out.push(c);
        gap = false;
    }
    if out.is_empty() {
        "step".to_string()
    } else {
        out
    }
}

/// The evidence directory for one step (D-15):
/// `{run_dir}/{SS}-{scenario-slug}/{NN}-{step-slug}/`, where `SS` is the
/// 1-based scenario ordinal within the run and `NN` the 1-based step index
/// across setup, steps and cleanup. The ordinal keeps two scenarios whose
/// names slug alike apart (T-130-45).
pub fn evidence_dir(
    run_dir: &Path,
    scenario_ordinal: usize,
    scenario_name: &str,
    step_index: usize,
    step_name: &str,
) -> PathBuf {
    run_dir
        .join(format!(
            "{scenario_ordinal:02}-{}",
            path_slug(scenario_name)
        ))
        .join(format!("{step_index:02}-{}", path_slug(step_name)))
}

/// How long the bridge must be quiet, measured from the action, before a
/// step settles (D-04).
pub const SETTLE_QUIET_MS: u64 = 150;

/// The settle verdict for one bridge-log read (D-04).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettleState {
    /// Every widget request is answered and the bridge has been quiet
    Settled,
    /// The protocol methods of the widget requests still unanswered, in `seq`
    /// order
    Pending(Vec<String>),
    /// Nothing is pending, but the quiet window has not passed yet
    NotQuiet,
    /// The host evicted entries, so a request could be hidden; never settles
    Truncated {
        /// How many entries were evicted
        dropped: u64,
    },
}

/// The pairing key of a JSON-RPC id: its canonical JSON text, so `"1"` and
/// `1` stay distinct. `None` for a missing or null id.
fn id_key(entry: &LogEntry) -> Option<String> {
    entry
        .id
        .as_ref()
        .filter(|id| !id.is_null())
        .map(Value::to_string)
}

/// The methods of the incoming requests that no later outgoing response
/// answers. Each response pops the OLDEST queued request with the same id
/// (FIFO per id), so an earlier response never answers a later request that
/// reuses the id. `entries` must be in `seq` order.
fn unanswered_requests(entries: &[&LogEntry]) -> Vec<String> {
    let mut queues: BTreeMap<String, VecDeque<(u64, &str)>> = BTreeMap::new();
    for entry in entries {
        let Some(key) = id_key(entry) else {
            continue;
        };
        match (entry.incoming, entry.kind, entry.method.as_deref()) {
            (true, EntryKind::Request, Some(method)) => {
                queues
                    .entry(key)
                    .or_default()
                    .push_back((entry.seq, method));
            },
            (false, EntryKind::Response, _) => {
                if let Some(queue) = queues.get_mut(&key) {
                    queue.pop_front();
                }
            },
            _ => {},
        }
    }
    let mut left: Vec<(u64, &str)> = queues.into_values().flatten().collect();
    left.sort_by_key(|(seq, _)| *seq);
    left.into_iter()
        .map(|(_, method)| method.to_string())
        .collect()
}

/// The pure settle decision (D-04), which the Chrome driver polls.
///
/// 1. A slice with `dropped > 0` is [`SettleState::Truncated`]: an overflowed
///    log can hide a request.
/// 2. Only entries of `epoch` (the current widget document) count, walked in
///    `seq` order. Every incoming request with an id and a method must be
///    paired FIFO with a later outgoing response carrying a JSON-equal id;
///    otherwise the result is [`SettleState::Pending`] with the protocol
///    methods (never the display `label`).
/// 3. With nothing pending, `last` is the latest entry time floored at
///    `since` (the action's time), and the result is
///    [`SettleState::Settled`] only when `now - last > quiet_ms`, else
///    [`SettleState::NotQuiet`].
pub fn settle_decision(
    slice: &BridgeLogSlice,
    epoch: u64,
    since: u64,
    now: u64,
    quiet_ms: u64,
) -> SettleState {
    if slice.dropped > 0 {
        return SettleState::Truncated {
            dropped: slice.dropped,
        };
    }
    let mut current: Vec<&LogEntry> = slice.entries.iter().filter(|e| e.epoch == epoch).collect();
    current.sort_by_key(|e| e.seq);
    let pending = unanswered_requests(&current);
    if !pending.is_empty() {
        return SettleState::Pending(pending);
    }
    let last = current.iter().map(|e| e.t).max().unwrap_or(0).max(since);
    if now.saturating_sub(last) > quiet_ms {
        SettleState::Settled
    } else {
        SettleState::NotQuiet
    }
}

/// The selectors whose CSS does not use `data-testid` (D-19): fragile
/// selectors the runner warns about.
pub fn non_testid_selectors(selectors: &BTreeMap<String, String>) -> Vec<(String, String)> {
    selectors
        .iter()
        .filter(|(_, css)| !css.contains("data-testid"))
        .map(|(name, css)| (name.clone(), css.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selectors() -> BTreeMap<String, String> {
        [
            ("card", "[data-testid=\"card\"]:nth-of-type({n})"),
            ("named", "[data-name=\"{who}\"]"),
            ("plain", "#x"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    fn with(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    /// G-130-R3-03 (130-23): the page's `renderSynthetic` contract for every
    /// delivery and both sources.
    #[test]
    fn visual_synthetic_host_spec_shapes() {
        let open = |source: WidgetSource, delivery: SyntheticDelivery| SyntheticOpen {
            source,
            arguments: json!({"q": "rust"}),
            delivery,
        };
        let uri = || WidgetSource::Uri("ui://app/cards".into());
        assert_eq!(
            open(
                uri(),
                SyntheticDelivery::Result(json!({"structuredContent": {"items": [1]}}))
            )
            .host_spec(),
            json!({
                "source": {"uri": "ui://app/cards"},
                "arguments": {"q": "rust"},
                "delivery": "result",
                "result": {"structuredContent": {"items": [1]}}
            })
        );
        assert_eq!(
            open(uri(), SyntheticDelivery::Malformed(json!("not params"))).host_spec(),
            json!({
                "source": {"uri": "ui://app/cards"},
                "arguments": {"q": "rust"},
                "delivery": "malformed",
                "raw": "not params"
            })
        );
        let loading = open(
            WidgetSource::Html("<p>w</p>".into()),
            SyntheticDelivery::Loading,
        )
        .host_spec();
        assert_eq!(
            loading,
            json!({
                "source": {"html": "<p>w</p>"},
                "arguments": {"q": "rust"},
                "delivery": "loading"
            })
        );
        assert!(loading.get("result").is_none() && loading.get("raw").is_none());
    }

    /// A driver that does not implement `open_synthetic` refuses it.
    #[tokio::test]
    async fn visual_synthetic_default_driver_refuses() {
        struct Plain;
        impl UiDriver for Plain {
            fn open<'a>(&'a mut self, _: &'a str, _: &'a Value, _: &'a str) -> UiFuture<'a, ()> {
                Box::pin(async { Ok(()) })
            }
            fn count<'a>(&'a mut self, _: &'a str) -> UiFuture<'a, usize> {
                Box::pin(async { Ok(0) })
            }
            fn tap<'a>(&'a mut self, _: &'a str) -> UiFuture<'a, TapPoint> {
                Box::pin(async { Ok(TapPoint { x: 0.0, y: 0.0 }) })
            }
            fn states<'a>(&'a mut self, _: &'a str, _: &'a str) -> UiFuture<'a, Vec<Value>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn attr<'a>(&'a mut self, _: &'a str, _: &'a str) -> UiFuture<'a, Value> {
                Box::pin(async { Ok(Value::Null) })
            }
            fn text<'a>(&'a mut self, _: &'a str) -> UiFuture<'a, String> {
                Box::pin(async { Ok(String::new()) })
            }
            fn bridge_log(&mut self, _: u64) -> UiFuture<'_, BridgeLogSlice> {
                Box::pin(async { Ok(BridgeLogSlice::default()) })
            }
            fn host_call<'a>(&'a mut self, _: &'a str, _: &'a Value) -> UiFuture<'a, ()> {
                Box::pin(async { Ok(()) })
            }
            fn has_frame(&mut self) -> UiFuture<'_, bool> {
                Box::pin(async { Ok(false) })
            }
            fn begin_step(&mut self) -> UiFuture<'_, u64> {
                Box::pin(async { Ok(0) })
            }
            fn capture_evidence<'a>(
                &'a mut self,
                _: &'a Path,
                _: Option<&'a str>,
                _: u64,
            ) -> UiFuture<'a, Vec<PathBuf>> {
                Box::pin(async { Ok(Vec::new()) })
            }
        }
        let spec = SyntheticOpen {
            source: WidgetSource::Uri("ui://app/x".into()),
            arguments: json!({}),
            delivery: SyntheticDelivery::Loading,
        };
        let err = Plain.open_synthetic(&spec, "#x").await.unwrap_err();
        assert_eq!(err.to_string(), NO_SYNTHETIC_RESULTS);
        let err = Plain
            .set_environment(&HostEnvironment::default())
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), NO_HOST_ENVIRONMENT);
        let err = Plain
            .layout(None, &LayoutSpec::default())
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), NO_LAYOUT_CHECKS);
    }

    /// `width` and `height` are always serialized (null = no size), `theme`
    /// and `dir` only when set; `mismatch` names the first field the host
    /// did not apply.
    #[test]
    fn visual_host_environment_shape_and_mismatch() {
        let width_only = HostEnvironment {
            width: Some(320),
            ..HostEnvironment::default()
        };
        assert_eq!(
            serde_json::to_value(&width_only).unwrap(),
            json!({"width": 320, "height": null})
        );
        let all = HostEnvironment {
            width: Some(320),
            height: Some(600),
            theme: Some(Theme::Dark),
            dir: Some(TextDirection::Rtl),
        };
        assert_eq!(
            serde_json::to_value(&all).unwrap(),
            json!({"width": 320, "height": 600, "theme": "dark", "dir": "rtl"})
        );
        let applied =
            json!({"width": 320, "height": 600, "theme": "dark", "dir": "rtl", "locale": "en-US"});
        assert_eq!(all.mismatch(&applied), None);
        assert_eq!(
            width_only
                .mismatch(&json!({"width": 320, "height": null, "theme": "light", "dir": null})),
            None,
            "unset theme and dir are not compared"
        );
        assert_eq!(
            all.mismatch(&json!({"width": 320, "height": 600, "theme": "dark", "dir": null})),
            Some(("dir", json!("rtl"), Value::Null))
        );
        assert_eq!(
            width_only.mismatch(&json!({"width": null, "height": null})),
            Some(("width", json!(320), Value::Null))
        );
    }

    #[test]
    fn visual_core_resolve_fills_number_without_quotes() {
        let css = resolve_selector(&selectors(), "card", &with(&[("n", json!(2))])).unwrap();
        assert_eq!(css, "[data-testid=\"card\"]:nth-of-type(2)");
    }

    #[test]
    fn visual_core_resolve_fills_string_raw() {
        let css =
            resolve_selector(&selectors(), "named", &with(&[("who", json!("ep-2"))])).unwrap();
        assert_eq!(css, "[data-name=\"ep-2\"]");
    }

    #[test]
    fn visual_core_resolve_unknown_and_unfilled() {
        let undefined = resolve_selector(&selectors(), "nope", &BTreeMap::new()).unwrap_err();
        assert_eq!(undefined.kind, SelectorErrorKind::Undefined);
        let unresolved = resolve_selector(&selectors(), "card", &BTreeMap::new()).unwrap_err();
        assert_eq!(unresolved.kind, SelectorErrorKind::Unresolved);
        assert!(unresolved.to_string().contains("unfilled placeholder"));
    }

    #[test]
    fn visual_core_value_is_not_rescanned() {
        let css = resolve_selector(&selectors(), "named", &with(&[("who", json!("{n}"))])).unwrap();
        assert_eq!(css, "[data-name=\"{n}\"]");
    }

    #[test]
    fn visual_core_match_count_messages() {
        assert!(classify_match_count("t", "#t", 1).is_ok());
        let none = classify_match_count("t", "#t", 0).unwrap_err();
        assert_eq!(
            none.to_string(),
            "selector `t` = #t matched 0 elements, expected exactly 1"
        );
        let many = classify_match_count("t", "#t", 3).unwrap_err();
        assert_eq!(many.kind, SelectorErrorKind::Ambiguous(3));
        assert!(many
            .to_string()
            .contains("matched 3 elements, expected exactly 1"));
    }

    #[test]
    fn visual_core_judge_never_runs_on_preview() {
        let judge = Operation::Judge {
            question: "ok?".into(),
        };
        assert!(!step_runs_on_preview(&[], &judge));
        assert!(!step_runs_on_preview(&["preview".into()], &judge));
        assert!(step_runs_on_preview(&[], &Operation::ListTools));
        assert!(step_runs_on_preview(
            &["preview".into()],
            &Operation::ListTools
        ));
        assert!(!step_runs_on_preview(
            &["chatgpt".into()],
            &Operation::ListTools
        ));
    }

    fn entry(seq: u64, incoming: bool, kind: EntryKind, method: &str) -> LogEntry {
        LogEntry {
            seq,
            t: seq * 10,
            epoch: 1,
            incoming,
            kind,
            id: Some(json!(seq)),
            method: Some(method.to_string()),
            label: Some("display only".to_string()),
            raw: json!({ "method": method, "seq": seq }),
        }
    }

    #[test]
    fn visual_core_bridge_observation_counts_widget_messages_only() {
        let entries = vec![
            entry(1, true, EntryKind::Request, "tools/call"),
            entry(2, false, EntryKind::Response, "tools/call"),
            entry(3, true, EntryKind::Request, "ui/update-model-context"),
            entry(4, false, EntryKind::Request, "tools/call"),
            entry(5, true, EntryKind::Request, "tools/call"),
        ];
        let obs = bridge_observation(&entries, "tools/call");
        assert_eq!(obs["count"], 2);
        assert_eq!(obs["tool_calls_after_last"], 0);
        let ctx = bridge_observation(&entries, "ui/update-model-context");
        assert_eq!(ctx["count"], 1);
        assert_eq!(ctx["tool_calls_after_last"], 1);
        let none = bridge_observation(&entries, "ui/message");
        assert_eq!(none["count"], 0);
        assert!(none["tool_calls_after_last"].is_null());
    }

    #[test]
    fn visual_core_bridge_observation_ignores_label() {
        let mut e = entry(1, true, EntryKind::Request, "ui/open-link");
        e.label = Some("tools/call".to_string());
        assert_eq!(bridge_observation(&[e], "tools/call")["count"], 0);
    }

    #[test]
    fn visual_core_exit_codes() {
        let mut t = RunTotals::default();
        // Nothing ran: a run that tests nothing never passes (D-10)
        assert_eq!(exit_code(&t, false), 2);
        assert_eq!(exit_code(&t, true), 2);
        t.executed = 1;
        t.pass = 1;
        assert_eq!(exit_code(&t, false), 0);
        assert_eq!(exit_code(&t, true), 2);
        t.real_host_only = 4;
        assert_eq!(exit_code(&t, false), 0);
        t.blocked = 1;
        assert_eq!(exit_code(&t, false), 1);
        t.selector_error = 1;
        assert_eq!(exit_code(&t, false), 2);
    }

    fn step_with(name: &str, status: StepStatus) -> crate::scenario::StepResult {
        crate::scenario::StepResult {
            step_name: name.to_string(),
            success: status == StepStatus::Pass,
            duration: std::time::Duration::ZERO,
            response: None,
            assertion_results: Vec::new(),
            error: None,
            status: Some(status),
            intent: None,
            hosts: Vec::new(),
            artifacts: Vec::new(),
        }
    }

    fn scenario_with(success: bool, steps: Vec<crate::scenario::StepResult>) -> ScenarioResult {
        ScenarioResult {
            scenario_name: "tolerance".to_string(),
            success,
            duration: std::time::Duration::ZERO,
            steps_completed: steps.len(),
            steps_total: steps.len(),
            step_results: steps,
            error: None,
        }
    }

    #[test]
    fn visual_core_tolerated_failure_counts_separately() {
        let steps = || {
            vec![
                step_with("passes", StepStatus::Pass),
                step_with("fails, tolerated", StepStatus::Fail),
            ]
        };
        let ok = ScenarioRunReport::from_results(
            "r",
            None,
            vec![scenario_with(true, steps())],
            vec![],
            false,
        );
        assert_eq!(
            (
                ok.totals.pass,
                ok.totals.fail,
                ok.totals.tolerated,
                ok.totals.executed
            ),
            (1, 0, 1, 2)
        );
        assert_eq!(ok.exit_code, 0);
        let failed = ScenarioRunReport::from_results(
            "r",
            None,
            vec![scenario_with(false, steps())],
            vec![],
            false,
        );
        assert_eq!((failed.totals.fail, failed.totals.tolerated), (1, 0));
        assert_eq!(failed.totals.executed, 2);
        assert_eq!(failed.exit_code, 1);
    }

    #[test]
    fn visual_core_step_status_serializes_snake_case() {
        assert_eq!(
            serde_json::to_value(StepStatus::SelectorError).unwrap(),
            json!("selector_error")
        );
        assert_eq!(
            serde_json::to_value(StepStatus::RealHostOnly).unwrap(),
            json!("real_host_only")
        );
    }

    #[test]
    fn visual_core_log_entry_shared_schema_round_trips() {
        let wire = json!({
            "seq": 3, "t": 120, "epoch": 2, "incoming": true, "kind": "request",
            "id": "m-1", "method": "tools/call", "label": "save", "raw": {"id": "m-1"}
        });
        let parsed: LogEntry = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(parsed.kind, EntryKind::Request);
        assert_eq!(parsed.id, Some(json!("m-1")));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), wire);
        let slice: BridgeLogSlice =
            serde_json::from_value(json!({"entries": [], "next_seq": 4})).unwrap();
        assert_eq!(slice.dropped, 0);
    }

    #[test]
    fn visual_core_halts_after_rules() {
        use SubstitutionMode::{Legacy, Visual};
        assert!(halts_after(Visual, true, false, StepStatus::SelectorError));
        assert!(halts_after(Visual, true, false, StepStatus::Fail));
        assert!(!halts_after(Visual, true, false, StepStatus::Pass));
        assert!(halts_after(Legacy, true, false, StepStatus::Fail));
        assert!(!halts_after(Legacy, false, false, StepStatus::Fail));
        assert!(!halts_after(Legacy, true, true, StepStatus::Fail));
        assert!(!halts_after(Legacy, true, false, StepStatus::Blocked));
    }

    #[test]
    fn visual_core_disposition_and_capture() {
        assert_eq!(disposition(false, true), Disposition::Run);
        assert_eq!(disposition(true, true), Disposition::Blocked);
        assert_eq!(disposition(true, false), Disposition::RealHostOnly);
        assert!(should_capture(ArtifactPolicy::OnFailure, StepStatus::Fail));
        assert!(!should_capture(ArtifactPolicy::OnFailure, StepStatus::Pass));
        assert!(should_capture(ArtifactPolicy::Always, StepStatus::Pass));
        assert!(!should_capture(ArtifactPolicy::Always, StepStatus::Blocked));
        assert_eq!(
            serde_json::to_value(ArtifactPolicy::OnFailure).unwrap(),
            json!("on-failure")
        );
    }

    #[test]
    fn visual_core_path_slug_examples() {
        assert_eq!(path_slug("Save flow"), "save-flow");
        assert_eq!(path_slug("save-flow!"), "save-flow");
        assert_eq!(path_slug("W6.2 toggle states"), "w6-2-toggle-states");
        assert_eq!(path_slug("../../etc/passwd"), "etc-passwd");
        assert_eq!(path_slug("ÉÉÉ"), "step");
        assert_eq!(path_slug(""), "step");
        let long = path_slug(&"ab ".repeat(40));
        assert!(long.len() <= MAX_SLUG_LEN && !long.ends_with('-'), "{long}");
        assert_eq!(
            evidence_dir(Path::new("/r"), 2, "Save flow", 4, "W6.2 toggle states"),
            Path::new("/r/02-save-flow/04-w6-2-toggle-states")
        );
    }

    fn request(seq: u64, t: u64, id: Value, method: &str) -> LogEntry {
        LogEntry {
            seq,
            t,
            epoch: 1,
            incoming: true,
            kind: EntryKind::Request,
            id: Some(id),
            method: Some(method.to_string()),
            label: None,
            raw: Value::Null,
        }
    }

    fn response(seq: u64, t: u64, id: Value) -> LogEntry {
        LogEntry {
            seq,
            t,
            epoch: 1,
            incoming: false,
            kind: EntryKind::Response,
            id: Some(id),
            method: None,
            label: None,
            raw: Value::Null,
        }
    }

    fn slice_of(entries: Vec<LogEntry>) -> BridgeLogSlice {
        BridgeLogSlice {
            entries,
            dropped: 0,
            next_seq: 0,
        }
    }

    #[test]
    fn visual_core_settle_answered_and_quiet() {
        let s = slice_of(vec![
            request(0, 100, json!(1), "tools/call"),
            response(1, 120, json!(1)),
        ]);
        assert_eq!(settle_decision(&s, 1, 0, 271, 150), SettleState::Settled);
        assert_eq!(settle_decision(&s, 1, 0, 270, 150), SettleState::NotQuiet);
        // The window is measured from the action when it is later
        assert_eq!(settle_decision(&s, 1, 500, 600, 150), SettleState::NotQuiet);
        assert_eq!(settle_decision(&s, 1, 500, 651, 150), SettleState::Settled);
    }

    #[test]
    fn visual_core_settle_pending_in_seq_order() {
        let s = slice_of(vec![
            request(5, 1, json!("b"), "ui/message"),
            request(2, 1, json!("a"), "tools/call"),
        ]);
        assert_eq!(
            settle_decision(&s, 1, 0, 10_000, 150),
            SettleState::Pending(vec!["tools/call".into(), "ui/message".into()])
        );
    }

    #[test]
    fn visual_core_settle_ignores_notifications_and_null_ids() {
        let mut note = request(0, 1, Value::Null, "ui/notifications/size-changed");
        note.kind = EntryKind::Notification;
        let null_id = request(1, 1, Value::Null, "tools/call");
        let s = slice_of(vec![note, null_id]);
        assert_eq!(settle_decision(&s, 1, 0, 10_000, 150), SettleState::Settled);
    }

    #[test]
    fn visual_core_settle_outgoing_request_is_not_pending() {
        let mut host_request = request(0, 1, json!(9), "ui/notifications/tool-result");
        host_request.incoming = false;
        let s = slice_of(vec![host_request]);
        assert_eq!(settle_decision(&s, 1, 0, 10_000, 150), SettleState::Settled);
    }

    #[test]
    fn visual_core_settle_truncated() {
        let mut s = slice_of(vec![]);
        s.dropped = 3;
        assert_eq!(
            settle_decision(&s, 1, 0, 10_000, 150),
            SettleState::Truncated { dropped: 3 }
        );
    }

    #[test]
    fn visual_core_non_testid_selectors() {
        let selectors: BTreeMap<String, String> = [
            ("good", "[data-testid=\"card\"]"),
            ("fragile", ".card > button"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(
            non_testid_selectors(&selectors),
            vec![("fragile".to_string(), ".card > button".to_string())]
        );
    }
}
