//! API handlers for tool and resource operations

use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Json},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

use crate::proxy::{McpRequestError, ToolCallResult, ToolInfo};
use crate::server::{AppState, SyntheticEntry, TextDirection};

/// Configuration response
#[derive(Serialize)]
pub struct ConfigResponse {
    pub mcp_url: String,
    pub theme: String,
    pub locale: String,
    pub initial_tool: Option<String>,
    pub mode: String,
    pub descriptor_keys: Vec<String>,
    pub invocation_keys: Vec<String>,
    /// Whether the host page loads widgets with `sandbox="allow-scripts"`.
    pub widget_sandbox: bool,
    /// OAuth configuration for browser-based PKCE flow (null when OAuth not configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth_config: Option<OAuthConfigResponse>,
    /// Widget frame width in CSS pixels (G-130-R3-01); omitted when unset, so
    /// a default preview's config is unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_width: Option<u32>,
    /// Direction of the widget document (G-130-R3-02); omitted when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<TextDirection>,
    /// Synthetic tool results the page lists for delivery (G-130-R3-03);
    /// omitted when there are none, so a default preview's config is
    /// unchanged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub synthetic: Vec<SyntheticEntry>,
}

/// OAuth configuration exposed to the browser.
#[derive(Serialize)]
pub struct OAuthConfigResponse {
    pub client_id: String,
    pub authorization_endpoint: String,
    pub scopes: Vec<String>,
}

/// Get preview configuration
///
/// In standard mode, descriptor and invocation keys are empty (no ChatGPT
/// extensions active). In chatgpt mode, the full set of ChatGPT-specific
/// keys is returned so the browser-side AppBridge activates emulation.
pub async fn get_config(State(state): State<Arc<AppState>>) -> Json<ConfigResponse> {
    Json(config_response(&state.config))
}

/// Build the `/api/config` body from the preview configuration.
fn config_response(config: &crate::server::PreviewConfig) -> ConfigResponse {
    use crate::server::PreviewMode;

    let is_chatgpt = config.mode == PreviewMode::ChatGpt;

    let descriptor_keys = if is_chatgpt {
        // Mirror of pmcp::types::ui::CHATGPT_DESCRIPTOR_KEYS
        vec![
            "openai/outputTemplate".into(),
            "openai/toolInvocation/invoking".into(),
            "openai/toolInvocation/invoked".into(),
            "openai/widgetAccessible".into(),
        ]
    } else {
        // Standard MCP Apps: nested _meta.ui.resourceUri — top-level key is "ui"
        vec!["ui".into()]
    };

    let invocation_keys = if is_chatgpt {
        vec![
            "openai/toolInvocation/invoking".into(),
            "openai/toolInvocation/invoked".into(),
        ]
    } else {
        vec![]
    };

    let oauth_config = config.oauth_config.as_ref().map(|oc| OAuthConfigResponse {
        client_id: oc.client_id.clone(),
        authorization_endpoint: oc.authorization_endpoint.clone(),
        scopes: oc.scopes.clone(),
    });

    ConfigResponse {
        mcp_url: config.mcp_url.clone(),
        theme: config.theme.clone(),
        locale: config.locale.clone(),
        initial_tool: config.initial_tool.clone(),
        mode: config.mode.to_string(),
        descriptor_keys,
        invocation_keys,
        widget_sandbox: config.widget_sandbox,
        oauth_config,
        frame_width: config.frame_width,
        dir: config.dir,
        synthetic: config.synthetic.clone(),
    }
}

