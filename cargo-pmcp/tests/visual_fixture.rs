//! Tests for the shortlist fixture behind the `visual_shortlist` example (Phase 130, D-20).
//!
//! The fixture module is mounted with `#[path]`, exactly as the example mounts it.
//! Every test starts its OWN fixture on a free port, so no two tests share recorder
//! state. Every input these tests read lives inside cargo-pmcp; the drift check
//! against mcp-tester's canonical scenario is the repository-level
//! `scripts/check-visual-fixture-sync.sh`.

// Why: the fixture module is shared with the visual_shortlist example, and each
// mount site uses a different subset of its items.
#[allow(dead_code)]
#[path = "../examples/fixtures/visual/fixture_server.rs"]
mod fixture_server;

use fixture_server::{start_fixture, FailMode, SAVE_FAILURE_TEXT, WIDGET_URI};
use mcp_tester::{ServerTester, TestStatus};
use pmcp::types::{CallToolResult, Content, ReadResourceResult};
use serde_json::{json, Value};
use std::time::Duration;

/// Connect an initialized tester to a fixture URL.
async fn connect(url: &str) -> ServerTester {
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
    tester
}

fn widget_html(result: &ReadResourceResult) -> String {
    result
        .contents
        .iter()
        .find_map(|c| match c {
            Content::Resource { text: Some(t), .. } => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn visual_fixture_serves_widget_linked_tools() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    let mut tester = connect(&fixture.url).await;

    let tools = tester.list_tools().await.expect("tools/list").tools;
    for name in ["show_shortlist", "save_episode"] {
        let tool = tools
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("tool `{name}` not listed"));
        let meta = serde_json::to_value(&tool._meta).expect("serialize _meta");
        assert_eq!(
            meta.pointer("/ui/resourceUri").and_then(|v| v.as_str()),
            Some(WIDGET_URI),
            "tool `{name}` must link {WIDGET_URI}; _meta = {meta}"
        );
    }

    let widget = tester
        .read_resource(WIDGET_URI)
        .await
        .expect("resources/read");
    let html = widget_html(&widget);
    assert!(
        html.contains(r#"data-testid="shortlist""#),
        "widget HTML must carry the shortlist test id"
    );
    assert!(
        html.contains("'ctx-'"),
        "widget must send its model-context update with a string id"
    );
}

#[tokio::test]
async fn visual_fixture_binds_loopback_only() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    assert!(
        fixture.url.starts_with("http://127.0.0.1:"),
        "fixture must bind loopback only, got {}",
        fixture.url
    );
}

/// The first text block of a tool result, if any.
fn first_text(result: &CallToolResult) -> Option<&str> {
    result.content.iter().find_map(|c| match c {
        Content::Text { text } => Some(text.as_str()),
        _ => None,
    })
}

/// Recorded `save_episode` arguments, in arrival order.
fn recorded_saves(fixture: &fixture_server::Fixture) -> Vec<Value> {
    fixture
        .state
        .calls_to("save_episode")
        .into_iter()
        .map(|c| c.args)
        .collect()
}

fn is_saved(fixture: &fixture_server::Fixture, id: &str) -> bool {
    fixture
        .state
        .episodes()
        .iter()
        .any(|e| e.id == id && e.saved)
}

#[tokio::test]
async fn visual_fixture_save_normal() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    let mut tester = connect(&fixture.url).await;

    let result = match tester
        .call_tool_raw("save_episode", json!({ "id": "ep-1" }))
        .await
    {
        Ok(result) => result,
        Err(e) => panic!("a normal save must not be a protocol error: {e}"),
    };
    assert!(!result.is_error, "a normal save must not set isError");
    let structured = result
        .structured_content
        .clone()
        .expect("a normal save returns structured content");
    assert_eq!(structured.pointer("/id"), Some(&json!("ep-1")));
    assert_eq!(structured.pointer("/saved"), Some(&json!(true)));
    assert_eq!(structured.pointer("/episodes/0/saved"), Some(&json!(true)));
    assert!(
        is_saved(&fixture, "ep-1"),
        "ep-1 must be saved on the server"
    );
    assert_eq!(recorded_saves(&fixture), vec![json!({ "id": "ep-1" })]);
}

#[tokio::test]
async fn visual_fixture_fail_mode_tool_error() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    fixture.state.set_fail_mode(FailMode::ToolError);
    let mut tester = connect(&fixture.url).await;

    match tester
        .call_tool_raw("save_episode", json!({ "id": "ep-1" }))
        .await
    {
        Err(e) => assert!(
            e.to_string().contains(SAVE_FAILURE_TEXT),
            "the protocol error must carry `{SAVE_FAILURE_TEXT}`, got: {e}"
        ),
        Ok(result) => panic!(
            "ToolError must be a protocol error with no result, got a result \
             (isError = {}, text = {:?})",
            result.is_error,
            first_text(&result)
        ),
    }
    assert!(!is_saved(&fixture, "ep-1"), "a failed save must not save");
    assert_eq!(recorded_saves(&fixture), vec![json!({ "id": "ep-1" })]);
}

