//! `cargo pmcp test generate --visual` against the shortlist fixture (Phase 130, D-17).
//!
//! The test starts its OWN fixture on a free port, runs the real `cargo-pmcp`
//! binary against it, and re-parses the skeleton with mcp-tester's own
//! `TestScenario`, the schema owner. No browser is involved.

// Why: the fixture module is shared with the visual_shortlist example, and each
// mount site uses a different subset of its items.
#[allow(dead_code)]
#[path = "../examples/fixtures/visual/fixture_server.rs"]
mod fixture_server;

use std::process::Command;
use std::time::Duration;

use fixture_server::{start_fixture, WIDGET_URI};
use mcp_tester::scenario::Operation;
use mcp_tester::{AppValidator, ServerTester, TestScenario, TestStatus};

/// The fixture's tools that link the shortlist widget, and the number of
/// required arguments across them, measured over MCP rather than assumed.
async fn linked_tools(url: &str) -> (usize, usize) {
    let mut tester = ServerTester::new(
        url,
        Duration::from_secs(30),
        false,
        None,
        Some("http"),
        None,
    )
    .expect("construct ServerTester");
    let init = tester.test_initialize().await;
    assert!(
        matches!(init.status, TestStatus::Passed),
        "initialize against {url} failed: {init:?}"
    );
    let tools = tester.list_tools().await.expect("tools/list").tools;
    let linked: Vec<_> = tools
        .iter()
        .filter(|t| AppValidator::extract_resource_uri(t).as_deref() == Some(WIDGET_URI))
        .collect();
    let required = linked
        .iter()
        .filter_map(|t| t.input_schema.get("required")?.as_array().map(Vec::len))
        .sum();
    (linked.len(), required)
}

#[tokio::test(flavor = "multi_thread")]
async fn visual_generate_fixture_skeleton() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    let (tool_count, required_count) = linked_tools(&fixture.url).await;
    assert!(tool_count > 0, "the fixture must link at least one tool");

    let dir = tempfile::tempdir().expect("tempdir");
    let out_path = dir.path().join("g.visual.yaml");
    let args = vec![
        "test".to_string(),
        "generate".to_string(),
        "--visual".to_string(),
        fixture.url.clone(),
        "--output".to_string(),
        out_path.display().to_string(),
    ];
    let out = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_cargo-pmcp"))
            .args(&args)
            .output()
            .expect("spawn cargo-pmcp")
    })
    .await
    .expect("join the cargo-pmcp run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "generate --visual failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let text = std::fs::read_to_string(&out_path).expect("read the skeleton");
    let scenario = TestScenario::from_file(&out_path)
        .unwrap_or_else(|e| panic!("skeleton does not parse: {e:#}\n{text}"));
    scenario
        .validate()
        .unwrap_or_else(|e| panic!("skeleton does not validate: {e:#}\n{text}"));

    // Attribute-form hooks, and `card`, which the widget sets from script.
    for id in [
        "shortlist",
        "card",
        "card-title",
        "save-toggle",
        "card-status",
    ] {
        assert_eq!(
            scenario.selectors.get(id).map(String::as_str),
            Some(format!("[data-testid=\"{id}\"]").as_str()),
            "selector `{id}` missing or wrong\n{text}"
        );
    }

    let opens: Vec<(&str, &str)> = scenario
        .steps
        .iter()
        .filter_map(|s| match &s.operation {
            Operation::UiOpen { tool, ready, .. } => Some((
                tool.as_deref()
                    .expect("a generated skeleton emits only the tool form"),
                ready.as_str(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        opens.len(),
        tool_count,
        "one ui_open per widget-linked tool\n{text}"
    );
    for (tool, ready) in &opens {
        assert_eq!(*ready, format!("{tool}_ready"), "ready of {tool}");
        let value = scenario
            .selectors
            .get(*ready)
            .expect("ready selector defined");
        assert!(value.starts_with("FILL IN"), "{ready} = {value}");
    }

    let fill_ins = text.matches("FILL IN").count();
    assert!(
        fill_ins >= opens.len() + required_count,
        "expected at least {} FILL IN markers, found {fill_ins}\n{text}",
        opens.len() + required_count
    );
    assert!(
        stdout.contains(&out_path.display().to_string()),
        "the path is printed: {stdout}"
    );
}
