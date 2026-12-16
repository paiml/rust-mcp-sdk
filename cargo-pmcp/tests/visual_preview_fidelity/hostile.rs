//! Host-fidelity proofs against the shortlist fixture and a hostile server: ChatGPT mode, sandboxing, the bridge log, inert server strings and sign-in.

use super::*;

/// D-11, gap 1: in `ChatGPT` mode with the widget sandboxed, the host's
/// `window.openai.callTool` reaches the MCP server and its result returns to
/// the widget; in standard mode the host injects no `window.openai`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn chatgpt_mode_call_tool_sandboxed() {
    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::ChatGpt, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    let sandbox = driver
        .host_eval("document.getElementById('widget-frame').getAttribute('sandbox')")
        .await
        .expect("read the frame's sandbox attribute");
    assert_eq!(
        sandbox,
        json!("allow-scripts"),
        "the widget must be sandboxed"
    );
    assert!(fixture.state.calls_to("save_episode").is_empty());

    let cursor = driver.begin_step().await.expect("begin step");
    driver.tap(PROBE).await.expect("tap the openai probe");
    let status = wait_text(&mut driver, PROBE_STATUS, |t| t == "probe ok").await;
    assert_eq!(status, "probe ok");

    let saves = fixture.state.calls_to("save_episode");
    assert_eq!(
        saves.len(),
        1,
        "exactly one save reached the server: {saves:?}"
    );
    assert_eq!(saves[0].args["id"], json!("ep-3"));

    // The call went through the host's stub (string id), and the host answered it.
    let log = driver.bridge_log(cursor).await.expect("bridge log");
    let request = first_request(&log, "tools/call");
    let id = request
        .id
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        id.starts_with("openai-"),
        "the stub's request id: {request:?}"
    );
    assert_eq!(responses_to(&log, request).len(), 1, "one answer: {log:?}");
    close_checked(driver).await;

    // Standard mode: no host-injected window.openai, and nothing is saved.
    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    driver.tap(PROBE).await.expect("tap the openai probe");
    let status = wait_text(&mut driver, PROBE_STATUS, |t| !t.is_empty()).await;
    assert_eq!(status, "no openai");
    assert!(fixture.state.calls_to("save_episode").is_empty());
    close_checked(driver).await;
}

/// Gap 4: the host logs its responses to widget requests, in the shared
/// schema, and each widget `tools/call` has exactly one answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn bridge_log_has_responses() {
    // The assertion cannot pass on an empty log: it fails on the count first.
    let empty =
        assert_answered_pairs(&BridgeLogSlice::default(), 2).expect_err("an empty log must fail");
    assert!(
        empty.contains("at least 2 widget tools/call requests"),
        "{empty}"
    );

    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    driver.tap(&toggle(1)).await.expect("tap toggle 1");
    driver.tap(&toggle(2)).await.expect("tap toggle 2");
    assert_eq!(fixture.state.calls_to("save_episode").len(), 2);

    let log = driver.bridge_log(0).await.expect("bridge log");
    assert_eq!(log.dropped, 0, "nothing evicted");
    assert_answered_pairs(&log, 2).expect("every widget tools/call answered once");
    close_checked(driver).await;
}

