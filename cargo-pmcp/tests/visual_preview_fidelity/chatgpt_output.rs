//! G-130-R5-07 (130-39): in ChatGPT mode a present but falsy `structuredContent` (`0`, `false`, `""`) reaches the widget's `window.openai.toolOutput` unchanged, as a real host delivers it.

use super::*;

/// The widget URI `falsy_output` declares.
const FALSY_URI: &str = "ui://app/falsy";

/// A widget with no SDK of its own (the preview's wrapper App does its
/// handshake): a `main[data-testid="falsy"]` present at load. The test reads
/// `window.openai.toolOutput` from it directly.
const FALSY_WIDGET: &str = r#"<!doctype html><html><body>
<main data-testid="falsy">falsy</main>
</body></html>"#;

/// The falsy widget's ready selector (present as soon as it loads).
const FALSY_READY: &str = r#"[data-testid="falsy"]"#;

/// `falsy_output`: returns `args["v"]` unchanged. It declares the widget the
/// way the fixture's `show_shortlist` does (`_meta.ui.resourceUri` and
/// `openai/outputTemplate`), so the server emits the value as
/// `structuredContent`.
struct FalsyTool;

#[async_trait]
impl ToolHandler for FalsyTool {
    async fn handle(&self, args: Value, _extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        Ok(args.get("v").cloned().unwrap_or(Value::Null))
    }

    fn metadata(&self) -> Option<ToolInfo> {
        Some(ToolInfo::with_ui(
            "falsy_output",
            Some("Return the argument v unchanged as the tool's structured output.".into()),
            json!({ "type": "object", "properties": { "v": {} } }),
            FALSY_URI,
        ))
    }
}

/// Start a server with only `falsy_output` on `127.0.0.1:0` and return its
/// base URL (the [`start_hostile_server`] pattern).
async fn start_falsy_server() -> anyhow::Result<String> {
    let server = ServerBuilder::new()
        .name("falsy-fixture")
        .version("0.1.0")
        .tool("falsy_output", FalsyTool)
        .build()
        .map_err(|e| anyhow::anyhow!("build falsy server: {e}"))?;
    let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0);
    let config = StreamableHttpServerConfig {
        session_id_generator: None,
        enable_json_response: true,
        ..Default::default()
    };
    let http = StreamableHttpServer::with_config_concurrent(addr, Arc::new(server), config);
    let (bound, handle) = http
        .start()
        .await
        .map_err(|e| anyhow::anyhow!("start falsy server: {e}"))?;
    tokio::spawn(handle);
    Ok(format!("http://127.0.0.1:{}", bound.port()))
}

/// What the host sent the CURRENT widget document: the `structuredContent`
/// of its `ui/notifications/tool-result` params, the `toolOutput` of its
/// `preview/openai-tool-output` params, and the `toolOutput` of its
/// `ui/initialize` answer's host context. Each is wrapped as `{ v }` so a
/// missing key (`{}`) stays distinct from a `null` value.
async fn sent_tool_output(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const out = a.since(0).entries.filter((e) => !e.incoming && e.epoch === ep && e.raw); \
             const pick = (o, k) => (o && Object.prototype.hasOwnProperty.call(o, k)) ? { v: o[k] } : {}; \
             const by = (m) => out.find((e) => e.method === m); \
             const result = by('ui/notifications/tool-result'); \
             const openai = by('preview/openai-tool-output'); \
             const init = out.find((e) => e.raw.result && e.raw.result.hostContext); \
             return { result: result ? pick(result.raw.params, 'structuredContent') : null, \
                      openai: openai ? pick(openai.raw.params, 'toolOutput') : null, \
                      init: init ? pick(init.raw.result.hostContext, 'toolOutput') : null }; })()",
        )
        .await
        .expect("read what the host sent")
}

/// Wait until the current document's host bridge log holds both the
/// outgoing `ui/notifications/tool-result` and `preview/openai-tool-output`,
/// failing after [`POLL_TIMEOUT`]; then 300 ms for the widget to apply them.
async fn wait_openai_output_sent(driver: &ChromeUiDriver) -> Value {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let sent = sent_tool_output(driver).await;
        if !sent["result"].is_null() && !sent["openai"].is_null() {
            tokio::time::sleep(Duration::from_millis(300)).await;
            return sent_tool_output(driver).await;
        }
        assert!(
            Instant::now() < deadline,
            "the host never sent the tool result and the openai tool output: {sent}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// G-130-R5-07 (130-39): for each of `0`, `false` and `""`, a ChatGPT-mode
/// server-backed delivery through the tool form hands the widget exactly the
/// value the server returned. Positive control: the tool-result params carry
/// the falsy `structuredContent` (the wire delivered it). Then the widget's
/// `window.openai.toolOutput` and the `ui/initialize` host context's
/// `toolOutput` both equal it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn chatgpt_falsy_structured_content_reaches_openai() {
    let url = start_falsy_server().await.expect("start the falsy server");
    let dir = tempfile::tempdir().expect("temp widgets dir");
    std::fs::write(dir.path().join("falsy.html"), FALSY_WIDGET).expect("write the widget");
    let Some((_url, mut driver)) = boot_preview_with(PreviewConfig {
        mcp_url: url,
        port: 0,
        mode: PreviewMode::ChatGpt,
        widgets_dir: Some(dir.path().to_path_buf()),
        widget_sandbox: true,
        ..PreviewConfig::default()
    })
    .await
    else {
        return;
    };

    let mut failures = Vec::new();
    for value in [json!(0), json!(false), json!("")] {
        driver
            .open("falsy_output", &json!({ "v": value }), FALSY_READY)
            .await
            .unwrap_or_else(|e| panic!("open the falsy widget for {value}: {e:#}"));
        let sent = wait_openai_output_sent(&driver).await;
        let seen = driver
            .widget_eval("JSON.stringify(window.openai.toolOutput)")
            .await
            .expect("read window.openai.toolOutput");
        let want = json!({ "v": value });
        if sent["result"] != want {
            failures.push(format!(
                "positive control: the tool-result params must carry structuredContent {value}: {sent}"
            ));
            continue;
        }
        if seen != json!(value.to_string()) {
            failures.push(format!(
                "window.openai.toolOutput is {seen}, want {value} (host sent {sent})"
            ));
        }
        if sent["init"] != want {
            failures.push(format!(
                "the ui/initialize host context's toolOutput must be {value}: {sent}"
            ));
        }
    }
    close_checked(driver).await;
    assert!(failures.is_empty(), "{failures:#?}");
}