/// Tools list response
#[derive(Serialize)]
pub struct ToolsResponse {
    pub tools: Vec<ToolInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// List available tools from the MCP server.
///
/// In ChatGPT mode, enriches each tool's `_meta` with ChatGPT-specific keys
/// derived from the standard `ui.resourceUri` nested key. This ensures
/// mcp-preview validates the full ChatGPT protocol even when the server
/// emits standard-only metadata.
///
/// Returns upstream 401/403 status codes instead of wrapping them.
pub async fn list_tools(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ToolsResponse>, (StatusCode, String)> {
    match state.proxy.list_tools().await {
        Ok(mut tools) => {
            if state.config.mode == crate::server::PreviewMode::ChatGpt {
                for tool in &mut tools {
                    enrich_meta_for_chatgpt(&mut tool.meta);
                }
            }
            Ok(Json(ToolsResponse { tools, error: None }))
        },
        Err(McpRequestError::AuthRequired(status_code, body)) => {
            let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::UNAUTHORIZED);
            Err((status, body))
        },
        Err(McpRequestError::Other(e)) => Ok(Json(ToolsResponse {
            tools: vec![],
            error: Some(e.to_string()),
        })),
    }
}

/// Tool call request
#[derive(Deserialize)]
pub struct CallToolRequest {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Call a tool on the MCP server.
///
/// In ChatGPT mode, enriches the response `_meta` with invocation keys
/// so the protocol tab validates correctly.
///
/// Returns upstream 401/403 status codes instead of wrapping them.
pub async fn call_tool(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CallToolRequest>,
) -> Result<Json<ToolCallResult>, (StatusCode, String)> {
    match state
        .proxy
        .call_tool(&request.name, request.arguments)
        .await
    {
        Ok(mut result) => {
            if state.config.mode == crate::server::PreviewMode::ChatGpt {
                enrich_meta_for_chatgpt(&mut result.meta);
            }
            Ok(Json(result))
        },
        Err(McpRequestError::AuthRequired(status_code, body)) => {
            let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::UNAUTHORIZED);
            Err((status, body))
        },
        Err(McpRequestError::Other(e)) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

/// Query parameters for resource read requests
#[derive(Deserialize)]
pub struct ReadResourceParams {
    pub uri: String,
}

/// Outcome of fetching proxy-side UI resources.
enum ProxyResourcesOutcome {
    /// Proxy returned a (possibly empty) resource list — already merged into the accumulator.
    Merged,
    /// Proxy errored AND no disk widgets exist; caller returns this Json directly.
    EmptyResultWithError(Value),
    /// Proxy errored but disk widgets exist; carry on without proxy contribution.
    ErrorIgnored,
}

/// List UI resources from the MCP server and any file-based widgets.
///
/// When `widgets_dir` is configured, discovered `.html` files are merged with
/// proxy-fetched resources. Proxy resources are filtered to those whose MIME type
/// contains "html" (case-insensitive).
pub async fn list_resources(State(state): State<Arc<AppState>>) -> Json<Value> {
    let mut all_resources: Vec<Value> = Vec::new();

    if let Some(ref widgets_dir) = state.config.widgets_dir {
        merge_disk_widgets(&mut all_resources, widgets_dir);
    }

    if let ProxyResourcesOutcome::EmptyResultWithError(err_json) =
        merge_proxy_resources(&mut all_resources, &state).await
    {
        return Json(err_json);
    }

    if state.config.mode == crate::server::PreviewMode::ChatGpt {
        for resource in &mut all_resources {
            enrich_value_meta_for_chatgpt(resource);
        }
    }

    Json(json!({ "resources": all_resources }))
}

/// Walk `widgets_dir` for `.html` files and append each as a `ui://app/{stem}`
/// resource entry.
fn merge_disk_widgets(all_resources: &mut Vec<Value>, widgets_dir: &std::path::Path) {
    let entries = match std::fs::read_dir(widgets_dir) {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(
                "Failed to read widgets directory {}: {}",
                widgets_dir.display(),
                e
            );
            return;
        },
    };

    let mut widget_entries: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|ext| ext.to_str()) == Some("html"))
        .collect();
    widget_entries.sort_by_key(std::fs::DirEntry::file_name);

    for entry in widget_entries {
        if let Some(stem) = entry
            .path()
            .file_stem()
            .and_then(|s| s.to_str().map(String::from))
        {
            all_resources.push(json!({
                "uri": format!("ui://app/{}", stem),
                "name": stem,
                "description": format!("Widget from {}", entry.path().display()),
                "mimeType": "text/html"
            }));
        }
    }

    tracing::debug!(
        "Discovered {} widget(s) from {}",
        all_resources.len(),
        widgets_dir.display()
    );
}

