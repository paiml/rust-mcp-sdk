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

/// D-11 / WR-01 (130-16): the shipped AppBridge opens `ui/openLink` URLs only
/// through the http/https scheme gate, and refuses the rest.
#[test]
fn assets_open_link_allows_http_only() {
    assert_is_widget_runtime();
    assert!(
        count("ui/openLink") >= 1,
        "positive control: the bridge's ui/openLink case is missing from the bundle"
    );
    let gate = count("externalLinkHref");
    assert!(
        gate >= 2,
        "expected externalLinkHref to be defined and used by ui/openLink, found {gate}"
    );
    assert!(
        count("only http and https") >= 1,
        "the shipped bundle does not refuse non-web ui/openLink URLs"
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
    // Since G-130-R5-02 (130-38) the sandbox rule lives in createWidgetFrame,
    // which builds the fresh element every load uses before its srcdoc is set.
    let load = host_slice("loadWidget(html) {", "frame.srcdoc = ");
    assert!(
        load.contains("this.createWidgetFrame()"),
        "loadWidget does not build its frame with createWidgetFrame before setting srcdoc"
    );
    let create = host_slice("createWidgetFrame() {", "\n      }\n");
    assert!(
        create.contains("setAttribute('sandbox', 'allow-scripts')"),
        "createWidgetFrame does not sandbox the frame"
    );
    assert!(
        create.contains("removeAttribute('sandbox')"),
        "createWidgetFrame has no unsandboxed path for --unsandboxed-widget"
    );
    assert!(
        create.contains("widget_sandbox === false"),
        "createWidgetFrame does not read widget_sandbox from /api/config"
    );
}

/// G-130-R5-02 (130-38): every widget load replaces the frame ELEMENT, so a
/// previous document's window can never pass `fromWidget`'s source check.
/// loadWidget builds a fresh frame, swaps it in, binds the AppBridge to it and
/// only then sets srcdoc; createWidgetFrame keeps the id and the sandbox rule.
#[test]
fn assets_load_widget_replaces_frame() {
    assert_is_host_page();
    let load = host_slice("loadWidget(html) {", "\n      }\n");
    assert!(
        load.contains("this.createWidgetFrame()"),
        "loadWidget does not build a fresh frame with createWidgetFrame"
    );
    let at = |needle: &str| {
        load.find(needle)
            .unwrap_or_else(|| panic!("loadWidget has no `{needle}`"))
    };
    let (swap, bridge, srcdoc) = (at(".replaceWith("), at("new AppBridge("), at(".srcdoc ="));
    assert!(
        swap < bridge && bridge < srcdoc,
        "loadWidget must replace the frame ({swap}), then bind the AppBridge ({bridge}), \
         then set srcdoc ({srcdoc})"
    );
    let create = host_slice("createWidgetFrame() {", "\n      }\n");
    for needle in [
        "'widget-frame'",
        "'allow-scripts'",
        "widget_sandbox === false",
    ] {
        assert!(
            create.contains(needle),
            "createWidgetFrame lacks `{needle}`"
        );
    }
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
        "hostCallsDone()",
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

/// H1 (130-18): every finished host tool run is counted, including the early
/// returns, so a driver knows the host is done with a call that loaded no
/// widget.
#[test]
fn assets_execute_tool_counts_host_calls() {
    assert_is_host_page();
    let exec = host_slice("async executeTool() {", "async runSelectedTool() {");
    assert!(
        exec.contains("this.runSelectedTool()"),
        "positive control: executeTool does not run the selected tool"
    );
    assert!(
        exec.contains("finally"),
        "executeTool does not count the run in a finally block"
    );
    assert!(
        exec.contains("hostCallsDone += 1"),
        "executeTool does not increment hostCallsDone"
    );
    assert!(
        host_count("this.hostCallsDone = 0;") == 1,
        "PreviewRuntime does not initialise hostCallsDone"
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

/// WR-07 (130-16): when the host runs a tool itself, the tool-result
/// notification it sends the widget carries the server's `isError`.
#[test]
fn assets_tool_result_notification_forwards_is_error() {
    assert_is_host_page();
    // 130-23 moved the params into the shared toolResultParams helper, which
    // handleToolResponse and renderSynthetic both use.
    let params = host_slice("toolResultParams(result, responseMeta) {", "\n      }\n");
    assert!(
        params.contains("structuredContent"),
        "positive control: the toolResultParams slice does not hold the notification params"
    );
    assert!(
        params.contains("isError"),
        "handleToolResponse drops isError from the host's own tool-result notification"
    );
    let handler = host_slice("async handleToolResponse(", "\n      }\n");
    assert!(
        handler.contains("this.toolResultParams(result, responseMeta)"),
        "handleToolResponse does not build its params with toolResultParams"
    );
}

/// G-130-R3-03 (130-23): a synthetic result reaches the widget through the
/// SAME page code as a host-run tool result: one tool-result and one
/// tool-input send site, in deliverToolResult, which handleToolResponse and
/// renderSynthetic both call; renderSynthetic is counted in hostCallsDone.
#[test]
fn assets_synthetic_result_shares_tool_result_delivery() {
    assert_is_host_page();
    assert_eq!(
        host_count("'ui/notifications/tool-result'"),
        1,
        "the page must have exactly one tool-result send site"
    );
    assert_eq!(
        host_count("'ui/notifications/tool-input'"),
        1,
        "the page must have exactly one tool-input send site"
    );
    assert!(
        host_count("deliverToolResult(") >= 3,
        "deliverToolResult must be defined and called by both delivery paths"
    );
    let deliver = host_slice("async deliverToolResult(", "\n      }\n");
    assert!(
        deliver.contains("'ui/notifications/tool-result'")
            && deliver.contains("'ui/notifications/tool-input'"),
        "the tool-input and tool-result sends must live in deliverToolResult"
    );
    let synthetic = host_slice("async renderSynthetic(", "\n      }\n");
    assert!(
        synthetic.contains("hostCallsDone += 1") && synthetic.contains("finally"),
        "renderSynthetic must count itself in hostCallsDone in a finally block"
    );
    assert!(
        synthetic.contains("deliverToolResult("),
        "renderSynthetic must deliver through deliverToolResult"
    );
    assert!(
        synthetic.contains("this.toolResultParams("),
        "a synthetic result's params must come from toolResultParams"
    );
    let handler = host_slice("async handleToolResponse(", "\n      }\n");
    assert!(
        handler.contains("deliverToolResult("),
        "handleToolResponse must deliver through deliverToolResult"
    );
    let api = host_slice("this.automation = Object.freeze({", "\n        });");
    assert!(
        api.contains("renderSynthetic(spec)"),
        "previewRuntime.automation lacks renderSynthetic"
    );
}

/// G-130-R5-01 (130-37), T-130-126: the host page sends tool input and tool
/// results under the spec names only, as real hosts do. It quotes neither
/// short legacy tool-data name, and `sendWidgetNotification` takes one method
/// and posts one message, so the bundled App (whose alias map routes both
/// names to one handler) runs each handler once per delivery.
#[test]
fn assets_tool_data_uses_spec_names_only() {
    assert_is_host_page();
    assert!(
        host_count("'ui/notifications/tool-result'") >= 1
            && host_count("'ui/notifications/tool-input'") >= 1,
        "positive control: the host page sends the spec tool-data names"
    );
    assert_eq!(
        host_count("'ui/toolResult'"),
        0,
        "the host page must not send the short legacy tool-result name"
    );
    assert_eq!(
        host_count("'ui/toolInput'"),
        0,
        "the host page must not send the short legacy tool-input name"
    );
    let send = host_slice("sendWidgetNotification(method, params) {", "\n      }\n");
    let posts = send.matches("postMessage(").count() + send.matches("postToWidget(").count();
    assert_eq!(
        posts, 1,
        "sendWidgetNotification must post exactly one message per call:\n{send}"
    );
    assert!(
        !send.contains("for ("),
        "sendWidgetNotification must not loop over method names:\n{send}"
    );
    let deliver = host_slice("async deliverToolResult(", "\n      }\n");
    assert_eq!(
        deliver.matches("this.sendWidgetNotification(").count(),
        2,
        "deliverToolResult sends one tool-input and one tool-result, nothing more"
    );
    assert!(
        deliver.contains("this.sendWidgetNotification('ui/notifications/tool-input', toolInput)")
            && deliver.contains(
                "this.sendWidgetNotification('ui/notifications/tool-result', resultParams)"
            ),
        "deliverToolResult must send the spec names through the one-method sender"
    );
}

#[test]
fn assets_host_dom_contract() {
    assert_is_host_page();
    for needle in [r#"id="args-editor""#, r#"id="execute-btn""#] {
        assert!(
            host_count(needle) >= 1,
            "the visual driver depends on `{needle}` in the host page"
        );
    }
    // The tool list is built with the DOM (130-14): the driver finds a
    // `.tool-item` by `dataset.name`.
    let render = host_slice("renderToolList() {", "\n      }\n");
    for needle in ["className = 'tool-item'", "dataset.name = tool.name"] {
        assert!(
            render.contains(needle),
            "the visual driver depends on renderToolList setting `{needle}`"
        );
    }
}

/// Skip ASCII whitespace (newlines included) from `at`.
fn skip_ws(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && bytes[at].is_ascii_whitespace() {
        at += 1;
    }
    at
}

/// The index just past the string literal opening at `at` (`'`, `"` or a
/// backtick), or `None` when there is no literal there, it is unterminated, or
/// it is a template literal with a `${...}` placeholder.
fn skip_literal(bytes: &[u8], at: usize) -> Option<usize> {
    let quote = *bytes.get(at)?;
    if !matches!(quote, b'\'' | b'"' | b'`') {
        return None;
    }
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'$' if quote == b'`' && bytes.get(i + 1) == Some(&b'{') => return None,
            c if c == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Whether `rhs`, the text after an `innerHTML =`, is a constant up to the
/// statement's end: one or more string literals (no `${...}` placeholders)
/// joined by `+` only, ending at `;` or the end of the input. Anything else (an
/// identifier, a call, a parenthesis) is not constant.
fn rhs_is_constant(rhs: &str) -> bool {
    let bytes = rhs.as_bytes();
    let mut at = skip_ws(bytes, 0);
    loop {
        let Some(end) = skip_literal(bytes, at) else {
            return false;
        };
        at = skip_ws(bytes, end);
        match bytes.get(at) {
            None | Some(b';') => return true,
            Some(b'+') => at = skip_ws(bytes, at + 1),
            Some(_) => return false,
        }
    }
}

#[test]
fn assets_inner_html_constant_checker_self_test() {
    for constant in [
        "''",
        r#"'<div class="empty-state">x</div>'"#,
        "`<div class=\"empty-state\">no placeholder</div>`;",
        "\n  '<div class=\"a\">' +\n  '</div>';\n  next();",
    ] {
        assert!(
            rhs_is_constant(constant),
            "a constant was rejected: {constant}"
        );
    }
    for dynamic in [
        "`<div>${message}</div>`",
        "'a' + x",
        "this.tools.map(t => t.name)",
        "'<p>' + (u || '') + '</p>'",
        "'unterminated",
    ] {
        assert!(
            !rhs_is_constant(dynamic),
            "a non-constant was accepted: {dynamic}"
        );
    }
}

/// Up to 120 characters of the host page from byte `at` (a char boundary).
fn snippet(at: usize) -> String {
    HOST[at..].chars().take(120).collect()
}

/// D-11 / CR-02 (130-14, T-130-79): no string supplied by the MCP server or
/// the widget reaches the host page as markup. Every `innerHTML` assignment
/// takes a constant, and the other HTML-parsing sinks are absent.
#[test]
fn assets_server_values_rendered_as_text() {
    assert_is_host_page();
    let mut assignments = 0;
    let mut dynamic = Vec::new();
    for (at, needle) in HOST.match_indices("innerHTML") {
        let bytes = HOST.as_bytes();
        let op = skip_ws(bytes, at + needle.len());
        let rest = &HOST[op..];
        assert!(
            !rest.starts_with("+="),
            "an innerHTML += appends markup: {}",
            snippet(at)
        );
        if !rest.starts_with('=') || rest.starts_with("==") {
            continue;
        }
        assignments += 1;
        if !rhs_is_constant(&rest[1..]) {
            let line = HOST[..at].matches('\n').count() + 1;
            dynamic.push(format!("line {line}: {}", snippet(at)));
        }
    }
    assert!(
        assignments >= 8,
        "positive control: only {assignments} innerHTML assignments found"
    );
    assert!(
        dynamic.is_empty(),
        "innerHTML assignments with a non-constant right-hand side:\n{}",
        dynamic.join("\n")
    );
    for sink in ["insertAdjacentHTML", "outerHTML =", "document.write("] {
        assert_eq!(host_count(sink), 0, "the host page uses `{sink}`");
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

/// Review-2 CR-01 (130-20, T-130-92): the host page's only navigation sink for
/// server-fed values is `window.open` inside `startLogin`, and `startLogin`
/// parses the authorization endpoint with `new URL` and checks it is http(s)
/// before anything is opened. The query is merged through `searchParams`, never
/// joined onto the endpoint string.
#[test]
fn assets_oauth_login_opens_web_endpoints_only() {
    assert_is_host_page();
    let login = host_slice("async startLogin()", "async _handleCallback(");
    assert!(
        host_count("window.open(") >= 1,
        "positive control: the host page has no window.open( at all"
    );
    assert_eq!(
        host_count("window.open("),
        login.matches("window.open(").count(),
        "every window.open( in the host page must be inside startLogin"
    );
    for needle in [
        "new URL(",
        "'https:'",
        "'http:'",
        "Refusing non-http(s) authorization endpoint",
        "Refusing authorization endpoint that is not an absolute URL",
        "searchParams",
        ".href",
    ] {
        assert!(login.contains(needle), "startLogin lacks `{needle}`");
    }
    let scheme_check = login.find("'https:'").expect("checked above");
    let open = login.find("window.open(").expect("counted above");
    assert!(
        scheme_check < open,
        "the http(s) check must come before window.open in startLogin"
    );
    assert!(
        !login.contains("authorization_endpoint + "),
        "startLogin joins the endpoint string to a query with `+`"
    );
    assert!(
        host_count("window.location.origin") >= 1,
        "positive control: the host page never names window.location.origin"
    );
    for sink in ["location.href =", "location.assign(", "location.replace("] {
        assert_eq!(host_count(sink), 0, "the host page navigates with `{sink}`");
    }
}

/// G-130-R3-01/02 (130-25, T-130-104, T-130-105): with no host environment
/// set, the page sends what it always did. `containerDimensions` is added
/// only inside the branch on a set frame size; the `dir` attribute can carry
/// only `ltr` or `rtl`; the locales that imply `rtl` are exactly he, ar, fa
/// and ur; the existing theme toggle is reused, not rebuilt; and no
/// host-context object carries a direction key, because every host-context
/// send goes through the one `hostContext()` builder.
#[test]
fn assets_environment_defaults_unchanged() {
    assert_is_host_page();

    // The builder: a PreviewRuntime method, closed at its 6-space indent.
    let builder = host_slice("hostContext() {", "\n      }\n");
    assert!(
        builder.contains("containerDimensions"),
        "positive control: the hostContext() builder never mentions containerDimensions"
    );
    let branch = "if (this.frameWidth || this.frameHeight) {";
    let at = builder
        .find(branch)
        .unwrap_or_else(|| panic!("hostContext() has no branch on a set frame size:\n{builder}"));
    assert!(
        !builder[..at].contains("containerDimensions"),
        "containerDimensions is set outside the frame-size branch:\n{builder}"
    );
    assert!(builder[at..].contains("containerDimensions"));
    for key in ["direction:", "dir:"] {
        assert!(
            !builder.contains(key),
            "the host context carries a direction key `{key}`:\n{builder}"
        );
    }
    assert_eq!(
        host_count("THEME_PALETTES[this.theme]"),
        1,
        "a second host-context literal beside the hostContext() builder"
    );
    for (name, start) in [
        ("loadWidget", "loadWidget(html) {"),
        ("emitGlobalsUpdate", "emitGlobalsUpdate() {"),
    ] {
        let body = host_slice(start, "\n      }\n");
        assert!(
            body.contains("this.hostContext()"),
            "{name} does not build its host context with hostContext()"
        );
    }

    // The wrapper writes dir= only after an ltr/rtl check.
    let wrapper = host_slice("wrapWidgetHtml(html) {", "<head>");
    let line = wrapper
        .lines()
        .find(|l| l.contains(r#"dir="${dir}""#))
        .unwrap_or_else(|| panic!("wrapWidgetHtml writes no dir attribute"));
    assert!(
        line.contains("dir === 'ltr'") && line.contains("dir === 'rtl'"),
        "the dir attribute is not guarded by an ltr/rtl check: {line}"
    );
    assert!(
        wrapper.contains(r#"<html lang="${lang}"${dirAttr}>"#),
        "the wrapper's html tag does not take the guarded attribute"
    );
    let listener = host_slice("data.method === 'preview/set-dir'", "}\n");
    assert!(
        listener.contains("dir === 'ltr' || dir === 'rtl'"),
        "the wrapper's preview/set-dir branch accepts other values: {listener}"
    );

    // The right-to-left locales, exactly.
    let implied = host_slice("impliedDir(locale) {", "\n      }\n");
    let list = implied
        .split_once("].includes(")
        .and_then(|(before, _)| before.rsplit_once('['))
        .map(|(_, inside)| inside)
        .unwrap_or_else(|| panic!("impliedDir names no language list:\n{implied}"));
    let languages: Vec<&str> = list
        .split(',')
        .map(|l| l.trim().trim_matches('\''))
        .collect();
    assert_eq!(languages, ["he", "ar", "fa", "ur"]);

    // The theme toggle is reused, not rebuilt.
    assert_eq!(host_count(r#"class="theme-toggle""#), 1);
    let toggle = host_slice(r#"<div class="theme-toggle">"#, "</div>");
    assert_eq!(toggle.matches(r#"data-theme="light""#).count(), 1);
    assert_eq!(toggle.matches(r#"data-theme="dark""#).count(), 1);
    let apply = host_slice("applyEnvironment(env) {", "\n      }\n");
    assert!(
        apply.contains("this.setTheme(env.theme)"),
        "a host environment's theme does not go through the existing setTheme"
    );
}

/// G-130-R3-01/02 (130-26): the page's live width selector and direction
/// toggle. The selector offers full, the provisional presets 320, 390 and 700
/// (labelled provisional: real host widths are unmeasured) and a custom value;
/// the toggle has one `ltr` and one `rtl` button; both go through
/// `applyEnvironment`, which keeps them in sync; and the theme toggle is still
/// the one that was there (reused, not rebuilt).
#[test]
fn assets_environment_controls() {
    assert_is_host_page();
    assert_eq!(host_count(r#"id="frame-width""#), 1);
    assert_eq!(host_count(r#"id="frame-width-custom""#), 1);

    let select = host_slice(r#"<select id="frame-width""#, "</select>");
    for value in ["full", "320", "390", "700", "custom"] {
        assert_eq!(
            select
                .matches(&format!(r#"<option value="{value}""#))
                .count(),
            1,
            "the width selector has one `{value}` option:\n{select}"
        );
    }
    assert!(
        select.contains(r#"<option value="full" selected>"#),
        "the width selector starts at `full`:\n{select}"
    );
    assert!(
        select.matches("provisional").count() >= 3,
        "each preset is labelled provisional:\n{select}"
    );
    let custom = host_slice(r#"id="frame-width-custom""#, ">");
    for attr in [r#"min="100""#, r#"max="4096""#, "hidden"] {
        assert!(
            custom.contains(attr),
            "the custom width lacks {attr}: {custom}"
        );
    }

    assert_eq!(host_count(r#"class="dir-toggle""#), 1);
    let toggle = host_slice(r#"<div class="dir-toggle">"#, "</div>");
    assert_eq!(toggle.matches(r#"data-dir="ltr""#).count(), 1, "{toggle}");
    assert_eq!(toggle.matches(r#"data-dir="rtl""#).count(), 1, "{toggle}");
    assert!(
        !toggle.contains("active"),
        "neither direction is active until one is chosen or configured:\n{toggle}"
    );

    // Wiring: every control change goes through applyEnvironment, which
    // validates the value and syncs the controls.
    let wiring = host_slice("setupWidthAndDirControls() {", "\n      }\n");
    assert!(
        wiring.matches("this.applyEnvironment(").count() >= 3,
        "the live controls bypass applyEnvironment:\n{wiring}"
    );
    let apply = host_slice("applyEnvironment(env) {", "\n      }\n");
    assert!(
        apply.contains("this.syncEnvironmentControls()"),
        "applyEnvironment does not keep the controls in sync"
    );

    // The theme toggle is reused, not rebuilt (1 at 8770ffde).
    assert_eq!(host_count(r#"class="theme-toggle""#), 1);
}

/// 130-27, G-130-R4-01 (130-31): the host tells the NEW widget document's
/// messages from the previous one's by a stamp. The frame's window survives
/// srcdoc navigations, so the previous document's messages, still queued when
/// a wait begins, used to resolve it and the delivery was lost with the old
/// document (a 1-in-6 flake of the synthetic tests). The wrapper's first
/// message is `preview/document-start`, carrying its document's epoch, and
/// only the loaded document's stamp opens the handshake gate. The stamp is no
/// longer a `ui/notifications/initialized`, so it cannot pass for an App's
/// handshake.
#[test]
fn assets_ready_signal_names_its_document() {
    assert_is_host_page();
    assert_eq!(
        host_count("const DOC_EPOCH_META = 'pmcp-preview/document-epoch';"),
        1,
        "the stamp key is one constant"
    );
    let deliver = host_slice("async deliverToolResult(", "\n      }\n");
    assert!(
        deliver.contains("const docEpoch = this.widgetEpoch;"),
        "the wait must capture the epoch of the document it loaded"
    );
    let gate = host_slice("waitForWidgetHandshake(docEpoch) {", "\n      }\n");
    assert!(
        gate.contains("msg.params._meta[DOC_EPOCH_META] === docEpoch"),
        "only the loaded document's stamp may open the gate"
    );
    let wrapper = host_slice("wrapWidgetHtml(html) {", "</html>`;");
    assert!(
        wrapper.contains("method: 'preview/document-start', params: { _meta: { ${JSON.stringify(DOC_EPOCH_META)}: ${Number(this.widgetEpoch)} } }"),
        "the wrapper's document-start stamp must carry its document's epoch"
    );
    assert!(
        wrapper.contains("method: 'preview/")
            && !wrapper.contains("method: 'ui/notifications/initialized'"),
        "the wrapper must not send an initialized of its own: only an App's handshake may"
    );
}

/// G-130-R4-01 (130-31), T-130-114/T-130-115: tool input and tool result reach
/// a widget only after its App's handshake. There is one gate,
/// `waitForWidgetHandshake`, defined once and called once, from
/// `deliverToolResult`, which keeps no timer of its own. The gate opens on the
/// first `ui/notifications/initialized` after the loaded document's
/// `preview/document-start`, or after one 3000 ms deadline that logs
/// `handshakeTimeout`. The stamp is the first script of the wrapper's head,
/// ahead of the import map and the wrapper App.
#[test]
fn assets_tool_data_waits_for_widget_handshake() {
    assert_is_host_page();
    assert_eq!(
        host_count("waitForWidgetHandshake("),
        2,
        "the gate must be defined once and called once"
    );
    let deliver = host_slice("async deliverToolResult(", "\n      }\n");
    assert!(
        deliver.contains("this.waitForWidgetHandshake("),
        "deliverToolResult must wait through the handshake gate"
    );
    assert!(
        !deliver.contains("setTimeout("),
        "deliverToolResult must keep no timer of its own: the gate owns the one deadline"
    );
    let gate = host_slice("waitForWidgetHandshake(docEpoch) {", "\n      }\n");
    for needle in [
        "'ui/notifications/initialized'",
        "'preview/document-start'",
        "DOC_EPOCH_META",
        "handshakeTimeout",
        "3000",
        "if (!fromWidget(",
    ] {
        assert!(gate.contains(needle), "the gate lacks {needle}:\n{gate}");
    }
    let wrapper = host_slice("wrapWidgetHtml(html) {", "</html>`;");
    let stamp = wrapper
        .find("method: 'preview/document-start'")
        .expect("the wrapper posts preview/document-start");
    for later in ["${importMap}", "${bridgeScript}", "${openaiStub}"] {
        let at = wrapper
            .find(later)
            .unwrap_or_else(|| panic!("positive control: {later} is in the wrapper"));
        assert!(
            stamp < at,
            "the document-start stamp must precede {later} in the wrapper head"
        );
    }
}

/// The HTML-parsing sinks a slice of page code that handles scenario-file
/// text must not use.
const MARKUP_SINKS: [&str; 6] = [
    "innerHTML",
    "outerHTML",
    "insertAdjacentHTML",
    "document.write(",
    "DOMParser",
    "createContextualFragment",
];

/// G-130-R3-03, T-130-111/T-130-112 (130-29): the synthetic panel exists once
/// and starts hidden; its options are built with `createElement` and
/// `textContent` and the fill, the deliver handler and the server-less session
/// start parse no string as markup; the deliver handler's only delivery call
/// is `automation.renderSynthetic`; the server-less branch is guarded by an
/// empty `mcp_url`.
#[test]
fn assets_synthetic_panel_and_serverless_start() {
    assert_is_host_page();
    assert_eq!(host_count(r#"id="synthetic-select""#), 1);
    assert_eq!(host_count(r#"id="synthetic-deliver""#), 1);
    let panel = host_slice(r#"<div class="env-control synthetic-panel""#, "</div>");
    assert!(
        panel.contains(r#"id="synthetic-panel" hidden>"#),
        "the panel starts hidden: {panel}"
    );
    assert!(
        host_count(".synthetic-panel[hidden]") == 1,
        "the class rule must not override the hidden attribute"
    );

    let fill = host_slice("showSyntheticEntries(entries) {", "\n      }\n");
    assert!(
        fill.contains("document.createElement('option')") && fill.contains("textContent"),
        "positive control: the options are built as elements with text: {fill}"
    );
    let deliver = host_slice("setupSyntheticPanel() {", "\n      }\n");
    let serverless = host_slice("async initServerlessSession() {", "\n      }\n");
    assert!(
        serverless.contains("textContent") && serverless.contains("setStatus(true,"),
        "positive control: the server-less start writes its note as text: {serverless}"
    );
    for (name, slice) in [
        ("showSyntheticEntries", fill),
        ("setupSyntheticPanel", deliver),
        ("initServerlessSession", serverless),
    ] {
        for sink in MARKUP_SINKS {
            assert!(!slice.contains(sink), "{name} uses `{sink}`");
        }
    }
    assert!(
        !serverless.contains("/api/tools"),
        "the server-less start must not ask for tools"
    );

    assert_eq!(
        deliver.matches("renderSynthetic(").count(),
        1,
        "the deliver handler calls renderSynthetic once: {deliver}"
    );
    assert!(
        deliver.contains("this.automation.renderSynthetic(entry.spec)"),
        "the deliver handler uses the frozen automation member: {deliver}"
    );
    for other in [
        "deliverToolResult(",
        "loadResourceWidget(",
        "loadWidget(",
        "sendWidgetNotification(",
    ] {
        assert!(
            !deliver.contains(other),
            "the deliver handler calls {other} directly"
        );
    }

    assert_eq!(
        host_count("this.serverless = config.mcp_url === '';"),
        1,
        "the server-less flag comes from an empty mcp_url"
    );
    let session = host_slice("async initSession() {", "try {");
    assert!(
        session.contains("if (this.serverless)") && session.contains("initServerlessSession()"),
        "initSession branches to the server-less start before fetching anything: {session}"
    );
}

/// G-130-R5-07 (130-39): a present but falsy `structuredContent` (`0`,
/// `false`, `""`) reaches a ChatGPT-mode widget unchanged. Both delivery
/// paths (the host-run result in handleToolResponse and the synthetic one)
/// keep it with `??`; no `|| null` coercion is left.
#[test]
fn assets_chatgpt_tool_output_keeps_falsy() {
    assert_is_host_page();
    let kept = host_count("structuredContent ?? null");
    assert!(
        kept >= 2,
        "both delivery paths must pass structuredContent with `?? null`, found {kept}"
    );
    assert_eq!(
        host_count("structuredContent || null"),
        0,
        "a falsy structuredContent is still coerced to null with `|| null`"
    );
}

/// G-130-R5-02 follow-up (130-39, owner addendum): ask first, then swap.
/// loadWidget tears the previous AppBridge down (posting ui/teardown), then
/// awaits flushTeardown, and only then replaces the frame. flushTeardown is
/// bounded by `TEARDOWN_FLUSH_MS`, posts `preview/teardown-flush` and accepts
/// `preview/teardown-flushed` only from the current frame. The answer comes
/// from the plumbing script every widget document gets, after the stamp and
/// before the import map, never from `bridgeScript` or `openaiStub`.
#[test]
fn assets_load_widget_flushes_teardown_before_swap() {
    assert_is_host_page();
    assert_eq!(
        host_count("const TEARDOWN_FLUSH_MS = 250;"),
        1,
        "the teardown flush bound must be one 250 ms constant"
    );
    let load = host_slice("async loadWidget(html) {", "\n      }\n");
    let at = |needle: &str| {
        load.find(needle)
            .unwrap_or_else(|| panic!("loadWidget has no `{needle}`"))
    };
    let (destroy, flush, swap) = (
        at("this.appBridge.destroy()"),
        at("await this.flushTeardown()"),
        at(".replaceWith("),
    );
    assert!(
        destroy < flush && flush < swap,
        "loadWidget must post ui/teardown ({destroy}), await the flush ({flush}), then swap \
         ({swap})"
    );
    let flusher = host_slice("flushTeardown() {", "\n      }\n");
    for needle in [
        "TEARDOWN_FLUSH_MS",
        "'preview/teardown-flush'",
        "'preview/teardown-flushed'",
        "if (!fromWidget(event)",
        "answered",
    ] {
        assert!(flusher.contains(needle), "flushTeardown lacks `{needle}`");
    }
    let template = host_slice("return `<!DOCTYPE html>", "</html>`;");
    let pos = |needle: &str| {
        template
            .find(needle)
            .unwrap_or_else(|| panic!("the returned document has no `{needle}`"))
    };
    let (stamp, answer, import_map) = (
        pos("preview/document-start"),
        pos("preview/teardown-flushed"),
        pos("${importMap}"),
    );
    assert!(
        stamp < answer && answer < import_map,
        "the flush answer must sit after the stamp ({stamp}) and before the import map \
         ({import_map}), found at {answer}"
    );
    for (name, start, end) in [
        ("bridgeScript", "const bridgeScript = ", "${sc}`;"),
        ("openaiStub", "const openaiStub = ", "${sc}` : '';"),
    ] {
        let slice = host_slice(start, end);
        assert!(
            slice.contains("<script"),
            "positive control: the {name} slice holds no script"
        );
        assert!(
            !slice.contains("teardown-flush"),
            "{name} must not carry the flush answer: it is not in every widget document"
        );
    }
}

/// G-130-R5-08 (130-39): full screen has a way out. The exit control sits in
/// `#widget-container`'s markup (in the flow above the frame, hidden unless
/// full screen); the select, the control and host Escape all go through the
/// one `setDisplayMode`, which tells the widget what the select always did;
/// the widget's unhandled Escape is forwarded by the plumbing script every
/// widget document gets (after the stamp, before the import map, never in
/// `bridgeScript` or `openaiStub`), and the host acts on it only from the
/// current frame and only in full screen.
#[test]
fn assets_fullscreen_has_exit_paths() {
    assert_is_host_page();
    let container = host_slice(r#"id="widget-container">"#, r#"id="widget-placeholder""#);
    for needle in [r#"id="fullscreen-bar""#, r#"id="fullscreen-exit""#] {
        assert!(
            container.contains(needle),
            "#widget-container's markup lacks `{needle}` ahead of the frame"
        );
    }
    let bar_rule = host_slice("\n    .fullscreen-bar {", "}");
    assert!(
        bar_rule.contains("display: none"),
        "the exit bar must take no space outside full screen: {bar_rule}"
    );
    let setter = host_slice("setDisplayMode(mode) {", "\n      }\n");
    for needle in [
        "this.updateDisplayMode()",
        "this.emitGlobalsUpdate()",
        "this.logEvent('displayModeChange'",
        "getElementById('display-mode').value = mode",
    ] {
        assert!(setter.contains(needle), "setDisplayMode lacks `{needle}`");
    }
    let controls = host_slice("setupEnvironmentControls() {", "\n      }\n");
    for needle in [
        "this.setDisplayMode(e.target.value)",
        "getElementById('fullscreen-exit').addEventListener('click'",
        "document.addEventListener('keydown'",
        "this.setDisplayMode('inline')",
    ] {
        assert!(
            controls.contains(needle),
            "setupEnvironmentControls lacks `{needle}`"
        );
    }
    let messages = host_slice("setupWidgetMessages() {", "\n      }\n");
    let branch = messages
        .split_once("'preview/escape-key'")
        .map(|(_, after)| after)
        .unwrap_or_else(|| panic!("setupWidgetMessages does not handle preview/escape-key"));
    assert!(
        messages.contains("if (!fromWidget(event)) return;")
            && branch.contains("this.displayMode === 'fullscreen'")
            && branch.contains("this.setDisplayMode('inline')"),
        "preview/escape-key must come from the current frame and act only in full screen:\n\
         {messages}"
    );
    let template = host_slice("return `<!DOCTYPE html>", "</html>`;");
    let pos = |needle: &str| {
        template
            .find(needle)
            .unwrap_or_else(|| panic!("the returned document has no `{needle}`"))
    };
    let (stamp, forward, import_map) = (
        pos("preview/document-start"),
        pos("preview/escape-key"),
        pos("${importMap}"),
    );
    assert!(
        stamp < forward && forward < import_map,
        "the Escape forwarder must sit after the stamp ({stamp}) and before the import map \
         ({import_map}), found at {forward}"
    );
    assert!(
        template[stamp..import_map].contains("defaultPrevented"),
        "the forwarder must leave an Escape the widget handled alone"
    );
    for (name, start, end) in [
        ("bridgeScript", "const bridgeScript = ", "${sc}`;"),
        ("openaiStub", "const openaiStub = ", "${sc}` : '';"),
    ] {
        let slice = host_slice(start, end);
        assert!(
            slice.contains("<script"),
            "positive control: the {name} slice holds no script"
        );
        assert!(
            !slice.contains("preview/escape-key"),
            "{name} must not carry the Escape forwarder: it is not in every widget document"
        );
    }
}
