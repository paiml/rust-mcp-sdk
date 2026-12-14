//! Unit tests for scenario parsing and validation.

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

const W6_W8: &str = include_str!("../../tests/fixtures/visual/shortlist-w6-w8.visual.yaml");

fn w6_w8() -> TestScenario {
    serde_yaml::from_str(W6_W8).expect("spike 021 W6-W8 must parse")
}

/// A minimal visual scenario with one `ui_tap` step in `section`
fn visual_with_tap_in(section: &str, target: &str) -> TestScenario {
    let tap = format!(
        "  - name: tap it\n    operation: {{ type: ui_tap, target: {target}, with: {{ n: 1 }} }}\n"
    );
    let open = "  - name: open\n    operation: { type: ui_open, tool: show, ready: shortlist }\n";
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
        let yaml =
            format!("{widget_only}  - name: needs it\n    hosts: [preview]\n    operation: {op}\n");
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
    let scenario: TestScenario = serde_yaml::from_str(&yaml).map_err(|e| format!("parse: {e}"))?;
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
    let scenario: TestScenario = serde_yaml::from_str(&yaml).map_err(|e| format!("parse: {e}"))?;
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

    layout_scenario("target: probe, checks: [{ check: root_overflow }]").expect("a known target");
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
    let err =
        layout_scenario("checks: [{ check: clamp, target: title, max_lines: 101 }]").unwrap_err();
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
    let err =
        layout_scenario("viewport: { width: 99 }, checks: [{ check: root_overflow }]").unwrap_err();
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