#[tokio::test]
async fn visual_fixture_fail_mode_is_error_result() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    fixture.state.set_fail_mode(FailMode::IsErrorResult);
    let mut tester = connect(&fixture.url).await;

    match tester
        .call_tool_raw("save_episode", json!({ "id": "ep-1" }))
        .await
    {
        Ok(result) => {
            assert!(result.is_error, "IsErrorResult must set isError: true");
            assert_eq!(first_text(&result), Some(SAVE_FAILURE_TEXT));
            assert!(
                result.structured_content.is_none(),
                "an isError result carries no shortlist"
            );
        },
        Err(e) => panic!("IsErrorResult must be a successful response, got a protocol error: {e}"),
    }
    assert!(!is_saved(&fixture, "ep-1"), "a failed save must not save");
    assert_eq!(recorded_saves(&fixture), vec![json!({ "id": "ep-1" })]);
}

#[tokio::test]
async fn visual_fixture_input_contract() {
    let fixture = start_fixture(0, 0).await.expect("start fixture");
    let mut tester = connect(&fixture.url).await;

    // show_shortlist takes no arguments and lists ep-1..ep-3 with the contract titles.
    let shown = tester
        .call_tool_raw("show_shortlist", json!({}))
        .await
        .expect("show_shortlist");
    let episodes = shown
        .structured_content
        .and_then(|v| v.get("episodes").cloned())
        .expect("show_shortlist returns episodes");
    let pairs: Vec<(String, String)> = episodes
        .as_array()
        .expect("episodes is an array")
        .iter()
        .map(|e| {
            (
                e["id"].as_str().unwrap_or("").into(),
                e["title"].as_str().unwrap_or("").into(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("ep-1".into(), "The Lighthouse Keeper's Ledger".into()),
            ("ep-2".into(), "Why Bridges Sing".into()),
            ("ep-3".into(), "A Short History of Queues".into()),
        ]
    );

    // An unknown id is recorded, then rejected as a protocol error.
    match tester
        .call_tool_raw("save_episode", json!({ "id": "probe" }))
        .await
    {
        Err(e) => assert!(
            e.to_string().contains("unknown episode: probe"),
            "unknown id must be rejected with `unknown episode: probe`, got: {e}"
        ),
        Ok(result) => panic!(
            "unknown id must be a protocol error, got isError = {}",
            result.is_error
        ),
    }
    assert_eq!(recorded_saves(&fixture), vec![json!({ "id": "probe" })]);

    // A wrong argument name fails typed deserialization and is never recorded. The
    // typed tool rejects it with `Error::ToolRejected`, which the server sends as an
    // `isError` result rather than a protocol error.
    let rejected = tester
        .call_tool_raw("save_episode", json!({ "episode_id": "ep-1" }))
        .await
        .expect("a typed-deserialization rejection is a result, not a protocol error");
    assert!(
        rejected.is_error,
        "a wrong field must be rejected, got a successful save"
    );
    assert!(
        first_text(&rejected).is_some_and(|t| t.contains("Invalid arguments")),
        "the rejection must name the invalid arguments, got {:?}",
        first_text(&rejected)
    );
    assert_eq!(
        recorded_saves(&fixture),
        vec![json!({ "id": "probe" })],
        "`episode_id` must not reach the recorder"
    );
    assert!(!is_saved(&fixture, "ep-1"));
}

#[test]
fn visual_fixture_package_lists_inputs() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let output = std::process::Command::new(&cargo)
        .args([
            "package",
            "--list",
            "--allow-dirty",
            "--manifest-path",
            manifest,
        ])
        .output()
        .unwrap_or_else(|e| panic!("could not spawn `{cargo} package --list`: {e}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "`cargo package --list` failed ({}):\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let listed: std::collections::HashSet<&str> = stdout.lines().map(str::trim).collect();
    assert!(
        listed.len() > 100,
        "package list is implausibly short: {}",
        listed.len()
    );
    for input in [
        "examples/visual_shortlist.rs",
        "examples/fixtures/visual/fixture_server.rs",
        "examples/fixtures/visual/shortlist.html",
        "examples/fixtures/visual/shortlist-w6-w8.visual.yaml",
        "tests/visual_fixture.rs",
    ] {
        assert!(
            listed.contains(input),
            "the published crate must include `{input}`"
        );
    }
}
