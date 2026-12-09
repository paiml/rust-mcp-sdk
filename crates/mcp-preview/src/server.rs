//! Preview server implementation

use anyhow::Result;
use axum::{
    extract::Request,
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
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
        let app = build_router(build_state(&config));
        let addr = SocketAddr::from(([127, 0, 0, 1], config.port));

        print_banner(&config);
        info!("Preview server starting on http://{}", addr);

        let listener = TcpListener::bind(addr).await?;
        axum::serve(listener, app).await?;

        Ok(())
    }

    /// Bind the preview server on `127.0.0.1:{config.port}` without printing.
    ///
    /// Port `0` picks any free port. Returns the real bound address and the
    /// serve future; the caller spawns or awaits it. Nothing is written to
    /// stdout, so an automated runner can own its output.
    pub async fn bind(
        config: PreviewConfig,
    ) -> Result<(
        SocketAddr,
        impl Future<Output = Result<()>> + Send + 'static,
    )> {
        let app = build_router(build_state(&config));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], config.port))).await?;
        let addr = listener.local_addr()?;
        let serve = async move {
            axum::serve(listener, app).await?;
            Ok(())
        };
        Ok((addr, serve))
    }
}

/// Build the shared state: the MCP proxy and the WASM builder.
fn build_state(config: &PreviewConfig) -> Arc<AppState> {
    let proxy = McpProxy::new_with_auth(&config.mcp_url, config.auth_header.clone());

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
/// no CORS layer and goes through [`same_origin_guard`].
fn build_router(state: Arc<AppState>) -> Router {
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
        .route("/api/auth/token-exchange", post(handlers::auth::token_exchange))
        .route("/api/auth/callback", get(handlers::auth::callback))
        .route("/api/auth/status", get(handlers::auth::status))
        // WebSocket for live updates
        .route("/ws", get(handlers::websocket::handler))
        .layer(middleware::from_fn(same_origin_guard));

    guarded.merge(public).with_state(state)
}

/// Reject a request whose `Origin` names a different authority than its `Host`.
///
/// A request with no `Origin` header (top-level navigation, curl, the OAuth
/// callback redirect) passes, as does a same-origin fetch from the host page.
/// A cross-origin page, or the opaque-origin widget (`Origin: null`), gets 403.
async fn same_origin_guard(request: Request, next: Next) -> Response {
    let headers = request.headers();
    if let Some(origin) = headers.get(header::ORIGIN) {
        let host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let same = origin
            .to_str()
            .map(|o| origin_matches_host(o, host))
            .unwrap_or(false);
        if !same {
            return (StatusCode::FORBIDDEN, "cross-origin request refused").into_response();
        }
    }
    next.run(request).await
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
        truncate_url(&config.mcp_url, 30)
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

    #[test]
    fn preview_config_defaults_to_sandboxed() {
        assert!(PreviewConfig::default().widget_sandbox);
    }
}
