//! Assertion evaluation, JSON path lookup and `${...}` variable substitution
//! for test scenarios.
//!
//! These are free functions so that every runner (the JSON-RPC
//! [`ScenarioExecutor`](crate::ScenarioExecutor) and the visual runners built
//! on it) evaluates scenario files the same way (D-02: exposed rather than
//! re-implemented).
//!
//! Two substitution modes exist ([`SubstitutionMode`]). A LEGACY scenario (no UI
//! operation anywhere) keeps the semantics mcp-tester has always had:
//! whole-name tokens only, results are always strings, and assertion values are
//! compared literally. A VISUAL scenario adds dotted variables
//! (`${first_title.text}`), typed whole-token substitution and interpolation
//! of assertion values. Two fixes apply to both modes: numeric path segments
//! index arrays (`messages.0.params.name`), and a malformed bracket path
//! returns no value instead of panicking.

use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::scenario::{Assertion, AssertionResult, Comparison};

/// How `${...}` tokens are substituted for one scenario run
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubstitutionMode {
    /// A scenario with no UI step: whole-name tokens, string results, literal
    /// assertion values (the semantics of mcp-tester 0.8)
    #[default]
    Legacy,
    /// A scenario with UI steps: dotted variables, typed whole-token
    /// substitution and interpolated assertion values
    Visual,
}

/// The `${name}` token pattern, compiled once
fn token_regex() -> &'static Regex {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    TOKEN.get_or_init(|| Regex::new(r"\$\{([^}]+)\}").expect("static token pattern"))
}

/// Get the value at a dotted path, for example `messages.0.params.name` or
/// `items[0].id`.
///
/// On an object a segment is a key (an object key spelled `"0"` still wins);
/// on an array a segment that parses as `usize` is an index. A `field[N]`
/// segment indexes `field`. A malformed bracket segment (`a[`, `a[]`, `a[x]`,
/// `[`, `a[1`) yields `None` and never panics.
pub fn get_value_at_path<'v>(value: &'v Value, path: &str) -> Option<&'v Value> {
    let mut current = value;
    for part in path.split('.') {
        current = match part.find('[') {
            Some(open) => bracket_segment(current, part, open)?,
            None => plain_segment(current, part)?,
        };
    }
    Some(current)
}

/// One plain segment: object key first, then array index
fn plain_segment<'v>(current: &'v Value, part: &str) -> Option<&'v Value> {
    match current {
        Value::Array(items) => items.get(part.parse::<usize>().ok()?),
        other => other.get(part),
    }
}

/// One `field[N]` segment, shape-checked before any slicing
fn bracket_segment<'v>(current: &'v Value, part: &str, open: usize) -> Option<&'v Value> {
    // The segment must end with `]`, and the closing bracket must come after
    // the opening one with at least one character between them.
    if !part.ends_with(']') || part.len() < open + 3 {
        return None;
    }
    let field = &part[..open];
    let index = part[open + 1..part.len() - 1].parse::<usize>().ok()?;
    current.get(field)?.get(index)
}

/// Evaluate a numeric comparison
pub fn evaluate_comparison(value: f64, comparison: &Comparison) -> bool {
    match comparison {
        Comparison::Equals(v) => (value - v).abs() < f64::EPSILON,
        Comparison::NotEquals(v) => (value - v).abs() >= f64::EPSILON,
        Comparison::GreaterThan(v) => value > *v,
        Comparison::GreaterThanOrEqual(v) => value >= *v,
        Comparison::LessThan(v) => value < *v,
        Comparison::LessThanOrEqual(v) => value <= *v,
        Comparison::Between { min, max } => value >= *min && value <= *max,
    }
}

/// Build an [`AssertionResult`] whose failure message is only set on failure
fn result(
    assertion: String,
    passed: bool,
    actual_value: Option<Value>,
    expected_value: Option<Value>,
    failure: impl FnOnce() -> String,
) -> AssertionResult {
    AssertionResult {
        assertion,
        passed,
        actual_value,
        expected_value,
        message: if passed { None } else { Some(failure()) },
    }
}

