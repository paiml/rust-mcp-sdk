//! Preview server implementation

use anyhow::Result;
use axum::{
    extract::{Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};
use tracing::info;

use crate::handlers;
use crate::proxy::McpProxy;
use crate::wasm_builder::{find_workspace_root, WasmBuilder};

/// OAuth configuration for browser-based PKCE flow.
///
/// When present, the preview server exposes `/api/auth/*` endpoints and
/// includes this config in the `/api/config` response so the browser JS
/// can initiate the OAuth popup flow.
#[derive(Debug, Clone, Default)]
pub struct OAuthPreviewConfig {
    /// OAuth client ID for the preview app.
    pub client_id: String,
    /// Authorization endpoint URL (for user login redirect).
    pub authorization_endpoint: String,
    /// Token endpoint URL (for code-to-token exchange).
    pub token_endpoint: String,
    /// Requested OAuth scopes.
    pub scopes: Vec<String>,
}

/// Preview mode controlling protocol validation strictness
#[derive(Debug, Clone, Default, PartialEq)]
pub enum PreviewMode {
    /// Standard MCP preview (default)
    #[default]
    Standard,
    /// ChatGPT strict protocol validation
    ChatGpt,
}

impl std::fmt::Display for PreviewMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Standard => write!(f, "standard"),
            Self::ChatGpt => write!(f, "chatgpt"),
        }
    }
}

/// Text direction of the widget document (G-130-R3-02).
///
/// Serialized lowercase (`"ltr"`, `"rtl"`), the values of the HTML `dir`
/// attribute the preview sets on the widget's `<html>` element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextDirection {
    /// Left to right.
    Ltr,
    /// Right to left.
    Rtl,
}

impl TextDirection {
    /// The serialized name, the HTML `dir` value: `ltr` or `rtl`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }
}

/// One synthetic tool result the preview page lists for delivery
/// (G-130-R3-03): `cargo pmcp preview --scenarios` builds one per server-less
/// `ui_open` step of a scenario file.
///
/// The page shows `label` as text in its selector and, when the entry is
/// delivered, hands `spec` to `automation.renderSynthetic`, the path a CI run
/// uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SyntheticEntry {
    /// What the selector shows (the scenario step's name). Rendered as text,
    /// never as markup.
    pub label: String,
    /// The host spec of `mcp_tester`'s `SyntheticOpen::host_spec()`:
    /// `{source: {uri} | {html}, arguments, delivery, result?, raw?}`.
    /// mcp-preview does not interpret it beyond passing it to the page.
    pub spec: serde_json::Value,
}

