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

/// Send one raw HTTP/1.1 request and return the response's status code.
///
/// An HTTP client derives `Host` from the URL it connects to, so it cannot
/// say what a DNS-rebound browser says: the browser connects to 127.0.0.1
/// but sends the attacker-chosen name in `Host` (and in `Origin`). This
/// helper writes the headers itself, so a test can put any name in them
/// while still reaching the real bound preview.
async fn raw_status(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    origin: Option<&str>,
) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(origin) = origin {
        request.push_str(&format!("Origin: {origin}\r\n"));
    }
    request.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to the preview");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write the raw request");
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .expect("read the raw response");
    let text = String::from_utf8_lossy(&raw);
    text.lines()
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .filter(|code| code.len() == 3)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no HTTP status in the response to {method} {path}: {text:?}"))
}

/// CR-01 (T-130-50, T-130-76): a page on a DNS name rebound to 127.0.0.1
/// sends its own name in both `Host` and `Origin`, on the preview's real
/// port. Origin equals Host, so only a Host check can refuse it.
#[tokio::test]
async fn preview_api_refuses_rebound_host() {
    let addr = boot(true).await;
    let port = addr.port();
    let evil_host = format!("evil.example:{port}");
    let evil_origin = format!("http://evil.example:{port}");

    let call = raw_status(
        addr,
        "POST",
        "/api/tools/call",
        &evil_host,
        Some(&evil_origin),
    )
    .await;
    assert_eq!(call, 403, "a rebound page reached POST /api/tools/call");

    let config = raw_status(addr, "GET", "/api/config", &evil_host, Some(&evil_origin)).await;
    assert_eq!(config, 403, "a rebound page reached GET /api/config");

    // Positive control: the same raw request with this preview's loopback
    // authority in Host and Origin is served.
    let loopback = format!("127.0.0.1:{port}");
    let ok = raw_status(
        addr,
        "GET",
        "/api/config",
        &loopback,
        Some(&format!("http://{loopback}")),
    )
    .await;
    assert_eq!(ok, 200, "positive control: a loopback request was refused");
}

/// Every guarded route, each with the method its handler is mounted on.
const GUARDED: [(&str, &str); 6] = [
    ("GET", "/"),
    ("GET", "/api/config"),
    ("POST", "/api/tools/call"),
    ("POST", "/api/mcp"),
    ("GET", "/api/auth/status"),
    ("GET", "/ws"),
];

/// CR-01: the Host rule does not depend on an Origin header. A foreign Host
/// with no Origin is refused on every guarded route; the same requests with
/// this preview's loopback Host reach their handlers (whatever those answer:
/// an empty tool call is a 4xx from the JSON extractor, `/ws` without upgrade
/// headers a 4xx from the WebSocket extractor), never the guard's 403.
#[tokio::test]
async fn preview_api_refuses_foreign_host_without_origin() {
    let addr = boot(true).await;
    let port = addr.port();
    let evil = format!("evil.example:{port}");
    let loopback = format!("127.0.0.1:{port}");

    for (method, path) in GUARDED {
        let foreign = raw_status(addr, method, path, &evil, None).await;
        assert_eq!(
            foreign, 403,
            "{method} {path} with Host {evil} and no Origin"
        );

        let own = raw_status(addr, method, path, &loopback, None).await;
        assert_ne!(own, 403, "{method} {path} with Host {loopback} was refused");
    }
}

/// A loopback name on any port but the bound one is refused, and so is a
/// bare name (the bound port is never 80, so the default-port form is not
/// this preview).
#[tokio::test]
async fn preview_api_refuses_wrong_port() {
    let addr = boot(true).await;
    let port = addr.port();
    let other = if port == u16::MAX { port - 1 } else { port + 1 };
    assert_ne!(port, 80, "the test assumes a non-default bound port");

    for host in [
        format!("127.0.0.1:{other}"),
        format!("localhost:{other}"),
        "localhost".to_string(),
    ] {
        let status = raw_status(addr, "GET", "/api/config", &host, None).await;
        assert_eq!(status, 403, "GET /api/config with Host {host}");
    }

    // Positive control: the bound port is served.
    let own = raw_status(
        addr,
        "GET",
        "/api/config",
        &format!("localhost:{port}"),
        None,
    )
    .await;
    assert_eq!(own, 200, "positive control: localhost:{port} was refused");
}

/// Every loopback spelling of this preview is served, without an Origin and
/// with the matching same-origin `Origin`.
#[tokio::test]
async fn preview_api_accepts_loopback_authorities() {
    let addr = boot(true).await;
    let port = addr.port();

    for host in [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("LOCALHOST:{port}"),
        format!("[::1]:{port}"),
    ] {
        let bare = raw_status(addr, "GET", "/api/config", &host, None).await;
        assert_eq!(bare, 200, "GET /api/config with Host {host} and no Origin");

        let origin = format!("http://{host}");
        let same = raw_status(addr, "GET", "/api/config", &host, Some(&origin)).await;
        assert_eq!(
            same, 200,
            "GET /api/config with Host {host} and Origin {origin}"
        );
    }
}