/// Evaluate a single assertion against a step response
pub fn evaluate_assertion(assertion: &Assertion, response: &Value) -> AssertionResult {
    match assertion {
        Assertion::Equals {
            path,
            value,
            ignore_case,
        } => eval_equals(path, value, *ignore_case, response),
        Assertion::Contains {
            path,
            value,
            ignore_case,
        } => eval_contains(path, value, *ignore_case, response),
        Assertion::Matches { path, pattern } => eval_matches(path, pattern, response),
        Assertion::Exists { path } => eval_exists(path, response, true),
        Assertion::NotExists { path } => eval_exists(path, response, false),
        Assertion::Success => eval_error_field(response, false),
        Assertion::Failure => eval_error_field(response, true),
        Assertion::ArrayLength { path, comparison } => {
            eval_array_length(path, comparison, response)
        },
        Assertion::Numeric { path, comparison } => eval_numeric(path, comparison, response),
        Assertion::JsonPath {
            expression,
            expected,
        } => eval_json_path(expression, expected.as_ref(), response),
    }
}

fn eval_equals(path: &str, value: &Value, ignore_case: bool, response: &Value) -> AssertionResult {
    let actual = get_value_at_path(response, path);
    let passed = if ignore_case {
        // Case-insensitive comparison for strings
        match (&actual, value) {
            (Some(Value::String(a)), Value::String(b)) => a.to_lowercase() == b.to_lowercase(),
            _ => actual == Some(value),
        }
    } else {
        actual == Some(value)
    };
    result(
        format!("Equals: {} == {:?}", path, value),
        passed,
        actual.cloned(),
        Some(value.clone()),
        || format!("Expected {} to equal {:?}", path, value),
    )
}

fn string_matches(candidate: &str, value: &str, ignore_case: bool, contains: bool) -> bool {
    match (ignore_case, contains) {
        (true, true) => candidate.to_lowercase().contains(&value.to_lowercase()),
        (false, true) => candidate.contains(value),
        (true, false) => candidate.to_lowercase() == value.to_lowercase(),
        (false, false) => candidate == value,
    }
}

fn eval_contains(path: &str, value: &str, ignore_case: bool, response: &Value) -> AssertionResult {
    let actual = get_value_at_path(response, path);
    let passed = match actual {
        Some(Value::String(s)) => string_matches(s, value, ignore_case, true),
        Some(Value::Array(arr)) => arr
            .iter()
            .any(|v| matches!(v, Value::String(s) if string_matches(s, value, ignore_case, false))),
        _ => false,
    };
    result(
        format!("Contains: {} contains '{}'", path, value),
        passed,
        actual.cloned(),
        Some(Value::String(value.to_string())),
        || format!("Expected {} to contain '{}'", path, value),
    )
}

fn eval_matches(path: &str, pattern: &str, response: &Value) -> AssertionResult {
    // The pattern is user-supplied, so it is compiled per evaluation
    let regex = match Regex::new(pattern) {
        Ok(r) => r,
        Err(e) => {
            return AssertionResult {
                assertion: format!("Matches: {} ~ /{}/", path, pattern),
                passed: false,
                actual_value: None,
                expected_value: None,
                message: Some(format!("Invalid regex pattern: {}", e)),
            };
        },
    };
    let actual = get_value_at_path(response, path);
    let passed = matches!(actual, Some(Value::String(s)) if regex.is_match(s));
    result(
        format!("Matches: {} ~ /{}/", path, pattern),
        passed,
        actual.cloned(),
        Some(Value::String(pattern.to_string())),
        || format!("Expected {} to match pattern /{}/", path, pattern),
    )
}