/// Fetch proxy resources, filter to HTML/ui:// surface, and merge into the
/// accumulator. Returns an outcome describing how the caller should proceed.
async fn merge_proxy_resources(
    all_resources: &mut Vec<Value>,
    state: &Arc<AppState>,
) -> ProxyResourcesOutcome {
    match state.proxy.list_resources().await {
        Ok(resources) => {
            for r in resources.into_iter().filter(is_ui_resource) {
                if !uri_already_present(all_resources, &r.uri) {
                    all_resources.push(json!({
                        "uri": r.uri,
                        "name": r.name,
                        "description": r.description,
                        "mimeType": r.mime_type,
                        "_meta": r.meta
                    }));
                }
            }
            ProxyResourcesOutcome::Merged
        },
        Err(McpRequestError::AuthRequired(_, _)) => {
            tracing::warn!("Proxy list_resources returned auth error (401/403)");
            if all_resources.is_empty() {
                ProxyResourcesOutcome::EmptyResultWithError(
                    json!({ "resources": [], "error": "Authentication required" }),
                )
            } else {
                ProxyResourcesOutcome::ErrorIgnored
            }
        },
        Err(McpRequestError::Other(e)) => {
            tracing::warn!("Proxy list_resources failed: {}", e);
            if all_resources.is_empty() {
                ProxyResourcesOutcome::EmptyResultWithError(
                    json!({ "resources": [], "error": e.to_string() }),
                )
            } else {
                ProxyResourcesOutcome::ErrorIgnored
            }
        },
    }
}

/// Predicate: accept resources with HTML MIME types or `ui://` URIs (MCP Apps convention).
fn is_ui_resource(r: &crate::proxy::ResourceInfo) -> bool {
    let mime_match = r
        .mime_type
        .as_deref()
        .is_some_and(|m| m.to_lowercase().contains("html"));
    let uri_match = r.uri.starts_with("ui://");
    mime_match || uri_match
}

/// Predicate: a resource with `target_uri` is already in the accumulator
/// (used to skip proxy resources dominated by disk widgets).
fn uri_already_present(all_resources: &[Value], target_uri: &str) -> bool {
    all_resources
        .iter()
        .any(|existing| existing.get("uri").and_then(|v| v.as_str()) == Some(target_uri))
}

/// Read a resource by URI.
///
/// When `widgets_dir` is configured and the URI matches `ui://app/{name}`,
/// reads the widget HTML directly from disk and auto-injects the bridge
/// script tag. Every browser refresh reads fresh HTML from disk (hot-reload).
///
/// For all other URIs, falls through to the MCP proxy.
pub async fn read_resource(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(params): axum::extract::Query<ReadResourceParams>,
) -> Json<Value> {
    // Check if this is a file-based widget (ui://app/{name})
    if let Some(ref widgets_dir) = state.config.widgets_dir {
        if let Some(widget_name) = params.uri.strip_prefix("ui://app/") {
            let file_path = widgets_dir.join(format!("{}.html", widget_name));
            let html = match pmcp_widget_utils::read_widget_file(widgets_dir, widget_name) {
                Ok(content) => {
                    tracing::debug!(
                        "Reading widget file: {} ({} bytes)",
                        file_path.display(),
                        content.len()
                    );
                    // Auto-inject bridge script
                    inject_bridge_script(&content, "/assets/widget-runtime.mjs")
                },
                Err(err) => {
                    tracing::warn!("Failed to read widget {}: {}", file_path.display(), err);
                    widget_error_html(widget_name, &file_path, &err.to_string())
                },
            };

            return Json(json!({
                "contents": [{
                    "uri": params.uri,
                    "text": html,
                    "mimeType": "text/html"
                }]
            }));
        }
    }

    // Fall through to proxy for non-widget or non-configured resources
    match state.proxy.read_resource(&params.uri).await {
        Ok(result) => {
            let mut body = json!({
                "contents": result.contents,
                "_meta": result.meta
            });
            if state.config.mode == crate::server::PreviewMode::ChatGpt {
                body["chatgpt"] = chatgpt_report_for(&result.contents, &state.config.mcp_url);
            }
            Json(body)
        },
        Err(e) => Json(json!({ "contents": null, "error": e.to_string() })),
    }
}

/// ChatGPT checks for the widget body of a `resources/read` result: the first
/// HTML content item (the one the preview renders), or the first item.
fn chatgpt_report_for(contents: &[crate::proxy::ResourceContentItem], mcp_url: &str) -> Value {
    let body = contents
        .iter()
        .find(|c| c.mime_type.as_deref().is_some_and(|m| m.contains("html")))
        .or_else(|| contents.first());
    let meta = body
        .and_then(|c| c.meta.as_ref())
        .and_then(Value::as_object);
    crate::chatgpt::contents_report(meta, mcp_url)
}

/// Insert a bridge script tag into widget HTML.
///
/// Delegates to the shared `pmcp-widget-utils` crate (single source of truth).
fn inject_bridge_script(html: &str, bridge_url: &str) -> String {
    pmcp_widget_utils::inject_bridge_script(html, bridge_url)
}