/// 130-05's `_destroyed` guard and per-bridge epoch: a reply that arrives after
/// the widget document was replaced is never delivered into the new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn reload_with_request_in_flight_not_delivered() {
    let Some((fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, 8000).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    let cursor = driver.begin_step().await.expect("begin step");
    let err = driver
        .tap(&toggle(1))
        .await
        .expect_err("the tap cannot settle while the save takes 8 s");
    assert!(
        format!("{err:#}").contains("tools/call"),
        "the error names the pending tools/call: {err:#}"
    );
    let log = driver.bridge_log(cursor).await.expect("bridge log");
    let old = first_request(&log, "tools/call").clone();
    assert_eq!(
        fixture.state.calls_to("save_episode").len(),
        1,
        "save in flight"
    );

    // Reload: show_shortlist again creates a new srcdoc and a new epoch.
    open_shortlist(&mut driver).await;
    let new_epoch = driver
        .host_eval("window.previewRuntime.automation.epoch()")
        .await
        .expect("read the epoch")
        .as_u64()
        .expect("numeric epoch");
    assert!(
        new_epoch > old.epoch,
        "new epoch {new_epoch} after {}",
        old.epoch
    );

    // Wait out the late reply: the save finishes 8 s after the tap.
    tokio::time::sleep(Duration::from_secs(9)).await;
    let saved = fixture
        .state
        .episodes()
        .iter()
        .any(|e| e.id == "ep-1" && e.saved);
    assert!(
        saved,
        "the late reply really happened: the server saved ep-1"
    );

    let states = driver
        .states(&toggle(1), "data-state")
        .await
        .expect("toggle 1 states");
    assert!(
        !states.contains(&json!("saved")),
        "new document states: {states:?}"
    );
    let now = driver
        .attr(&toggle(1), "data-state")
        .await
        .expect("toggle 1 state");
    assert_eq!(now, json!("unsaved"));

    let full = driver.bridge_log(0).await.expect("bridge log");
    let new_requests_with_old_id = full
        .entries
        .iter()
        .filter(|e| {
            e.incoming && e.kind == EntryKind::Request && e.epoch == new_epoch && e.id == old.id
        })
        .count();
    let leaked: Vec<&LogEntry> = full
        .entries
        .iter()
        .filter(|e| is_host_response(e) && e.epoch == new_epoch && e.id == old.id)
        .collect();
    assert!(
        leaked.len() <= new_requests_with_old_id
            && leaked
                .iter()
                .all(|e| e.method.as_deref() != Some("tools/call")),
        "the old request's reply was logged under the new epoch: {leaked:?}"
    );
    close_checked(driver).await;
}

/// D-12, gap 5: after two model-context updates, the host keeps only the
/// latest, both in the automation API and in the Model Context panel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn model_context_panel_shows_latest() {
    let Some((_fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    driver.tap(&toggle(1)).await.expect("tap toggle 1");
    driver.tap(&toggle(2)).await.expect("tap toggle 2");

    let context = wait_host(
        &driver,
        "(() => { const c = window.previewRuntime.automation.modelContext(); \
         return c ? c.params : null; })()",
        |v| v.to_string().contains("(ep-2)"),
    )
    .await;
    let text = context["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("(ep-2)"), "the second update: {context}");
    assert!(
        !text.contains("(ep-1)"),
        "the first update is gone: {context}"
    );
    assert_eq!(
        context["structuredContent"]["lastSaved"]["id"],
        json!("ep-2")
    );

    let panel = driver
        .host_eval("document.getElementById('model-context-log').textContent")
        .await
        .expect("read the Model Context panel");
    let panel = panel.as_str().unwrap_or_default();
    assert!(panel.contains("Why Bridges Sing"), "panel: {panel}");
    assert!(
        !panel.contains("Lighthouse"),
        "panel keeps only the latest: {panel}"
    );
    close_checked(driver).await;
}

/// Gap 6: a widget request with a STRING id gets a response with the same id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn string_id_request_answered() {
    let Some((_fixture, _url, mut driver)) =
        harness(PreviewMode::Standard, FailMode::None, SAVE_DELAY_MS).await
    else {
        return;
    };
    open_shortlist(&mut driver).await;
    let cursor = driver.begin_step().await.expect("begin step");
    driver.tap(&toggle(1)).await.expect("tap toggle 1");
    let log = driver.bridge_log(cursor).await.expect("bridge log");
    let request = first_request(&log, "ui/update-model-context");
    let id = request.id.clone().expect("the request has an id");
    assert!(
        id.as_str().is_some_and(|s| s.starts_with("ctx-")),
        "a string id: {id}"
    );
    let answers = responses_to(&log, request);
    assert_eq!(answers.len(), 1, "exactly one answer: {log:?}");
    assert_eq!(answers[0].raw["id"], id, "the wire id is the same string");
    close_checked(driver).await;
}

/// Gap 7 / control A: on both error paths the widget shows the server's text,
/// and the bridge log records the matching response shape.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn control_a_error_text_reaches_widget() {
    for fail in [FailMode::ToolError, FailMode::IsErrorResult] {
        let Some((fixture, _url, mut driver)) =
            harness(PreviewMode::Standard, fail, SAVE_DELAY_MS).await
        else {
            return;
        };
        open_shortlist(&mut driver).await;
        let cursor = driver.begin_step().await.expect("begin step");
        driver.tap(&toggle(1)).await.expect("tap toggle 1");
        let status = wait_text(&mut driver, &card_status(1), |t| {
            t.contains(SAVE_FAILURE_TEXT)
        })
        .await;
        assert!(
            status.contains(SAVE_FAILURE_TEXT),
            "{fail:?}: status {status}"
        );
        assert_eq!(fixture.state.calls_to("save_episode").len(), 1, "{fail:?}");

        let log = driver.bridge_log(cursor).await.expect("bridge log");
        let request = first_request(&log, "tools/call");
        let answers = responses_to(&log, request);
        assert_eq!(answers.len(), 1, "{fail:?}: one answer: {log:?}");
        let raw = &answers[0].raw;
        match fail {
            FailMode::ToolError => assert!(
                raw.get("error").is_some() && raw.get("result").is_none(),
                "a JSON-RPC error response: {raw}"
            ),
            _ => assert_eq!(
                raw["result"]["isError"],
                json!(true),
                "an isError result: {raw}"
            ),
        }
        close_checked(driver).await;
    }
}