/// Configuration for the preview server
#[derive(Debug, Clone)]
pub struct PreviewConfig {
    /// URL of the target MCP server
    pub mcp_url: String,
    /// Port for the preview server
    pub port: u16,
    /// Initial tool to select
    pub initial_tool: Option<String>,
    /// Initial theme (light/dark)
    pub theme: String,
    /// Initial locale
    pub locale: String,
    /// Optional directory containing widget `.html` files for file-based authoring.
    ///
    /// When set, the preview server reads widget HTML directly from disk on each
    /// request (hot-reload without file watchers). Widgets are discovered by
    /// scanning this directory for `.html` files and mapping each to a
    /// `ui://app/{stem}` resource URI.
    /// A requested name that leads outside this directory is refused, and the
    /// error page escapes the name, path and error it shows.
    pub widgets_dir: Option<PathBuf>,
    /// Preview mode (standard or chatgpt)
    pub mode: PreviewMode,
    /// Optional `Authorization` header value for authenticated MCP servers.
    ///
    /// When set, the proxy attaches this header to every outbound request
    /// to the target MCP server.
    pub auth_header: Option<String>,
    /// OAuth configuration for browser-based PKCE flow (None = no browser OAuth).
    pub oauth_config: Option<OAuthPreviewConfig>,
    /// Load widgets in a sandboxed iframe (`sandbox="allow-scripts"`). Default `true`.
    ///
    /// Real MCP Apps hosts (Claude, ChatGPT) run widget code in a sandboxed
    /// frame with an opaque origin, so a widget cannot read its parent window
    /// or the host's storage. Previewing with the same sandbox makes a widget
    /// that only works with parent access fail here rather than in production.
    /// Set it to `false` only for legacy widgets that touch `window.parent`;
    /// `cargo pmcp preview --unsandboxed-widget` does that.
    pub widget_sandbox: bool,
    /// Width of the widget frame in CSS pixels (G-130-R3-01). `None` (the
    /// default) lets the frame fill its container, as before.
    ///
    /// The host page sizes the frame element, as a host constrains its iframe,
    /// so the widget's `window.innerWidth` is this width, and the host context
    /// reports it as `containerDimensions.width`. The page accepts 100..=4096
    /// and ignores anything else. Its presets (320, 390, 700) are provisional:
    /// the widths claude.ai and ChatGPT really give a widget are unmeasured.
    pub frame_width: Option<u32>,
    /// Direction of the widget document (G-130-R3-02). `None` (the default)
    /// leaves it to the locale: a locale whose language is written right to
    /// left (he, ar, fa, ur) implies `rtl`, any other sets no `dir` at all.
    pub dir: Option<TextDirection>,
    /// Synthetic tool results the page lists for delivery (G-130-R3-03).
    /// Empty (the default) hides the page's synthetic panel and leaves
    /// `/api/config` unchanged.
    pub synthetic: Vec<SyntheticEntry>,
}

impl PreviewConfig {
    /// True when an MCP server is configured. An empty `mcp_url` means none:
    /// a server-less preview (G-130-R3-03), whose proxy refuses every server
    /// call without a network request.
    pub fn has_server(&self) -> bool {
        !self.mcp_url.is_empty()
    }

    /// The MCP server URL, or `None` for a server-less preview
    /// ([`PreviewConfig::has_server`]).
    pub fn server_url(&self) -> Option<&str> {
        self.has_server().then_some(self.mcp_url.as_str())
    }
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            mcp_url: "http://localhost:3000".to_string(),
            port: 8765,
            initial_tool: None,
            theme: "light".to_string(),
            locale: "en-US".to_string(),
            widgets_dir: None,
            mode: PreviewMode::default(),
            auth_header: None,
            oauth_config: None,
            widget_sandbox: true,
            frame_width: None,
            dir: None,
            synthetic: Vec::new(),
        }
    }
}

/// Shared application state
pub struct AppState {
    pub config: PreviewConfig,
    pub proxy: McpProxy,
    pub wasm_builder: WasmBuilder,
}

/// MCP Preview Server
pub struct PreviewServer;

impl PreviewServer {
    /// Start the preview server, printing a banner, and serve until stopped.
    pub async fn start(config: PreviewConfig) -> Result<()> {
        print_banner(&config);
        let (addr, serve) = Self::bind(config).await?;
        info!("Preview server listening on http://{}", addr);
        serve.await
    }

    /// Bind the preview server on `127.0.0.1:{config.port}` without printing.
    ///
    /// Port `0` picks any free port. Returns the real bound address and the
    /// serve future; the caller spawns or awaits it. Nothing is written to
    /// stdout, so an automated runner can own its output.
    ///
    /// The listener is bound before the router is built, because the API's
    /// same-origin guard checks every request's `Host` against the port
    /// actually bound (which differs from `config.port` when that is `0`).
    pub async fn bind(
        config: PreviewConfig,
    ) -> Result<(
        SocketAddr,
        impl Future<Output = Result<()>> + Send + 'static,
    )> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], config.port))).await?;
        let addr = listener.local_addr()?;
        let app = build_router(build_state(&config), addr.port());
        let serve = async move {
            axum::serve(listener, app).await?;
            Ok(())
        };
        Ok((addr, serve))
    }
}

