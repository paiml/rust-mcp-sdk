//! Fuzz target for the VISUAL SCENARIO surface (Phase 130, plan 10 — the
//! CLAUDE.md ALWAYS/FUZZ half of VIS-22).
//!
//! CLAUDE.md ALWAYS / FUZZ Testing: `cargo +nightly fuzz run visual_scenario_parser`.
//!
//! # Why THIS boundary
//!
//! A `*.visual.yaml` scenario is author-supplied text that `cargo pmcp test run`
//! and `mcp-tester scenario` hand to `serde_yaml`, then to the scenario
//! validator, then to four pieces of string arithmetic that run BEFORE any
//! browser is involved: named-selector resolution (`{key}` placeholders filled
//! from a step's `with`), evidence path slugs, `${...}` variable interpolation
//! in both substitution modes, and dotted / bracketed assertion paths
//! (`messages.0.params.name`, `items[0].id`). Every one of them is reachable
//! from a file a user wrote, and a panic in any of them is an unwind that a
//! text file can trigger.
//!
//! The target depends on mcp-tester with DEFAULT features, so no browser crate
//! is linked; it fuzzes exactly the parsing and resolution layer.
//!
//! # Two shapes per input
//!
//! - **As a scenario.** The input is parsed as a `TestScenario`. On success it
//!   is validated and walked: every selector, every step name, every step's
//!   intent and arguments, and every assertion in setup, steps and cleanup.
//! - **As a raw path.** When the input does NOT parse, its first line (capped
//!   at 256 bytes) is driven through `get_value_at_path` and an `exists`
//!   assertion directly, so unbalanced brackets, huge indices, empty segments
//!   and non-ASCII reach the path helper even when the fuzzer has not produced
//!   a valid scenario.
//!
//! # Invariants
//!
//! 1. Nothing panics, whatever the bytes.
//! 2. `resolve_selector`, when it returns Ok for a `with` map whose values are
//!    non-empty and contain neither braces nor placeholder-name characters,
//!    leaves no `{key}` for any supplied key in its output. (Those value
//!    restrictions are what make the check sound: a value of `k` or of `""`
//!    can legitimately rebuild a `{k}` from surrounding template braces.)
//! 3. `path_slug` output is non-empty, at most 60 bytes, and only `[a-z0-9-]`.
//! 4. `substitute_str`, `substitute_json`, `interpolate_assertion`,
//!    `get_value_at_path` and `evaluate_assertion` return without panicking in
//!    both `SubstitutionMode::Legacy` and `SubstitutionMode::Visual`.
//! 5. (130-27) When a scenario with a `ui_layout` step validates, the step's
//!    `target` and every `clamp` check's `target` are selector names of the
//!    scenario, and every threshold lies in its range (`MIN_TAP_PX_RANGE`,
//!    `MAX_LINES_RANGE`).
//!
//! # Seeds
//!
//! `fuzz/corpus/visual_scenario_parser/` carries committed seeds (see its
//! README): a structured YAML input explored from an empty corpus spends its
//! budget in the YAML tokenizer and rarely reaches the selector map, the
//! operation tags or the assertion list.
#![no_main]

use std::collections::{BTreeMap, HashMap};

use libfuzzer_sys::fuzz_target;
use mcp_tester::assertions::{
    evaluate_assertion, get_value_at_path, interpolate_assertion, substitute_json, substitute_str,
    SubstitutionMode,
};
use mcp_tester::scenario::{
    Assertion, LayoutCheck, Operation, TestStep, MAX_LINES_RANGE, MIN_TAP_PX_RANGE,
};
use mcp_tester::visual_core::{path_slug, resolve_selector, MAX_SLUG_LEN};
use mcp_tester::TestScenario;
use serde_json::{json, Value};

/// Longest raw path taken from an unparseable input.
const MAX_RAW_PATH: usize = 256;

/// Both substitution modes 130-01 defines.
const MODES: [SubstitutionMode; 2] = [SubstitutionMode::Legacy, SubstitutionMode::Visual];

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let response = fixed_response();
    match serde_yaml::from_str::<TestScenario>(text) {
        Ok(scenario) => check_scenario(&scenario, &response),
        Err(_) => check_raw_path(text, &response),
    }
});

/// A nested response holding an object, an array and a string at several
/// depths, so arbitrary paths can resolve, miss, or index out of range.
fn fixed_response() -> Value {
    json!({
        "count": 1,
        "text": "Saved to your queue.",
        "current": "saved",
        "states": ["unsaved", "saving", "saved"],
        "messages": [
            { "params": { "name": "save_episode", "content": [ { "text": "W6 title" } ] } }
        ],
        "nested": { "0": "zero-key", "a": { "b": [1, 2, { "c": "d" }] } },
        "tool_calls_after_last": 0
    })
}

/// A variable map with dotted-resolution targets, merged with the scenario's
/// own variables.
fn variables_for(scenario: &TestScenario) -> HashMap<String, Value> {
    let mut vars: HashMap<String, Value> = HashMap::new();
    vars.insert("first_title".into(), json!({ "text": "W6 title" }));
    vars.insert("second_card".into(), json!({ "value": "ep-2" }));
    vars.insert("n".into(), json!(1));
    vars.insert("s".into(), json!("plain"));
    for (k, v) in &scenario.variables {
        vars.insert(k.clone(), v.clone());
    }
    vars
}

fn check_scenario(scenario: &TestScenario, response: &Value) {
    if scenario.validate().is_ok() {
        check_valid_layouts(scenario);
    }
    let _ = scenario.requires_ui();
    let _ = scenario.first_ui_step();
    let vars = variables_for(scenario);
    let steps = scenario
        .setup
        .iter()
        .chain(scenario.steps.iter())
        .chain(scenario.cleanup.iter());
    for step in steps {
        check_step(scenario, step, &vars, response);
    }
}

