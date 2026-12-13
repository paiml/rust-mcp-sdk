//! G-130-R3-03 (130-23): synthetic results reach the widget with no MCP server.

use super::*;

/// G-130-R3-03 (130-23): with no MCP server at all, a synthetic result renders
/// a widget read from `widgets_dir` and reaches it as exactly one
/// `ui/notifications/tool-result`, whose params are built by the same rule as
/// a host-run result's (`_meta: {}`, `isError` only when set).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn synthetic_result_reaches_widget_without_server() {
    let Some((_dir, mut driver)) = synthetic_preview().await else {
        return;
    };
    let cursor = driver.begin_step().await.expect("begin step");
    let spec = synthetic(
        "ui://app/cards",
        json!({"q": "rust"}),
        SyntheticDelivery::Result(json!({"structuredContent": {"items": ["a", "b", "c"]}})),
    );
    driver
        .open_synthetic(&spec, SYNTH_READY)
        .await
        .expect("render the synthetic result");
    let cards = driver
        .count(r#"[data-testid="card"]"#)
        .await
        .expect("count cards");
    assert_eq!(cards, 3, "the widget drew the delivered items");

    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert_eq!(results.len(), 1, "exactly one tool result: {results:?}");
    assert_eq!(
        results[0],
        json!({"structuredContent": {"items": ["a", "b", "c"]}, "_meta": {}}),
        "the params follow the host-run rule"
    );
    let inputs = host_notes(&driver, cursor, "ui/notifications/tool-input").await;
    assert_eq!(inputs, vec![json!({"q": "rust"})], "the tool input");

    let cursor = driver.begin_step().await.expect("begin step");
    let spec = synthetic(
        "ui://app/cards",
        json!({}),
        SyntheticDelivery::Result(json!({
            "structuredContent": {"items": []},
            "isError": true,
            "content": [{"type": "text", "text": "boom"}]
        })),
    );
    driver
        .open_synthetic(&spec, SYNTH_READY)
        .await
        .expect("render the synthetic error result");
    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert_eq!(results.len(), 1, "exactly one tool result: {results:?}");
    assert_eq!(
        results[0],
        json!({
            "structuredContent": {"items": []},
            "content": [{"type": "text", "text": "boom"}],
            "_meta": {},
            "isError": true
        }),
        "an error result is flagged like a host-run one"
    );
    close_checked(driver).await;
}

/// G-130-R3-03 (130-23): a malformed result is delivered byte for byte as the
/// tool-result params.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn synthetic_malformed_result_is_delivered_verbatim() {
    let Some((_dir, mut driver)) = synthetic_preview().await else {
        return;
    };
    let raw = json!({"structuredContent": "not-an-object", "extra": [1, 2]});
    let cursor = driver.begin_step().await.expect("begin step");
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/cards",
                json!({}),
                SyntheticDelivery::Malformed(raw.clone()),
            ),
            SYNTH_READY,
        )
        .await
        .expect("render the malformed result");
    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert_eq!(results.len(), 1, "exactly one tool result: {results:?}");
    assert_eq!(results[0], raw, "the malformed value is sent verbatim");
    let state = driver
        .attr(r#"[data-testid="list"]"#, "data-state")
        .await
        .expect("read data-state");
    assert_eq!(state, json!("malformed"));
    close_checked(driver).await;
}

/// G-130-R3-03 (130-23): a loading open delivers the tool input and no tool
/// result; an open of a widget that does not exist fails with a `NotFound`
/// selector error for its `ready`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn synthetic_loading_delivers_input_only() {
    let Some((_dir, mut driver)) = synthetic_preview().await else {
        return;
    };
    let cursor = driver.begin_step().await.expect("begin step");
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/cards",
                json!({"q": "slow"}),
                SyntheticDelivery::Loading,
            ),
            SYNTH_LOADING,
        )
        .await
        .expect("render the loading state");
    let inputs = host_notes(&driver, cursor, "ui/notifications/tool-input").await;
    assert_eq!(inputs, vec![json!({"q": "slow"})], "the tool input");
    let results = host_notes(&driver, cursor, "ui/notifications/tool-result").await;
    assert!(
        results.is_empty(),
        "no tool result while loading: {results:?}"
    );

    let err = driver
        .open_synthetic(
            &synthetic("ui://app/nope", json!({}), SyntheticDelivery::Loading),
            SYNTH_LOADING,
        )
        .await
        .expect_err("a missing widget cannot match ready");
    let selector = err
        .downcast_ref::<SelectorError>()
        .unwrap_or_else(|| panic!("a selector error, got {err:#}"));
    assert_eq!(selector.kind, SelectorErrorKind::NotFound, "{err:#}");
    close_checked(driver).await;
}
