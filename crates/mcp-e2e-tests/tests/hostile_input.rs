//! Hostile widget names and scripts, end to end: Chrome, driven by probar, on a
//! page of the server it attacks.
//!
//! Each test leaves a renacer trace, `target/renacer-reports/<test>.json`.

#[path = "support/auth_trace.rs"]
mod auth_trace;
#[path = "../support/targets.rs"]
mod targets;

use jugar_probar::renacer_integration::TracingConfig;
use jugar_probar::{Browser, BrowserConfig, Page};
use pmcp::axum::{concurrent_router_with_config, RouterConfig};
use pmcp::server::streamable_http_server::StreamableHttpServerConfig;
use pmcp::Server;
use serde_json::json;
use std::sync::Arc;
use targets::{AnyError, Widgets, SECRET};

async fn chrome() -> Result<Browser, AnyError> {
    let chromium = mcp_e2e_tests::chromium_path().await?;
    let config = BrowserConfig::default()
        .with_tracing(TracingConfig::new("pmcp-hostile-input"))
        .with_chromium_path(chromium.display().to_string())
        .with_no_sandbox();
    Ok(Browser::launch(config).await?)
}

/// Evaluate a script that returns text, as a span of the page's trace.
async fn evaluate(page: &mut Page, name: &str, script: &str) -> Result<String, AnyError> {
    let mut span = page.start_span(name, "browser").ok_or("tracing is off")?;
    let text: String = page.evaluate(script).await?.into_value()?;
    span.end();
    span.add_attribute("length", text.len().to_string());
    page.record_span(span);
    Ok(text)
}

#[tokio::test]
async fn a_widget_name_reaches_no_other_file_and_no_script() -> Result<(), AnyError> {
    let widgets = Widgets::create()?;
    let url = widgets.preview().await?;
    let browser = chrome().await?;
    let mut page = browser.new_page().await?;
    page.goto(&url).await?;

    // Reads the widget, then shows it as a host page does, in a frame that can
    // reach this one.
    let show = |name: &str| {
        let uri = json!(format!("ui://app/{name}"));
        format!(
            "(async () => {{
              const answer = await fetch('/api/resources/read?uri=' + encodeURIComponent({uri}));
              const html = (await answer.json()).contents[0].text;
              const frame = document.createElement('iframe');
              const loaded = new Promise(done => frame.onload = done);
              frame.srcdoc = html;
              document.body.append(frame);
              await loaded;
              await new Promise(done => setTimeout(done, 300));
              return (window.pwned ? 'PWNED ' : '') + html;
            }})()"
        )
    };
    let absolute = widgets.absolute_secret();
    for name in ["../secret", "charts/../../secret", &absolute, "link-out"] {
        let html = evaluate(&mut page, "outside", &show(name)).await?;
        assert!(html.contains("Widget Load Error"), "{name}: {html}");
        assert!(!html.contains(SECRET), "{name}: {html}");
    }
    for name in [
        "<img src=x onerror=parent.pwned=1>",
        "</p><script>parent.pwned=1</script>",
    ] {
        let html = evaluate(&mut page, "markup", &show(name)).await?;
        assert!(!html.starts_with("PWNED"), "{name} ran");
    }
    let html = evaluate(&mut page, "inside", &show("charts/bar")).await?;
    assert!(html.contains("<p>the bar</p>"), "{html}");

    // The control: a frame like this one does run script that is not escaped.
    let control = "(async () => {
      const frame = document.createElement('iframe');
      frame.srcdoc = '<script>parent.pwned=1</script>';
      document.body.append(frame);
      await new Promise(done => setTimeout(done, 500));
      return String(window.pwned);
    })()";
    assert_eq!(evaluate(&mut page, "control", control).await?, "1");

    let trace = page.export_trace_json()?.ok_or("tracing is off")?;
    auth_trace::save("hostile-widgets", &trace, &[SECRET])?;
    Ok(browser.close().await?)
}

#[tokio::test]
async fn a_deep_script_does_not_take_the_server_down() -> Result<(), AnyError> {
    attack(
        "hostile-scripts",
        targets::openapi_server().await?,
        targets::deep_scripts(),
        targets::SCRIPT,
    )
    .await
}

#[tokio::test]
async fn a_deep_query_does_not_take_the_server_down() -> Result<(), AnyError> {
    let deep = vec![("type", targets::deep_query())];
    attack(
        "hostile-queries",
        targets::sql_server()?,
        deep,
        targets::QUERY,
    )
    .await
}

/// Submit the hostile code from a page, then code that must still be approved.
async fn attack(
    trace_name: &str,
    server: Server,
    hostile: Vec<(&str, String)>,
    ordinary: &str,
) -> Result<(), AnyError> {
    let config = RouterConfig {
        server_config: StreamableHttpServerConfig::stateless(),
        ..Default::default()
    };
    let server = Arc::new(server);
    let app = concurrent_router_with_config(server, config).route(
        "/app",
        axum::routing::get(|| async { axum::response::Html("<!doctype html><title>app</title>") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    let browser = chrome().await?;
    let mut page = browser.new_page().await?;
    page.goto(&format!("{url}/app")).await?;

    let validate = |code: &str| {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "validate_code", "arguments": {"code": code}
        }});
        let body = json!(body.to_string());
        format!(
            "fetch('/', {{method: 'POST', body: {body}, headers: {{
              'content-type': 'application/json',
              accept: 'application/json, text/event-stream'}}}}).then(answer => answer.text())"
        )
    };
    for (form, code) in hostile {
        let answer = evaluate(&mut page, form, &validate(&code)).await?;
        assert!(answer.contains("jsonrpc"), "{form}: {answer}");
    }
    let answer = evaluate(&mut page, "ordinary", &validate(ordinary)).await?;
    assert!(answer.contains("approval_token"), "{answer}");

    let trace = page.export_trace_json()?.ok_or("tracing is off")?;
    auth_trace::save(trace_name, &trace, &[])?;
    Ok(browser.close().await?)
}