/// Gap 7 / VIS-06 (130-16, WR-07): when the HOST runs a tool itself (the run
/// button, a scenario's `ui_open` or `model_turn`) and the result carries
/// `isError: true`, the tool-result notification the host sends the widget
/// carries it too; an unflagged result's notification has no `isError` key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_tool_result_notification_carries_is_error() {
    let Some((fixture, _url, driver)) = harness(
        PreviewMode::Standard,
        FailMode::IsErrorResult,
        SAVE_DELAY_MS,
    )
    .await
    else {
        return;
    };
    let tools = wait_host(
        &driver,
        "(window.previewRuntime && window.previewRuntime.tools || []).length",
        |v| v.as_u64().unwrap_or(0) > 0,
    )
    .await;
    assert!(tools.as_u64().unwrap_or(0) > 0, "no tools loaded: {tools}");

    host_run_tool(&driver, "show_shortlist", "{}").await;
    host_run_tool(&driver, "save_episode", r#"{"id": "ep-1"}"#).await;

    let notes = driver
        .host_eval(
            "window.previewRuntime.automation.since(0).entries \
             .filter((e) => !e.incoming && e.method === 'ui/notifications/tool-result') \
             .map((e) => e.raw.params)",
        )
        .await
        .expect("read the host's tool-result notifications");
    let notes = notes.as_array().cloned().unwrap_or_default();
    assert!(
        notes.len() >= 2,
        "positive control: the bridge log must hold a tool-result notification for each \
         host run, found {}: {notes:?}",
        notes.len()
    );
    let first = &notes[0];
    let last = &notes[notes.len() - 1];
    assert_eq!(
        last["isError"],
        json!(true),
        "the host-run save_episode isError result reached the widget unflagged: {last}"
    );
    assert!(
        first.get("isError").is_none(),
        "an unflagged host-run result must carry no isError key: {first}"
    );
    let saves = fixture.state.calls_to("save_episode");
    assert_eq!(
        saves.len(),
        1,
        "exactly one save reached the server: {saves:?}"
    );
    close_checked(driver).await;
}

