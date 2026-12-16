//! G-130-R4-05 (130-34): the JSON report's keys are the GUIDE's keys.

use super::*;

// ---- G-130-R4-05 (130-34): the JSON report's keys are the GUIDE's keys ----

/// The sorted key set of a JSON object.
fn object_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("a JSON object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// `words`, split on whitespace and sorted.
fn sorted_words(words: &str) -> Vec<String> {
    let mut keys: Vec<String> = words.split_whitespace().map(str::to_string).collect();
    keys.sort();
    keys
}

/// The GUIDE's `### Running it` section, from its heading to the next `### `.
fn guide_running_it() -> String {
    let guide = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../src/server/mcp_apps/GUIDE.md"
    ))
    .expect("read src/server/mcp_apps/GUIDE.md");
    let start = guide
        .find("### Running it")
        .expect("a `### Running it` section");
    let rest = &guide[start + "### Running it".len()..];
    let end = rest.find("\n### ").unwrap_or(rest.len());
    rest[..end].to_string()
}

/// G-130-R4-05: the serialized report keys are pinned, and the GUIDE's
/// `### Running it` section names every one of them. A renamed field, a new
/// one, or a GUIDE that drops one fails here (no Chrome needed).
#[test]
fn visual_report_keys_match_guide() {
    use mcp_tester::scenario::{AssertionResult, ScenarioResult, StepResult};
    use mcp_tester::visual_core::{RunTotals, ScenarioRunReport, StepStatus};
    use std::time::Duration;

    // Every optional field set, so every key that can appear does.
    let step = StepResult {
        step_name: "open".to_string(),
        success: false,
        duration: Duration::from_millis(5),
        response: Some(serde_json::json!({ "rendered": true })),
        assertion_results: vec![AssertionResult {
            assertion: "equals".to_string(),
            passed: false,
            actual_value: Some(serde_json::json!(1)),
            expected_value: Some(serde_json::json!(2)),
            message: Some("differs".to_string()),
        }],
        error: Some("failed".to_string()),
        status: Some(StepStatus::Fail),
        intent: Some("open the widget".to_string()),
        hosts: vec!["preview".to_string()],
        artifacts: vec!["01-s/01-open/widget.png".to_string()],
    };
    let scenario = ScenarioResult {
        scenario_name: "s".to_string(),
        success: false,
        duration: Duration::from_millis(9),
        steps_completed: 1,
        steps_total: 1,
        step_results: vec![step],
        error: Some("failed".to_string()),
    };
    let report = ScenarioRunReport::from_results(
        "run",
        Some("/tmp/run".to_string()),
        vec![scenario],
        vec!["a warning".to_string()],
        false,
    );
    let json = serde_json::to_value(&report).expect("serialize the report");
    let scenario_json = &json["scenarios"][0];
    let step_json = &scenario_json["step_results"][0];

    let levels: [(&str, &Value, &str); 5] = [
        (
            "report",
            &json,
            "schema_version run_id run_dir scenarios totals exit_code warnings",
        ),
        (
            "scenario",
            scenario_json,
            "scenario_name success duration steps_completed steps_total step_results error",
        ),
        (
            "step",
            step_json,
            "step_name success duration response assertion_results error status intent hosts artifacts",
        ),
        (
            "assertion",
            &step_json["assertion_results"][0],
            "assertion passed actual_value expected_value message",
        ),
        (
            "totals",
            &json["totals"],
            "pass fail selector_error blocked real_host_only tolerated executed",
        ),
    ];
    // The totals are the RunTotals fields, read from the type itself.
    let totals_from_type = object_keys(&serde_json::to_value(RunTotals::default()).unwrap());

    let section = guide_running_it();
    // Positive control: the slice is the right section and not empty.
    assert!(
        section.contains("--format json"),
        "the GUIDE's Running it section was not found (or lost `--format json`)"
    );

    let mut missing = Vec::new();
    for (level, value, pinned) in levels {
        let keys = object_keys(value);
        assert_eq!(keys, sorted_words(pinned), "{level} keys changed");
        if level == "totals" {
            assert_eq!(
                keys, totals_from_type,
                "totals keys are not RunTotals' fields"
            );
        }
        for key in keys {
            if !section.contains(&format!("`{key}`")) {
                missing.push(format!("{level}.{key}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the GUIDE's Running it section does not name these report keys: {missing:?}"
    );
}