fn eval_exists(path: &str, response: &Value, should_exist: bool) -> AssertionResult {
    let actual = get_value_at_path(response, path);
    let present = actual.is_some() && actual != Some(&Value::Null);
    let passed = present == should_exist;
    let (label, verb) = if should_exist {
        ("Exists", "exist")
    } else {
        ("NotExists", "not exist")
    };
    result(
        format!("{}: {}", label, path),
        passed,
        actual.cloned(),
        None,
        || format!("Expected {} to {}", path, verb),
    )
}

fn eval_error_field(response: &Value, expect_error: bool) -> AssertionResult {
    let has_error = response.get("error").is_some_and(|e| !e.is_null());
    let (label, failure) = if expect_error {
        ("Failure", "Expected failure response with error")
    } else {
        ("Success", "Expected successful response without error")
    };
    result(
        label.to_string(),
        has_error == expect_error,
        response.get("error").cloned(),
        None,
        || failure.to_string(),
    )
}

fn eval_array_length(path: &str, comparison: &Comparison, response: &Value) -> AssertionResult {
    let length = match get_value_at_path(response, path) {
        Some(Value::Array(arr)) => Some(arr.len() as f64),
        _ => None,
    };
    let passed = length.is_some_and(|len| evaluate_comparison(len, comparison));
    result(
        format!("ArrayLength: {} {:?}", path, comparison),
        passed,
        length.map(|l| json!(l)),
        None,
        || format!("Array length assertion failed for {}", path),
    )
}

fn eval_numeric(path: &str, comparison: &Comparison, response: &Value) -> AssertionResult {
    let actual = get_value_at_path(response, path);
    let number = match actual {
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    };
    let passed = number.is_some_and(|num| evaluate_comparison(num, comparison));
    result(
        format!("Numeric: {} {:?}", path, comparison),
        passed,
        actual.cloned(),
        None,
        || format!("Numeric assertion failed for {}", path),
    )
}

fn eval_json_path(expression: &str, expected: Option<&Value>, response: &Value) -> AssertionResult {
    // Full JSONPath would need an external crate; the expression is read as a
    // simple dotted path
    let actual = get_value_at_path(response, expression);
    let passed = match expected {
        Some(exp) => actual == Some(exp),
        None => actual.is_some(),
    };
    result(
        format!("JsonPath: {}", expression),
        passed,
        actual.cloned(),
        expected.cloned(),
        || format!("JSONPath assertion failed for {}", expression),
    )
}

/// Resolve a token name to a variable value.
///
/// The whole name is looked up first. In [`SubstitutionMode::Visual`] a name
/// that is not a variable splits at its FIRST `.` into a variable and a path
/// (`first_title.text`).
fn resolve_token<'v>(
    name: &str,
    variables: &'v HashMap<String, Value>,
    mode: SubstitutionMode,
) -> Option<&'v Value> {
    if let Some(value) = variables.get(name) {
        return Some(value);
    }
    if mode == SubstitutionMode::Legacy {
        return None;
    }
    let (var, path) = name.split_once('.')?;
    get_value_at_path(variables.get(var)?, path)
}

/// Render a substituted value as text: strings raw, everything else as JSON
fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Substitute every resolvable `${...}` token in `input` as text.
///
/// Unknown tokens are left literal.
pub fn substitute_str(
    input: &str,
    variables: &HashMap<String, Value>,
    mode: SubstitutionMode,
) -> String {
    let mut out = input.to_string();
    for cap in token_regex().captures_iter(input) {
        if let Some(value) = resolve_token(&cap[1], variables, mode) {
            out = out.replace(&cap[0], &value_text(value));
        }
    }
    out
}

/// If `input` is exactly one `${...}` token, its name
fn whole_token(input: &str) -> Option<&str> {
    let caps = token_regex().captures(input)?;
    let whole = caps.get(0)?;
    if whole.start() == 0 && whole.end() == input.len() {
        caps.get(1).map(|m| m.as_str())
    } else {
        None
    }
}

