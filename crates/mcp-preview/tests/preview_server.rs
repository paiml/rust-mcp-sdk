//! End-to-end checks of a preview booted with `PreviewServer::bind` (Phase 130, D-11).
//!
//! Each test binds port 0 on loopback, spawns the serve future on the test
//! runtime and talks to it over HTTP. The MCP URL points at a closed port, so
//! no MCP server is needed: these routes never reach it.

use mcp_preview::{PreviewConfig, PreviewServer};
use std::net::SocketAddr;

/// A closed loopback port: nothing answers, and none of these routes call it.
const DEAD_MCP: &str = "http://127.0.0.1:9/mcp";

async fn boot(widget_sandbox: bool) -> SocketAddr {
    let config = PreviewConfig {
        port: 0,
        mcp_url: DEAD_MCP.into(),
        widget_sandbox,
        ..Default::default()
    };
    let (addr, serve) = PreviewServer::bind(config).await.expect("bind preview");
    tokio::spawn(serve);
    addr
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client")
}

async fn config_json(addr: SocketAddr) -> serde_json::Value {
    client()
        .get(format!("http://{addr}/api/config"))
        .send()
        .await
        .expect("GET /api/config")
        .json()
        .await
        .expect("config is JSON")
}

#[tokio::test]
async fn preview_bind_serves_config_and_page() {
    let addr = boot(true).await;
    assert!(addr.ip().is_loopback(), "bound {addr}, expected 127.0.0.1");
    assert_eq!(addr.ip().to_string(), "127.0.0.1");
    assert_ne!(addr.port(), 0, "bind must report the real port");

    let config = config_json(addr).await;
    assert_eq!(
        config["widget_sandbox"],
        serde_json::json!(true),
        "{config}"
    );

    let page = client()
        .get(format!("http://{addr}/"))
        .send()
        .await
        .expect("GET /")
        .text()
        .await
        .expect("page text");
    assert!(
        page.contains(r#"id="widget-frame""#),
        "positive control: the served page is not the preview host page"
    );
    assert!(page.contains("setAttribute('sandbox', 'allow-scripts')"));
    assert!(page.contains("removeAttribute('sandbox')"));
    for forbidden in [
        "window.parent.previewRuntime",
        "contentDocument",
        "contentWindow.openai",
    ] {
        assert!(
            !page.contains(forbidden),
            "the served page still reaches across the frame boundary with `{forbidden}`"
        );
    }
}

#[tokio::test]
async fn preview_bind_reports_unsandboxed() {
    let addr = boot(false).await;
    let config = config_json(addr).await;
    assert_eq!(
        config["widget_sandbox"],
        serde_json::json!(false),
        "{config}"
    );
}

#[tokio::test]
async fn preview_api_rejects_foreign_origin() {
    let addr = boot(true).await;
    let http = client();
    let evil = "http://evil.example";

    let call = http
        .post(format!("http://{addr}/api/tools/call"))
        .header("Origin", evil)
        .json(&serde_json::json!({ "name": "anything", "arguments": {} }))
        .send()
        .await
        .expect("POST /api/tools/call with Origin");
    assert_eq!(call.status().as_u16(), 403);

    let config = http
        .get(format!("http://{addr}/api/config"))
        .header("Origin", evil)
        .send()
        .await
        .expect("GET /api/config with Origin");
    assert_eq!(config.status().as_u16(), 403);

    // The same requests without an Origin header pass the guard.
    let call = http
        .post(format!("http://{addr}/api/tools/call"))
        .json(&serde_json::json!({ "name": "anything", "arguments": {} }))
        .send()
        .await
        .expect("POST /api/tools/call without Origin");
    assert_ne!(call.status().as_u16(), 403);

    let config = http
        .get(format!("http://{addr}/api/config"))
        .send()
        .await
        .expect("GET /api/config without Origin");
    assert_eq!(config.status().as_u16(), 200);

    // A same-origin fetch from the host page also passes.
    let same = http
        .get(format!("http://{addr}/api/config"))
        .header("Origin", format!("http://{addr}"))
        .send()
        .await
        .expect("GET /api/config same origin");
    assert_eq!(same.status().as_u16(), 200);
}

#[tokio::test]
async fn preview_assets_allow_opaque_origin() {
    let addr = boot(true).await;
    let response = client()
        .get(format!("http://{addr}/assets/widget-runtime.mjs"))
        .header("Origin", "null")
        .send()
        .await
        .expect("GET /assets/widget-runtime.mjs");
    assert_eq!(response.status().as_u16(), 200);
    let allow = response
        .headers()
        .get("access-control-allow-origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    assert_eq!(allow.as_deref(), Some("*"));

    // The opaque-origin widget is refused on the API.
    let api = client()
        .get(format!("http://{addr}/api/config"))
        .header("Origin", "null")
        .send()
        .await
        .expect("GET /api/config from opaque origin");
    assert_eq!(api.status().as_u16(), 403);
    assert!(api.headers().get("access-control-allow-origin").is_none());
}