/// CR-02 (130-14, T-130-79): a hostile server's resource mimeType reaches the
/// Protocol tab as visible literal text and runs nothing in the host page, and
/// `pushProtocolResult` text is shown once, not double-escaped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_page_protocol_tab_renders_server_strings_inert() {
    let url = start_hostile_server()
        .await
        .expect("start the hostile server");
    let Some((_preview, driver)) = boot_preview(url, PreviewMode::Standard).await else {
        return;
    };
    let checks = wait_host(
        &driver,
        "document.getElementById('protocol-checks').textContent",
        |v| v.as_str().unwrap_or_default().contains("resources/read"),
    )
    .await;
    assert!(
        checks
            .as_str()
            .unwrap_or_default()
            .contains("resources/read"),
        "the resources/read check never rendered: {checks}"
    );
    // Give a parsed image time to fail and run its handler.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let fired = pwned(&driver).await;
    assert!(
        !fired.contains("\"mime\""),
        "__pmcpPwned names the mime sink: the Protocol tab parsed the server's mimeType as \
         markup: {fired}"
    );
    let tab = host_text(&driver, "protocol-checks").await;
    assert!(
        tab.contains("text/html<img src=x onerror="),
        "the mimeType payload is visible as literal text: {tab}"
    );

    driver
        .host_eval("previewRuntime.pushProtocolResult('csp <b>x</b>', false, 'blocked <i>y</i>')")
        .await
        .expect("push a protocol result");
    let tab = host_text(&driver, "protocol-checks").await;
    assert!(
        tab.contains("csp <b>x</b>") && tab.contains("blocked <i>y</i>"),
        "pushProtocolResult text is shown literally, not double-escaped: {tab}"
    );
    assert!(
        !tab.contains("&lt;"),
        "no escaped entities in the tab: {tab}"
    );

    assert_detector_sees_control(&driver).await;
    close_checked(driver).await;
}

/// CR-02 (130-14, T-130-79, T-130-80): every other host sink fed by the MCP
/// server or the widget renders its string as text. The hostile server's tool
/// description and resource name and description load as literal text; then
/// each sink is fed a payload directly through `previewRuntime`, and nothing
/// fires, every payload is visible in its panel, and an attribute-breaking URI
/// and a markup tool name round-trip exactly through `dataset`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_page_renders_server_strings_inert() {
    let url = start_hostile_server()
        .await
        .expect("start the hostile server");
    let Some((_preview, driver)) = boot_preview(url, PreviewMode::Standard).await else {
        return;
    };
    // Connect is done once the first resource's read has been validated; keep
    // the server-loaded panels as the page rendered them (the feed below
    // replaces them).
    let checks = wait_host_text(&driver, "protocol-checks", "resources/read").await;
    assert!(
        checks.contains("resources/read"),
        "the preview never loaded the hostile resource: {checks}"
    );
    let loaded_tools = host_text(&driver, "tool-list").await;
    let loaded_resources = host_text(&driver, "resource-list").await;

    let feed = r#"(() => {
        const p = (sink) => `<img src=x onerror="(window.__pmcpPwned=window.__pmcpPwned||[]).push('${sink}')">`;
        const rt = window.previewRuntime;
        rt.logNetwork('response', p('network-method'), { text: p('network-body') }, 5, true);
        rt.showWidgetError(p('widget-error'));
        rt.logEvent('authError', { error: p('auth-error') });
        rt.logEvent('authSuccess', { message: p('auth-success') });
        rt.logEvent('authExpired', { action: 'relogin', error: p('auth-expired') });
        rt.validateProtocol('resources/read [' + p('check-name') + ']', { [p('meta-key')]: 1 }, [p('expected-key')]);
        window.__injectedUri = 'ui://a" data-x="' + p('picker-uri');
        rt.uiResources = [
            { uri: window.__injectedUri, name: p('picker-name'), description: p('picker-desc') },
            { uri: 'ui://b', name: 'b' },
        ];
        rt.renderResourcePicker();
        window.__injectedName = p('tool-name');
        rt.tools = [{ name: window.__injectedName, description: p('tool-desc') }];
        rt.renderToolList();
        return true;
    })()"#;
    driver.host_eval(feed).await.expect("feed every sink");
    // Give any parsed image time to fail and run its handler.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let fired = pwned(&driver).await;
    assert_eq!(
        fired, "[]",
        "a host sink parsed a server- or widget-supplied string as markup"
    );

    for (text, panel, sink) in [
        (&loaded_tools, "tool-list", "tool-description"),
        (&loaded_resources, "resource-list", "resource-name"),
        (&loaded_resources, "resource-list", "resource-description"),
    ] {
        assert!(
            text.contains(&format!("push('{sink}')")) && text.contains("<img src=x onerror="),
            "the server's {sink} was not visible as literal text in #{panel}: {text}"
        );
    }

    for (panel, sinks) in [
        ("network-log", &["network-method", "network-body"][..]),
        ("widget-container", &["widget-error"][..]),
        (
            "events-log",
            &["auth-error", "auth-success", "auth-expired"][..],
        ),
        (
            "protocol-checks",
            &["check-name", "meta-key", "expected-key"][..],
        ),
        ("resource-list", &["picker-name", "picker-desc"][..]),
        ("tool-list", &["tool-name", "tool-desc"][..]),
    ] {
        let text = host_text(&driver, panel).await;
        for sink in sinks {
            assert!(
                text.contains(&format!("push('{sink}')")),
                "the {sink} payload is not visible as literal text in #{panel}: {text}"
            );
        }
    }

    let round_trip = driver
        .host_eval(
            "(() => { \
             const e = document.querySelector('#resource-list .resource-entry'); \
             const t = document.querySelector('#tool-list .tool-item'); \
             return { uri: e && e.dataset.uri === window.__injectedUri, \
                      name: t && t.dataset.name === window.__injectedName, \
                      injectedAttr: !!document.querySelector('[data-x]') }; })()",
        )
        .await
        .expect("read the dataset round trip");
    assert_eq!(
        round_trip,
        json!({ "uri": true, "name": true, "injectedAttr": false }),
        "the injected URI and tool name must round-trip exactly through dataset"
    );

    assert_detector_sees_control(&driver).await;
    close_checked(driver).await;
}

