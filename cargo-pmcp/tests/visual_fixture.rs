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

use fixture_server::{start_fixture, WIDGET_URI};
use mcp_tester::{ServerTester, TestStatus};
use pmcp::types::{Content, ReadResourceResult};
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