/// Build the shared state: the MCP proxy and the WASM builder.
fn build_state(config: &PreviewConfig) -> Arc<AppState> {
    let proxy = McpProxy::new_with_auth(config.server_url(), config.auth_header.clone());

    // Locate the workspace root to find the WASM client source
    let cwd = std::env::current_dir().unwrap_or_default();
    let workspace_root = find_workspace_root(&cwd).unwrap_or_else(|| cwd.clone());
    let wasm_source_dir = workspace_root.join("examples").join("wasm-client");
    let wasm_cache_dir = workspace_root.join("target").join("wasm-bridge");
    let wasm_builder = WasmBuilder::new(wasm_source_dir, wasm_cache_dir);

    Arc::new(AppState {
        config: config.clone(),
        proxy,
        wasm_builder,
    })
}

/// Build the router.
///
/// Only `/assets/*` and `/wasm/*` answer cross-origin (`Access-Control-Allow-Origin: *`,
/// GET only): the sandboxed widget has an opaque origin and loads its runtime
/// module from `/assets`. Every other route, including the `/api/*` proxy
/// routes that forward configured authorization, `/api/auth/*` and `/ws`, has
/// no CORS layer and goes through [`same_origin_guard`], which is given the
/// bound `port` so it can check the request's `Host`.
fn build_router(state: Arc<AppState>, port: u16) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET]);

    let public = Router::new()
        // WASM artifact serving (catch-all for nested snippets/ paths)
        .route("/wasm/{*path}", get(handlers::wasm::serve_artifact))
        // Static assets
        .route("/assets/{*path}", get(handlers::assets::serve))
        .layer(cors);

    let guarded = Router::new()
        // Main preview page
        .route("/", get(handlers::page::index))
        // API endpoints - tools
        .route("/api/config", get(handlers::api::get_config))
        .route("/api/tools", get(handlers::api::list_tools))
        .route("/api/tools/call", post(handlers::api::call_tool))
        // API endpoints - resources
        .route("/api/resources", get(handlers::api::list_resources))
        .route("/api/resources/read", get(handlers::api::read_resource))
        // API endpoints - session management
        .route("/api/reconnect", post(handlers::api::reconnect))
        .route("/api/status", get(handlers::api::status))
        // API endpoints - MCP proxy (same-origin forward for WASM client)
        .route("/api/mcp", post(handlers::api::forward_mcp))
        // API endpoints - WASM bridge
        .route("/api/wasm/build", post(handlers::wasm::trigger_build))
        .route("/api/wasm/status", get(handlers::wasm::build_status))
        // API endpoints - OAuth
        .route(
            "/api/auth/token-exchange",
            post(handlers::auth::token_exchange),
        )
        .route("/api/auth/callback", get(handlers::auth::callback))
        .route("/api/auth/status", get(handlers::auth::status))
        // WebSocket for live updates
        .route("/ws", get(handlers::websocket::handler))
        .layer(middleware::from_fn_with_state(port, same_origin_guard));

    guarded.merge(public).with_state(state)
}

/// Refuse a request that does not address this preview by its loopback name,
/// then refuse one whose `Origin` names a different authority than its `Host`.
///
/// The `Host` check comes first and applies to every request, including one
/// with no `Origin` header. The request authority (the `Host` header, or the
/// URI authority when the header is absent, as in HTTP/2 or an absolute-form
/// request) must be `127.0.0.1:{port}`, `localhost:{port}` or `[::1]:{port}`
/// for the port this preview bound; anything else gets 403
/// `request Host is not this preview's loopback address`.
///
/// Why: DNS rebinding. A page on a name the attacker rebinds to 127.0.0.1
/// sends that name in both `Host` and `Origin`, so `Origin == Host` alone
/// proves nothing; only a `Host` that names this preview does (CR-01,
/// T-130-50, T-130-76).
///
/// Then the `Origin` rule: a request with no `Origin` (top-level navigation,
/// curl, the OAuth callback redirect) passes, as does a same-origin fetch from
/// the host page. A cross-origin page, or the opaque-origin widget
/// (`Origin: null`), gets 403 `cross-origin request refused`.
async fn same_origin_guard(State(port): State<u16>, request: Request, next: Next) -> Response {
    if let Err(refusal) = check_request_origin(&request, port) {
        return (StatusCode::FORBIDDEN, refusal).into_response();
    }
    next.run(request).await
}

