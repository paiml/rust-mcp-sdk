//! Asset-string contract tests over the SHIPPED widget-runtime bundle.
//!
//! `assets/widget-runtime.mjs` is generated from `packages/widget-runtime/src`
//! (`npm run build`, then a copy of `dist/browser/browser.mjs`). It is never
//! edited by hand. These tests read the shipped file, so a later rebuild that
//! drops one of the Phase 130 host-fidelity fixes fails here.
//!
//! Every absence check sits next to a positive control in the same test, so an
//! empty or wrong `include_str!` cannot pass by finding nothing.

/// The bundle mcp-preview serves to widgets.
const BUNDLE: &str = include_str!("../assets/widget-runtime.mjs");

/// Number of non-overlapping occurrences of `needle` in the shipped bundle.
fn count(needle: &str) -> usize {
    BUNDLE.matches(needle).count()
}

/// Positive control: the bundle is the widget runtime, not an empty or foreign file.
fn assert_is_widget_runtime() {
    assert!(
        BUNDLE.len() > 10_000,
        "bundle is suspiciously small ({} bytes)",
        BUNDLE.len()
    );
    assert!(
        count("callServerTool(") >= 1,
        "positive control: the bundle has no callServerTool( — wrong file?"
    );
}

#[test]
fn assets_app_has_update_model_context() {
    assert_is_widget_runtime();
    assert!(
        count("updateModelContext(") >= 1,
        "App.updateModelContext( is missing from the shipped bundle"
    );
    let sends = count("ui/update-model-context");
    assert!(
        sends >= 2,
        "expected the App sender and the AppBridge handler to both name ui/update-model-context, found {sends}"
    );
}

#[test]
fn assets_bridge_calls_on_model_context() {
    assert_is_widget_runtime();
    assert!(
        count("ui/update-model-context") >= 1,
        "positive control: the bridge's ui/update-model-context case is missing"
    );
    assert!(
        count("onModelContext") >= 1,
        "AppBridge does not call the onModelContext host hook"
    );
}