fn check_step(
    scenario: &TestScenario,
    step: &TestStep,
    vars: &HashMap<String, Value>,
    response: &Value,
) {
    check_slug(&step.name);
    let with_ = step_with(&step.operation);
    for name in scenario.selectors.keys() {
        check_selector(&scenario.selectors, name, &with_);
    }
    for mode in MODES {
        if let Some(intent) = &step.intent {
            let _ = substitute_str(intent, vars, mode);
        }
        for args in operation_values(&step.operation) {
            let _ = substitute_json(args, vars, mode);
        }
    }
    for assertion in &step.assertions {
        check_assertion(assertion, vars, response);
    }
}

/// The step's own `with` map, or `{n: 1}` when the step has none.
fn step_with(op: &Operation) -> BTreeMap<String, Value> {
    let own = match op {
        Operation::UiTap { with_, .. }
        | Operation::UiObserveStates { with_, .. }
        | Operation::UiObserveAttr { with_, .. }
        | Operation::UiObserveText { with_, .. }
        | Operation::UiLayout { with_, .. } => Some(with_.clone()),
        _ => None,
    };
    own.filter(|m| !m.is_empty())
        .unwrap_or_else(|| BTreeMap::from([("n".to_string(), json!(1))]))
}

/// Invariant 5: what a valid scenario's `ui_layout` steps name exists, and
/// every threshold is in range.
fn check_valid_layouts(scenario: &TestScenario) {
    let steps = scenario
        .setup
        .iter()
        .chain(scenario.steps.iter())
        .chain(scenario.cleanup.iter());
    for step in steps {
        let Operation::UiLayout { target, checks, .. } = &step.operation else {
            continue;
        };
        if let Some(target) = target {
            assert!(
                scenario.selectors.contains_key(target),
                "step {:?}: target {target:?} is not a selector name",
                step.name
            );
        }
        for check in checks {
            match check {
                LayoutCheck::Clamp { target, max_lines } => {
                    assert!(
                        scenario.selectors.contains_key(target),
                        "step {:?}: clamp target {target:?} is not a selector name",
                        step.name
                    );
                    assert!(MAX_LINES_RANGE.contains(max_lines), "max_lines {max_lines}");
                },
                LayoutCheck::TapTargets { min_tap_px } => {
                    assert!(
                        MIN_TAP_PX_RANGE.contains(min_tap_px),
                        "min_tap_px {min_tap_px}"
                    );
                },
                _ => {},
            }
        }
    }
}

/// Every JSON value an operation carries that interpolation reaches.
fn operation_values(op: &Operation) -> Vec<&Value> {
    match op {
        Operation::ToolCall { arguments, .. }
        | Operation::GetPrompt { arguments, .. }
        | Operation::UiOpen { arguments, .. } => vec![arguments],
        Operation::Custom { params, .. } => vec![params],
        Operation::SetVariable { value, .. } => vec![value],
        Operation::ModelTurn { preview_script, .. } => {
            preview_script.iter().map(|c| &c.arguments).collect()
        },
        _ => Vec::new(),
    }
}

/// Invariant 3.
fn check_slug(name: &str) {
    let slug = path_slug(name);
    assert!(!slug.is_empty(), "path_slug({name:?}) is empty");
    assert!(
        slug.len() <= MAX_SLUG_LEN,
        "path_slug({name:?}) is {} bytes",
        slug.len()
    );
    assert!(
        slug.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "path_slug({name:?}) = {slug:?} has a byte outside [a-z0-9-]"
    );
}

/// Invariant 2, plus a no-panic call with the step's own map.
fn check_selector(
    selectors: &BTreeMap<String, String>,
    name: &str,
    with_: &BTreeMap<String, Value>,
) {
    let _ = resolve_selector(selectors, name, with_);
    // Same keys, one sentinel value that cannot rebuild a placeholder.
    let sentinel: BTreeMap<String, Value> = with_
        .keys()
        .map(|k| (k.clone(), Value::String("~".into())))
        .collect();
    if let Ok(css) = resolve_selector(selectors, name, &sentinel) {
        for key in sentinel.keys() {
            let token = format!("{{{key}}}");
            assert!(
                !css.contains(&token),
                "selector {name:?} resolved to {css:?}, which still holds {token}"
            );
        }
    }
}

/// The path an assertion evaluates, when it has one.
fn assertion_path(assertion: &Assertion) -> Option<&str> {
    match assertion {
        Assertion::Equals { path, .. }
        | Assertion::Contains { path, .. }
        | Assertion::Matches { path, .. }
        | Assertion::Exists { path }
        | Assertion::NotExists { path }
        | Assertion::ArrayLength { path, .. }
        | Assertion::Numeric { path, .. } => Some(path.as_str()),
        _ => None,
    }
}

/// Invariant 4 for one assertion, in both modes.
fn check_assertion(assertion: &Assertion, vars: &HashMap<String, Value>, response: &Value) {
    if let Some(path) = assertion_path(assertion) {
        let _ = get_value_at_path(response, path);
    }
    let _ = evaluate_assertion(assertion, response);
    for mode in MODES {
        let interpolated = interpolate_assertion(assertion, vars, mode);
        let _ = evaluate_assertion(&interpolated, response);
    }
}

/// The unparseable-input shape: the first line as a raw path.
fn check_raw_path(text: &str, response: &Value) {
    let line = text.lines().next().unwrap_or("");
    let mut end = line.len().min(MAX_RAW_PATH);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let path = &line[..end];
    let _ = get_value_at_path(response, path);
    let exists = Assertion::Exists {
        path: path.to_string(),
    };
    let _ = evaluate_assertion(&exists, response);
}