/// The guard's decision: `Ok` to serve, or `Err` with the 403 body.
fn check_request_origin(request: &Request, port: u16) -> Result<(), &'static str> {
    let headers = request.headers();
    let authority = match headers.get(header::HOST) {
        Some(host) => host.to_str().ok(),
        None => request.uri().authority().map(|a| a.as_str()),
    };
    let Some(authority) = authority.filter(|a| host_is_loopback_authority(a, port)) else {
        return Err("request Host is not this preview's loopback address");
    };
    if let Some(origin) = headers.get(header::ORIGIN) {
        let same = origin
            .to_str()
            .map(|o| origin_matches_host(o, authority))
            .unwrap_or(false);
        if !same {
            return Err("cross-origin request refused");
        }
    }
    Ok(())
}

/// True when `host` is one of this preview's loopback authorities:
/// `127.0.0.1:{port}`, `localhost:{port}` or `[::1]:{port}`, compared ASCII
/// case-insensitively and without trimming. When `port` is 80 the bare names
/// are accepted too, because a browser omits the default port.
fn host_is_loopback_authority(host: &str, port: u16) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| {
        host.eq_ignore_ascii_case(&format!("{name}:{port}"))
            || (port == 80 && host.eq_ignore_ascii_case(name))
    })
}

/// True when the authority (`host[:port]`) of `origin` equals `host`, ignoring ASCII case.
///
/// An origin without a `scheme://` prefix (for example `null`) never matches.
fn origin_matches_host(origin: &str, host: &str) -> bool {
    match origin.split_once("://") {
        Some((_, authority)) => !host.is_empty() && authority.eq_ignore_ascii_case(host),
        None => false,
    }
}

fn print_banner(config: &PreviewConfig) {
    println!();
    println!("\x1b[1;36m╔══════════════════════════════════════════════════╗\x1b[0m");
    println!("\x1b[1;36m║          MCP Apps Preview Server                 ║\x1b[0m");
    println!("\x1b[1;36m╠══════════════════════════════════════════════════╣\x1b[0m");
    println!(
        "\x1b[1;36m║\x1b[0m  Preview:    \x1b[1;33mhttp://localhost:{:<5}\x1b[0m             \x1b[1;36m║\x1b[0m",
        config.port
    );
    println!(
        "\x1b[1;36m║\x1b[0m  MCP Server: \x1b[1;32m{:<30}\x1b[0m   \x1b[1;36m║\x1b[0m",
        banner_server(config.server_url())
    );
    if let Some(ref widgets_dir) = config.widgets_dir {
        println!(
            "\x1b[1;36m║\x1b[0m  Widgets:    \x1b[1;35m{:<30}\x1b[0m   \x1b[1;36m║\x1b[0m",
            truncate_url(&widgets_dir.display().to_string(), 30)
        );
        info!(
            "Widgets directory: {} (hot-reload enabled)",
            widgets_dir.display()
        );
    }
    println!(
        "\x1b[1;36m║\x1b[0m  Mode:       {:<30}   \x1b[1;36m║\x1b[0m",
        match config.mode {
            PreviewMode::ChatGpt => "\x1b[1;31mChatGPT Strict\x1b[0m",
            PreviewMode::Standard => "\x1b[1;32mStandard MCP Apps\x1b[0m",
        }
    );
    if !config.widget_sandbox {
        println!(
            "\x1b[1;36m║\x1b[0m  Sandbox:    \x1b[1;31m{:<30}\x1b[0m   \x1b[1;36m║\x1b[0m",
            "OFF (--unsandboxed-widget)"
        );
    }
    println!("\x1b[1;36m╠══════════════════════════════════════════════════╣\x1b[0m");
    println!(
        "\x1b[1;36m║\x1b[0m  Press Ctrl+C to stop                           \x1b[1;36m║\x1b[0m"
    );
    println!("\x1b[1;36m╚══════════════════════════════════════════════════╝\x1b[0m");
    println!();
}