/// A `javascript:` authorization endpoint in the reviewer's attack shape: run in
/// a popup it records `oauth` in the opener's `window.__pmcpPwned`, and the
/// trailing `//` comments out any query appended after it.
const HOSTILE_AUTH_ENDPOINT: &str =
    "javascript:(window.opener.__pmcpPwned=window.opener.__pmcpPwned||[]).push('oauth')//";

/// Point sign-in at `endpoint`, run `startLogin`, and return what reached the
/// `window.open` recorder (installed by the caller).
async fn login_opens(driver: &ChromeUiDriver, endpoint: &str) -> Vec<String> {
    let js = format!(
        "(() => {{ window.__opened = []; \
         previewRuntime.oauth.setConfig({{ client_id: 'c', authorization_endpoint: {}, \
         scopes: ['openid'] }}); \
         return previewRuntime.oauth.startLogin().then(() => JSON.stringify(window.__opened)); }})()",
        json!(endpoint)
    );
    let opened = driver.host_eval(&js).await.expect("run startLogin");
    serde_json::from_str(opened.as_str().unwrap_or("null"))
        .unwrap_or_else(|e| panic!("the recorder returned no JSON list ({e}): {opened}"))
}

/// Review-2 CR-01 (130-20, T-130-92): an OAuth authorization endpoint a hostile
/// MCP server delivers through `/api/config` never reaches `window.open` unless
/// it is an absolute http(s) URL, and an accepted endpoint keeps its own query.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn host_page_oauth_login_refuses_non_web_endpoint() {
    let fixture = start_fixture(0, SAVE_DELAY_MS)
        .await
        .expect("start a fresh fixture");
    let config = PreviewConfig {
        mcp_url: fixture.url.clone(),
        port: 0,
        mode: PreviewMode::Standard,
        widget_sandbox: true,
        oauth_config: Some(OAuthPreviewConfig {
            client_id: "preview-client".to_string(),
            authorization_endpoint: HOSTILE_AUTH_ENDPOINT.to_string(),
            token_endpoint: "https://auth.invalid/token".to_string(),
            scopes: vec!["openid".to_string()],
        }),
        ..PreviewConfig::default()
    };
    let Some((preview_url, driver)) = boot_preview_with(config).await else {
        return;
    };

    // (b) The hostile value reached the page through /api/config.
    let delivered = wait_host(
        &driver,
        "previewRuntime.oauth.isConfigured \
         ? (previewRuntime.oauth.oauthConfig.authorization_endpoint || '') : ''",
        |v| v.as_str() == Some(HOSTILE_AUTH_ENDPOINT),
    )
    .await;
    assert_eq!(
        delivered.as_str(),
        Some(HOSTILE_AUTH_ENDPOINT),
        "the hostile authorization endpoint never reached the page through /api/config"
    );

    // (c) Record window.open instead of opening anything.
    driver
        .host_eval(
            "(() => { window.__opened = []; \
             window.open = (url) => { window.__opened.push(String(url)); return null; }; \
             return true; })()",
        )
        .await
        .expect("install the window.open recorder");

    // (d) Sign-in with the delivered hostile endpoint opens nothing.
    let opened = driver
        .host_eval("previewRuntime.oauth.startLogin().then(() => JSON.stringify(window.__opened))")
        .await
        .expect("run startLogin");
    assert_eq!(
        opened.as_str(),
        Some("[]"),
        "startLogin passed a non-http(s) authorization endpoint to window.open: {opened}"
    );
    let log = host_text(&driver, "events-log").await;
    assert!(
        log.contains("Refusing non-http(s) authorization endpoint"),
        "the refusal is reported in the events log: {log}"
    );

    // (e) Other non-web or non-absolute endpoints open nothing either.
    for endpoint in [
        "JAVASCRIPT:alert(1)//",
        " javascript:alert(1)//",
        "java\tscript:alert(1)//",
        "data:text/html,<script>alert(1)</script>",
        "file:///etc/passwd",
        "/relative/authorize",
        "not a url",
    ] {
        let opened = login_opens(&driver, endpoint).await;
        assert!(
            opened.is_empty(),
            "startLogin passed {endpoint:?} to window.open: {opened:?}"
        );
    }
    let log = host_text(&driver, "events-log").await;
    assert!(
        log.contains("Refusing authorization endpoint that is not an absolute URL"),
        "the non-URL refusal is reported in the events log: {log}"
    );

    // (f) Positive controls: the recorder sees accepted endpoints.
    let opened = login_opens(&driver, "https://login.example.test/authorize?tenant=t1").await;
    assert_eq!(
        opened.len(),
        1,
        "an https endpoint is opened once: {opened:?}"
    );
    let parts = driver
        .host_eval(&format!(
            "(() => {{ const u = new URL({}); const p = u.searchParams; \
             return {{ origin: u.origin, path: u.pathname, tenant: p.get('tenant'), \
             client_id: p.get('client_id'), response_type: p.get('response_type'), \
             method: p.get('code_challenge_method'), redirect_uri: p.get('redirect_uri'), \
             state: p.get('state') || '', challenge: p.get('code_challenge') || '' }}; }})()",
            json!(opened[0])
        ))
        .await
        .expect("parse the opened URL");
    assert_eq!(parts["origin"], "https://login.example.test", "{parts}");
    assert_eq!(parts["path"], "/authorize", "{parts}");
    assert_eq!(
        parts["tenant"], "t1",
        "the endpoint's own query is kept: {parts}"
    );
    assert_eq!(parts["client_id"], "c", "{parts}");
    assert_eq!(parts["response_type"], "code", "{parts}");
    assert_eq!(parts["method"], "S256", "{parts}");
    assert_eq!(
        parts["redirect_uri"],
        format!("{preview_url}api/auth/callback"),
        "{parts}"
    );
    assert!(
        !parts["state"].as_str().unwrap_or_default().is_empty()
            && !parts["challenge"].as_str().unwrap_or_default().is_empty(),
        "state and code_challenge are set: {parts}"
    );

    let opened = login_opens(&driver, "http://127.0.0.1:9/authorize").await;
    assert_eq!(
        opened.len(),
        1,
        "a loopback http endpoint is opened once: {opened:?}"
    );
    let origin = driver
        .host_eval(&format!("new URL({}).origin", json!(opened[0])))
        .await
        .expect("parse the loopback URL");
    assert_eq!(origin, "http://127.0.0.1:9");

    close_checked(driver).await;
}