/// Generate a styled HTML error page for a widget that failed to load from disk.
fn widget_error_html(name: &str, path: &std::path::Path, error: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <title>Widget Error: {name}</title>
    <style>
        body {{
            font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif;
            background: #1a1a2e;
            color: #eee;
            display: flex;
            align-items: center;
            justify-content: center;
            min-height: 100vh;
            margin: 0;
            padding: 20px;
        }}
        .error-card {{
            background: #4a1515;
            border: 1px solid #ff6b6b;
            border-radius: 12px;
            padding: 24px 32px;
            max-width: 560px;
            width: 100%;
        }}
        h2 {{ color: #ff6b6b; margin: 0 0 12px 0; font-size: 1.2rem; }}
        .file-path {{
            font-family: monospace;
            font-size: 0.85rem;
            color: #ffcc00;
            background: rgba(0,0,0,0.3);
            padding: 6px 10px;
            border-radius: 6px;
            word-break: break-all;
            margin-bottom: 12px;
        }}
        .error-message {{ font-family: monospace; font-size: 0.85rem; color: #ff9999; }}
        .hint {{ margin-top: 16px; font-size: 0.85rem; color: #888; }}
    </style>
</head>
<body>
    <div class="error-card">
        <h2>Widget Load Error</h2>
        <div class="file-path">{path}</div>
        <div class="error-message">{error}</div>
        <div class="hint">Create or fix the widget file and refresh the browser to retry.</div>
    </div>
</body>
</html>"#,
        name = pmcp_widget_utils::escape_html(name),
        path = pmcp_widget_utils::escape_html(&path.display().to_string()),
        error = pmcp_widget_utils::escape_html(error),
    )
}

/// Reconnect to the MCP server by resetting the session and
/// re-initializing via a tool list request.
pub async fn reconnect(State(state): State<Arc<AppState>>) -> Json<Value> {
    state.proxy.reset_session().await;
    match state.proxy.list_tools().await {
        Ok(tools) => Json(json!({
            "success": true,
            "toolCount": tools.len()
        })),
        Err(e) => Json(json!({
            "success": false,
            "error": e.to_string()
        })),
    }
}

/// Check whether the MCP session is currently connected.
pub async fn status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let connected = state.proxy.is_connected().await;
    Json(json!({ "connected": connected }))
}

/// Forward a raw JSON-RPC request to the MCP server.
///
/// Used by the WASM bridge client to avoid CORS issues: the browser
/// fetches same-origin `/api/mcp` and this handler proxies to the
/// actual MCP server. Forwards MCP session headers so the WASM client
/// can maintain its own session.
pub async fn forward_mcp(
    State(state): State<Arc<AppState>>,
    req_headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    use crate::proxy::{MCP_PROTOCOL_VERSION, MCP_SESSION_ID};

    // Extract MCP headers from the WASM client's request to forward upstream
    let session_id = req_headers
        .get(MCP_SESSION_ID)
        .and_then(|v| v.to_str().ok());
    let protocol_version = req_headers
        .get(MCP_PROTOCOL_VERSION)
        .and_then(|v| v.to_str().ok());

    match state
        .proxy
        .forward_raw(body, session_id, protocol_version)
        .await
    {
        Ok(result) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            if let Some(ref sid) = result.session_id {
                if let Ok(val) = HeaderValue::from_str(sid) {
                    headers.insert(MCP_SESSION_ID, val);
                }
            }
            if let Some(ref ver) = result.protocol_version {
                if let Ok(val) = HeaderValue::from_str(ver) {
                    headers.insert(MCP_PROTOCOL_VERSION, val);
                }
            }
            (StatusCode::OK, headers, result.body).into_response()
        },
        Err(McpRequestError::AuthRequired(status_code, body)) => {
            let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::UNAUTHORIZED);
            (status, body).into_response()
        },
        Err(McpRequestError::Other(e)) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

/// Inject ChatGPT-specific keys into a `_meta` map.
///
/// Derives `openai/outputTemplate` from `ui.resourceUri` (nested) or
/// `ui/resourceUri` (flat legacy key). Also injects default invocation
/// messages and `widgetAccessible`. Uses `entry().or_insert` so server-provided
/// keys are never overwritten.
fn enrich_chatgpt_meta_map(map: &mut serde_json::Map<String, Value>) {
    let resource_uri = map
        .get("ui")
        .and_then(|ui| ui.get("resourceUri"))
        .and_then(Value::as_str)
        .or_else(|| map.get("ui/resourceUri").and_then(Value::as_str))
        .map(String::from);

    if let Some(uri) = resource_uri {
        map.entry("openai/outputTemplate")
            .or_insert_with(|| Value::String(uri));
        map.entry("openai/widgetAccessible")
            .or_insert_with(|| Value::Bool(true));
        map.entry("openai/toolInvocation/invoking")
            .or_insert_with(|| Value::String("Running...".into()));
        map.entry("openai/toolInvocation/invoked")
            .or_insert_with(|| Value::String("Done".into()));
    }
}

/// Enrich a typed `_meta` field (`Option<Value>`) for ChatGPT mode.
fn enrich_meta_for_chatgpt(meta: &mut Option<Value>) {
    if let Some(Value::Object(ref mut map)) = meta {
        enrich_chatgpt_meta_map(map);
    }
}

/// Enrich a loose JSON object's `_meta` field for ChatGPT mode.
fn enrich_value_meta_for_chatgpt(resource: &mut Value) {
    if let Some(Value::Object(map)) = resource.get_mut("_meta") {
        enrich_chatgpt_meta_map(map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G-130-R3-01/02 (130-26): `frame_width` and `dir` reach `/api/config`
    /// only when set, so a default preview's config body is unchanged.
    #[test]
    fn config_reports_environment_only_when_set() {
        let body = serde_json::to_value(config_response(&crate::server::PreviewConfig::default()))
            .unwrap();
        let obj = body.as_object().expect("a JSON object");
        assert!(
            obj.contains_key("widget_sandbox"),
            "positive control: the body carries its usual keys: {body}"
        );
        assert!(!obj.contains_key("frame_width"), "no frame_width: {body}");
        assert!(!obj.contains_key("dir"), "no dir: {body}");

        let sized = crate::server::PreviewConfig {
            frame_width: Some(390),
            dir: Some(crate::server::TextDirection::Rtl),
            ..Default::default()
        };
        let body = serde_json::to_value(config_response(&sized)).unwrap();
        assert_eq!(body["frame_width"], json!(390));
        assert_eq!(body["dir"], json!("rtl"));
        let ltr = crate::server::PreviewConfig {
            dir: Some(crate::server::TextDirection::Ltr),
            ..Default::default()
        };
        let body = serde_json::to_value(config_response(&ltr)).unwrap();
        assert_eq!(body["dir"], json!("ltr"));
        assert!(
            body.get("frame_width").is_none(),
            "width stays unset: {body}"
        );
    }

    /// G-130-R3-03 (130-29): `/api/config` carries `synthetic` only when the
    /// preview has entries, so a default preview's config body is unchanged;
    /// with entries it is the list of `{label, spec}` in order.
    #[test]
    fn config_omits_synthetic_when_empty() {
        let body = serde_json::to_value(config_response(&crate::server::PreviewConfig::default()))
            .unwrap();
        let obj = body.as_object().expect("a JSON object");
        assert!(
            obj.contains_key("widget_sandbox"),
            "positive control: the body carries its usual keys: {body}"
        );
        assert!(!obj.contains_key("synthetic"), "no synthetic: {body}");

        let entry = |label: &str, delivery: &str| crate::server::SyntheticEntry {
            label: label.to_string(),
            spec: json!({"source": {"uri": "ui://app/episode"}, "arguments": {}, "delivery": delivery}),
        };
        let replay = crate::server::PreviewConfig {
            synthetic: vec![
                entry("long title", "result"),
                entry("malformed", "malformed"),
            ],
            ..Default::default()
        };
        let body = serde_json::to_value(config_response(&replay)).unwrap();
        assert_eq!(
            body["synthetic"],
            json!([
                {"label": "long title", "spec": {"source": {"uri": "ui://app/episode"}, "arguments": {}, "delivery": "result"}},
                {"label": "malformed", "spec": {"source": {"uri": "ui://app/episode"}, "arguments": {}, "delivery": "malformed"}}
            ]),
            "{body}"
        );
    }

    #[test]
    fn config_reports_widget_sandbox() {
        let sandboxed = crate::server::PreviewConfig::default();
        let body = serde_json::to_value(config_response(&sandboxed)).unwrap();
        assert_eq!(body["widget_sandbox"], json!(true));

        let legacy = crate::server::PreviewConfig {
            widget_sandbox: false,
            ..Default::default()
        };
        let body = serde_json::to_value(config_response(&legacy)).unwrap();
        assert_eq!(body["widget_sandbox"], json!(false));
        assert_eq!(
            body["mode"],
            json!("standard"),
            "positive control: the rest of the body is still there"
        );
    }

    #[test]
    fn enrich_chatgpt_meta_map_derives_from_nested_ui_resource_uri() {
        let mut map = serde_json::Map::new();
        map.insert(
            "ui".to_string(),
            json!({ "resourceUri": "ui://app/widget1" }),
        );

        enrich_chatgpt_meta_map(&mut map);

        assert_eq!(
            map.get("openai/outputTemplate").and_then(Value::as_str),
            Some("ui://app/widget1")
        );
        assert_eq!(
            map.get("openai/widgetAccessible").and_then(Value::as_bool),
            Some(true)
        );
        assert!(map.contains_key("openai/toolInvocation/invoking"));
        assert!(map.contains_key("openai/toolInvocation/invoked"));
    }

    #[test]
    fn enrich_chatgpt_meta_map_uses_flat_legacy_key() {
        let mut map = serde_json::Map::new();
        map.insert(
            "ui/resourceUri".to_string(),
            Value::String("ui://app/legacy".to_string()),
        );

        enrich_chatgpt_meta_map(&mut map);

        assert_eq!(
            map.get("openai/outputTemplate").and_then(Value::as_str),
            Some("ui://app/legacy")
        );
    }

    #[test]
    fn enrich_chatgpt_meta_map_preserves_server_provided_keys() {
        let mut map = serde_json::Map::new();
        map.insert("ui".to_string(), json!({ "resourceUri": "ui://app/x" }));
        map.insert(
            "openai/outputTemplate".to_string(),
            Value::String("ui://app/server-set".to_string()),
        );

        enrich_chatgpt_meta_map(&mut map);

        assert_eq!(
            map.get("openai/outputTemplate").and_then(Value::as_str),
            Some("ui://app/server-set"),
            "server value must not be overwritten"
        );
    }

    #[test]
    fn enrich_chatgpt_meta_map_no_op_without_resource_uri() {
        let mut map = serde_json::Map::new();
        map.insert("other".to_string(), Value::String("x".to_string()));

        enrich_chatgpt_meta_map(&mut map);

        assert!(!map.contains_key("openai/outputTemplate"));
        assert!(!map.contains_key("openai/widgetAccessible"));
    }

    #[test]
    fn chatgpt_report_reads_the_html_item_meta() {
        let contents: Vec<crate::proxy::ResourceContentItem> = serde_json::from_value(json!([
            {"uri": "ui://w", "mimeType": "application/json", "text": "{}"},
            {
                "uri": "ui://w",
                "mimeType": "text/html;profile=mcp-app",
                "text": "<p>hi</p>",
                "_meta": {
                    "openai/widgetDomain": "https://app.example.com",
                    "openai/widgetCSP": {"connect_domains": [], "resource_domains": []}
                }
            }
        ]))
        .unwrap();
        let report = chatgpt_report_for(&contents, "https://app.example.com/mcp");
        let checks = report["checks"].as_array().unwrap();
        assert!(checks.iter().all(|c| c["pass"] == true), "{report}");
        assert!(report["widgetOrigin"]
            .as_str()
            .unwrap()
            .ends_with(".web-sandbox.oaiusercontent.com"));
    }

    #[test]
    fn chatgpt_report_fails_when_contents_lack_the_keys() {
        let contents: Vec<crate::proxy::ResourceContentItem> = serde_json::from_value(json!([
            {"uri": "ui://w", "mimeType": "text/html", "text": "<p>hi</p>"}
        ]))
        .unwrap();
        let report = chatgpt_report_for(&contents, "http://localhost:3000");
        let checks = report["checks"].as_array().unwrap();
        assert!(checks.iter().all(|c| c["pass"] == false), "{report}");
    }

    #[test]
    fn widget_error_html_includes_path_and_error() {
        let path = std::path::Path::new("/widgets/foo.html");
        let html = widget_error_html("foo", path, "missing file");
        assert!(html.contains("foo"));
        assert!(html.contains("/widgets/foo.html"));
        assert!(html.contains("missing file"));
        assert!(html.contains("Widget Load Error"));
    }

    #[test]
    fn widget_error_html_escapes_what_the_client_sent() {
        let name = "<img src=x onerror=alert(1)>";
        let html = widget_error_html(name, std::path::Path::new(name), name);
        assert!(!html.contains("<img"));
        assert_eq!(html.matches("&lt;img").count(), 3);
    }
}
