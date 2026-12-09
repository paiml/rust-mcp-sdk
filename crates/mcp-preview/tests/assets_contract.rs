//! Asset-string contract tests over the SHIPPED widget-runtime bundle and the
//! preview host page.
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

/// The preview host page mcp-preview serves at `/`.
const HOST: &str = include_str!("../assets/index.html");

/// Number of non-overlapping occurrences of `needle` in the shipped bundle.
fn count(needle: &str) -> usize {
    BUNDLE.matches(needle).count()
}

/// Number of non-overlapping occurrences of `needle` in the host page.
fn host_count(needle: &str) -> usize {
    HOST.matches(needle).count()
}

/// Positive control: the host page is the preview page with its widget frame
/// and its wrapper, not an empty or foreign file.
fn assert_is_host_page() {
    assert!(
        HOST.len() > 50_000,
        "host page is suspiciously small ({} bytes)",
        HOST.len()
    );
    assert!(
        host_count(r#"id="widget-frame""#) == 1,
        "positive control: the host page has no widget frame — wrong file?"
    );
    assert!(
        host_count("wrapWidgetHtml") >= 1,
        "positive control: the host page has no wrapWidgetHtml wrapper"
    );
}

/// The text of `HOST` from the first `start` to the first `end` after it.
fn host_slice(start: &str, end: &str) -> &'static str {
    let from = HOST
        .find(start)
        .unwrap_or_else(|| panic!("`{start}` not found in the host page"));
    let rest = &HOST[from..];
    let to = rest
        .find(end)
        .unwrap_or_else(|| panic!("`{end}` not found after `{start}`"));
    &rest[..to]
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

#[test]
fn assets_ids_accept_string_or_number() {
    assert_is_widget_runtime();
    assert!(
        count("_handleMessage") >= 1,
        "positive control: PostMessageTransport._handleMessage is missing"
    );
    let uses = count("isJsonRpcId(");
    assert!(
        uses >= 3,
        "expected the isJsonRpcId definition and both _handleMessage id checks, found {uses}"
    );
    assert_eq!(
        count(r#"typeof data.id === "number""#),
        0,
        "a number-only id check remains, so string-id requests go unanswered"
    );
}

#[test]
fn assets_transport_has_on_send() {
    assert_is_widget_runtime();
    let hooks = count("onSend");
    assert!(
        hooks >= 3,
        "expected the onSend option to be stored, called and passed by AppBridge, found {hooks}"
    );
}

#[test]
fn assets_call_server_tool_returns_error_text() {
    assert_is_widget_runtime();
    assert_eq!(
        count("content: [], isError: true"),
        0,
        "callServerTool still returns an empty-content error, dropping the server's text"
    );
    assert_eq!(
        count("String(r.content"),
        0,
        "WidgetRuntime.callTool still stringifies the content array as the error"
    );
    assert_eq!(
        count("content?.[0]?.text"),
        0,
        "the compat shim still reads only the first content block's text"
    );
    let helper = count("firstTextOf");
    assert!(
        helper >= 2,
        "expected firstTextOf to be defined and shared, found {helper}"
    );
}

// =============================================================================
// Host page (index.html): D-11 sandbox, D-04 bridge log, D-12 model context
// =============================================================================

#[test]
fn assets_wrapper_has_no_parent_runtime_access() {
    assert_is_host_page();
    assert_eq!(
        host_count("window.parent.previewRuntime"),
        0,
        "the widget wrapper still reads the host runtime through its parent, which a sandboxed frame cannot"
    );
}

#[test]
fn assets_host_has_no_frame_property_access() {
    assert_is_host_page();
    for forbidden in [
        "contentDocument",
        "contentWindow.openai",
        "contentWindow?.openai",
    ] {
        assert_eq!(
            host_count(forbidden),
            0,
            "the host still reaches into the sandboxed frame with `{forbidden}`"
        );
    }
}

#[test]
fn assets_load_widget_sets_sandbox() {
    assert_is_host_page();
    let load = host_slice("loadWidget(html) {", "frame.srcdoc = ");
    assert!(
        load.contains("setAttribute('sandbox', 'allow-scripts')"),
        "loadWidget does not sandbox the frame before setting srcdoc"
    );
    assert!(
        load.contains("removeAttribute('sandbox')"),
        "loadWidget has no unsandboxed path for --unsandboxed-widget"
    );
    assert!(
        load.contains("widget_sandbox === false"),
        "loadWidget does not read widget_sandbox from /api/config"
    );
}

#[test]
fn assets_bridge_entries_carry_seq_t_epoch() {
    assert_is_host_page();
    for needle in ["widgetEpoch", "automationLog", "automationDropped"] {
        assert!(host_count(needle) >= 2, "`{needle}` is missing or unused");
    }
    let add = host_slice("addEntry(entry) {", "\n      }\n");
    for field in [
        "seq:",
        "t:",
        "epoch:",
        "incoming:",
        "kind:",
        "id:",
        "method:",
        "label:",
        "raw:",
    ] {
        assert!(
            add.contains(field),
            "addEntry does not set the shared-schema field `{field}`"
        );
    }
    assert!(
        host_count("AUTOMATION_LOG_CAP = 20000") == 1,
        "the automation log cap is not 20000"
    );
}

#[test]
fn assets_automation_api() {
    assert_is_host_page();
    assert!(host_count("automation") >= 2);
    let api = host_slice("this.automation = Object.freeze({", "\n        });");
    for member in [
        "since(",
        "entries(",
        "pending()",
        "lastT()",
        "lastSeq()",
        "epoch()",
        "now()",
        "modelContext()",
    ] {
        assert!(
            api.contains(member),
            "previewRuntime.automation lacks `{member}`"
        );
    }
    let since = host_slice("since(seq, withRaw) {", "\n      }\n");
    assert!(
        since.contains("{ entries, dropped, next_seq: "),
        "since() does not return {{ entries, dropped, next_seq }}"
    );
    assert!(
        since.contains("automationDroppedThrough"),
        "since() does not report entries the cap evicted"
    );
}

#[test]
fn assets_app_bridge_wired_hooks() {
    assert_is_host_page();
    let bridge = host_slice("new AppBridge({", "});");
    assert!(
        bridge.contains("onSend:"),
        "AppBridge is not given the onSend logging hook"
    );
    assert!(
        bridge.contains("onModelContext:"),
        "AppBridge is not given the onModelContext hook"
    );
    assert!(host_count("logOutgoingRaw") >= 2);
}

#[test]
fn assets_model_context_tab() {
    assert_is_host_page();
    assert_eq!(host_count(r#"data-tab="model-context""#), 1);
    assert_eq!(host_count(r#"id="tab-model-context""#), 1);
    assert_eq!(host_count(r#"id="model-context-log""#), 1);
}

#[test]
fn assets_tool_call_forwards_is_error() {
    assert_is_host_page();
    let handler = host_slice("createToolCallHandler()", "loadWidget(html)");
    assert!(
        handler.contains("isError: !!"),
        "createToolCallHandler does not forward the server's isError"
    );
    assert!(
        !handler.contains("isError: false"),
        "createToolCallHandler still forces isError: false"
    );
    assert!(
        handler.contains("structuredContent"),
        "createToolCallHandler drops structuredContent"
    );
}

#[test]
fn assets_host_dom_contract() {
    assert_is_host_page();
    for needle in [
        r#"class="tool-item" data-name="#,
        r#"id="args-editor""#,
        r#"id="execute-btn""#,
    ] {
        assert!(
            host_count(needle) >= 1,
            "the visual driver depends on `{needle}` in the host page"
        );
    }
}

#[test]
fn assets_every_message_listener_checks_source() {
    assert_is_host_page();
    let mut listeners = 0;
    for marker in ["addEventListener('message'", "addEventListener(\"message\""] {
        for (at, _) in HOST.match_indices(marker) {
            listeners += 1;
            let after = &HOST[at..];
            let window = &after[..after.len().min(300)];
            assert!(
                window.contains("if (!fromWidget(")
                    || window.contains("if (!fromParent(")
                    || window.contains("if (!fromPopup("),
                "a message listener does not authenticate its sender first:\n{window}"
            );
        }
    }
    assert!(
        listeners >= 4,
        "positive control: expected at least 4 message listeners, found {listeners}"
    );
}

#[test]
fn assets_untrusted_values_rendered_as_text() {
    assert_is_host_page();
    assert_eq!(
        host_count("${entry.method}"),
        0,
        "a widget-supplied method name is still interpolated into HTML"
    );
    let render = host_slice("setModelContext(params) {", "\n      }\n");
    assert!(
        render.contains("textContent"),
        "positive control: setModelContext renders nothing as text"
    );
    assert!(
        !render.contains("innerHTML ="),
        "setModelContext renders widget-supplied context through innerHTML"
    );
}

#[test]
fn assets_transport_destroy_and_source_guard() {
    assert_is_widget_runtime();
    assert!(
        count("_targetWindow") >= 1,
        "positive control: PostMessageTransport._targetWindow is missing"
    );
    assert!(
        count("_destroyed") >= 2,
        "PostMessageTransport has no destroyed guard"
    );
    assert!(
        count("event.source !== this._targetWindow") >= 1,
        "PostMessageTransport does not check the sending window"
    );
}