/// Substitute `${...}` tokens in every string of a JSON value, recursively.
///
/// In [`SubstitutionMode::Visual`] a string that is exactly one resolvable
/// token becomes the resolved JSON value, keeping its type. Otherwise strings
/// are substituted as text. Object keys are never substituted.
pub fn substitute_json(
    value: &Value,
    variables: &HashMap<String, Value>,
    mode: SubstitutionMode,
) -> Value {
    match value {
        Value::String(s) => substitute_json_string(s, variables, mode),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), substitute_json(v, variables, mode)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| substitute_json(v, variables, mode))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn substitute_json_string(
    s: &str,
    variables: &HashMap<String, Value>,
    mode: SubstitutionMode,
) -> Value {
    if mode == SubstitutionMode::Visual {
        if let Some(resolved) = whole_token(s).and_then(|n| resolve_token(n, variables, mode)) {
            return resolved.clone();
        }
    }
    Value::String(substitute_str(s, variables, mode))
}

/// Interpolate variables into an assertion's expected values.
///
/// In [`SubstitutionMode::Visual`] the `value` of `contains` is substituted as
/// text and every string inside the `value` of `equals` goes through
/// [`substitute_json`]. In [`SubstitutionMode::Legacy`] the assertion is
/// returned unchanged, so a literal `${...}` is compared literally.
pub fn interpolate_assertion(
    assertion: &Assertion,
    variables: &HashMap<String, Value>,
    mode: SubstitutionMode,
) -> Assertion {
    if mode == SubstitutionMode::Legacy {
        return assertion.clone();
    }
    match assertion {
        Assertion::Contains {
            path,
            value,
            ignore_case,
        } => Assertion::Contains {
            path: path.clone(),
            value: substitute_str(value, variables, mode),
            ignore_case: *ignore_case,
        },
        Assertion::Equals {
            path,
            value,
            ignore_case,
        } => Assertion::Equals {
            path: path.clone(),
            value: substitute_json(value, variables, mode),
            ignore_case: *ignore_case,
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn assertions_numeric_segment_indexes_array() {
        let v = json!({"messages": [{"params": {"name": "save_episode"}}]});
        assert_eq!(
            get_value_at_path(&v, "messages.0.params.name"),
            Some(&json!("save_episode"))
        );
        assert_eq!(get_value_at_path(&v, "messages.1.params.name"), None);
    }

    #[test]
    fn assertions_object_key_zero_wins() {
        let v = json!({"a": {"0": "key"}});
        assert_eq!(get_value_at_path(&v, "a.0"), Some(&json!("key")));
    }

    #[test]
    fn assertions_bracket_index_still_works() {
        let v = json!({"items": [{"id": 7}, {"id": 8}]});
        assert_eq!(get_value_at_path(&v, "items[1].id"), Some(&json!(8)));
        assert_eq!(get_value_at_path(&v, "items[0]"), Some(&json!({"id": 7})));
    }

    fn assert_malformed(path: &str) {
        let v = json!({"a": [1, 2], "": [3]});
        assert_eq!(get_value_at_path(&v, path), None, "path {path:?}");
    }

    #[test]
    fn assertions_malformed_open_bracket() {
        assert_malformed("a[");
    }

    #[test]
    fn assertions_malformed_empty_brackets() {
        assert_malformed("a[]");
    }

    #[test]
    fn assertions_malformed_non_numeric_index() {
        assert_malformed("a[x]");
    }

    #[test]
    fn assertions_malformed_lone_open_bracket() {
        assert_malformed("[");
    }

    #[test]
    fn assertions_malformed_lone_close_bracket() {
        assert_malformed("a]");
    }

    #[test]
    fn assertions_malformed_unclosed_index() {
        assert_malformed("a[1");
        assert_malformed("a[1x");
    }

    #[test]
    fn assertions_dotted_variable_in_string() {
        let v = vars(&[("first_title", json!({"text": "Ep 1"}))]);
        assert_eq!(
            substitute_str("x ${first_title.text} y", &v, SubstitutionMode::Visual),
            "x Ep 1 y"
        );
        assert_eq!(
            substitute_str("${nope.x}", &v, SubstitutionMode::Visual),
            "${nope.x}"
        );
    }

    #[test]
    fn assertions_whole_name_wins_over_dotted() {
        let v = vars(&[("a.b", json!("whole")), ("a", json!({"b": "dotted"}))]);
        assert_eq!(
            substitute_str("${a.b}", &v, SubstitutionMode::Visual),
            "whole"
        );
    }

    #[test]
    fn assertions_whole_token_keeps_type() {
        let v = vars(&[("count", json!({"n": 3}))]);
        assert_eq!(
            substitute_json(&json!("${count.n}"), &v, SubstitutionMode::Visual),
            json!(3)
        );
        assert_eq!(
            substitute_json(&json!("n=${count.n}"), &v, SubstitutionMode::Visual),
            json!("n=3")
        );
        assert_eq!(
            substitute_json(
                &json!({"id": "${count.n}", "list": ["${count.n}"]}),
                &v,
                SubstitutionMode::Visual
            ),
            json!({"id": 3, "list": [3]})
        );
    }

    #[test]
    fn assertions_legacy_mode_is_string_only() {
        let v = vars(&[("count", json!(3)), ("a", json!({"b": 1}))]);
        assert_eq!(
            substitute_json(&json!("${count}"), &v, SubstitutionMode::Legacy),
            json!("3")
        );
        assert_eq!(
            substitute_str("${a.b}", &v, SubstitutionMode::Legacy),
            "${a.b}"
        );
    }

    #[test]
    fn assertions_interpolate_contains_and_equals() {
        let v = vars(&[("first_title", json!({"text": "Ep 1"})), ("n", json!(2))]);
        let contains = Assertion::Contains {
            path: "p".into(),
            value: "${first_title.text}".into(),
            ignore_case: false,
        };
        match interpolate_assertion(&contains, &v, SubstitutionMode::Visual) {
            Assertion::Contains { value, .. } => assert_eq!(value, "Ep 1"),
            other => panic!("unexpected {other:?}"),
        }
        let equals = Assertion::Equals {
            path: "p".into(),
            value: json!(["${n}", "t=${first_title.text}"]),
            ignore_case: false,
        };
        match interpolate_assertion(&equals, &v, SubstitutionMode::Visual) {
            Assertion::Equals { value, .. } => assert_eq!(value, json!([2, "t=Ep 1"])),
            other => panic!("unexpected {other:?}"),
        }
        match interpolate_assertion(&contains, &v, SubstitutionMode::Legacy) {
            Assertion::Contains { value, .. } => assert_eq!(value, "${first_title.text}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn assertions_evaluate_messages_path() {
        let response = json!({"count": 1, "messages": [{"params": {"name": "save_episode"}}]});
        let a = Assertion::Equals {
            path: "messages.0.params.name".into(),
            value: json!("save_episode"),
            ignore_case: false,
        };
        assert!(evaluate_assertion(&a, &response).passed);
    }

    #[test]
    fn assertions_messages_unchanged() {
        let response = json!({"error": "boom", "items": [1, 2, 3]});
        let failed = evaluate_assertion(&Assertion::Success, &response);
        assert!(!failed.passed);
        assert_eq!(
            failed.message.as_deref(),
            Some("Expected successful response without error")
        );
        assert!(evaluate_assertion(&Assertion::Failure, &response).passed);
        let len = Assertion::ArrayLength {
            path: "items".into(),
            comparison: Comparison::Equals(3.0),
        };
        assert!(evaluate_assertion(&len, &response).passed);
        let bad = Assertion::Matches {
            path: "error".into(),
            pattern: "(".into(),
        };
        let r = evaluate_assertion(&bad, &response);
        assert!(!r.passed);
        assert!(r.message.unwrap().starts_with("Invalid regex pattern:"));
        let missing = evaluate_assertion(
            &Assertion::Exists {
                path: "nope".into(),
            },
            &response,
        );
        assert_eq!(missing.message.as_deref(), Some("Expected nope to exist"));
        assert_eq!(missing.assertion, "Exists: nope");
    }
}