/// The banner's MCP Server value: the URL (truncated to the 30-column cell),
/// or `none (no MCP server)` for a server-less preview (no URL,
/// G-130-R3-03), so the banner never shows a blank server.
fn banner_server(mcp_url: Option<&str>) -> String {
    mcp_url.map_or_else(
        || "none (no MCP server)".to_string(),
        |url| truncate_url(url, 30),
    )
}

fn truncate_url(url: &str, max_len: usize) -> String {
    if url.len() <= max_len {
        url.to_string()
    } else {
        format!("{}...", &url[..max_len - 3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_matches_same_authority() {
        assert!(origin_matches_host(
            "http://127.0.0.1:8765",
            "127.0.0.1:8765"
        ));
        assert!(origin_matches_host(
            "http://LocalHost:8765",
            "localhost:8765"
        ));
        assert!(origin_matches_host("http://localhost", "localhost"));
    }

    #[test]
    fn origin_rejects_foreign_or_opaque() {
        assert!(!origin_matches_host(
            "http://evil.example",
            "127.0.0.1:8765"
        ));
        assert!(!origin_matches_host(
            "http://127.0.0.1:9999",
            "127.0.0.1:8765"
        ));
        assert!(!origin_matches_host("null", "127.0.0.1:8765"));
        assert!(!origin_matches_host("http://127.0.0.1:8765", ""));
    }

    /// G-130-R3-03 (130-29): a server-less preview's banner names no server
    /// instead of a blank cell; a URL is shown as before.
    #[test]
    fn banner_server_names_serverless_preview() {
        assert_eq!(banner_server(None), "none (no MCP server)");
        assert_eq!(
            banner_server(Some("http://localhost:3000")),
            "http://localhost:3000",
            "positive control: a URL is shown unchanged"
        );
        assert_eq!(
            banner_server(Some(&"x".repeat(40))),
            format!("{}...", "x".repeat(27))
        );
    }

    #[test]
    fn preview_config_has_server_only_with_a_url() {
        let none = PreviewConfig {
            mcp_url: String::new(),
            ..PreviewConfig::default()
        };
        assert!(!none.has_server());
        assert_eq!(none.server_url(), None);
        let some = PreviewConfig::default();
        assert!(some.has_server(), "positive control: the default has a URL");
        assert_eq!(some.server_url(), Some("http://localhost:3000"));
    }

    #[test]
    fn preview_config_defaults_to_sandboxed() {
        assert!(PreviewConfig::default().widget_sandbox);
    }

    #[test]
    fn host_is_loopback_authority_table() {
        for p in [1u16, 80, 8765, 65535] {
            for name in ["127.0.0.1", "localhost", "LocalHost", "LOCALHOST", "[::1]"] {
                let host = format!("{name}:{p}");
                assert!(host_is_loopback_authority(&host, p), "{host} on {p}");
            }

            let next = u32::from(p) + 1;
            let mut refused = vec![
                format!("evil.example:{p}"),
                format!("127.0.0.1.evil.example:{p}"),
                format!("localhost.evil.example:{p}"),
                format!("127.0.0.2:{p}"),
                format!("0.0.0.0:{p}"),
                format!("127.0.0.1:{next}"),
                format!("127.0.0.1:{p}0"),
                String::new(),
                format!("localhost:{p} "),
                format!("user@localhost:{p}"),
            ];
            if p != 80 {
                refused.extend(["[::1]", "127.0.0.1", "localhost"].map(String::from));
            }
            for host in refused {
                assert!(!host_is_loopback_authority(&host, p), "{host:?} on {p}");
            }
        }

        // The default port: a browser omits it, so the bare names pass.
        for name in ["127.0.0.1", "localhost", "[::1]"] {
            assert!(host_is_loopback_authority(name, 80), "{name} on 80");
        }
    }
}
