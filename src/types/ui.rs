// UI resources for MCP Apps Extension (SEP-1865)
//
// This module implements support for interactive user interfaces in MCP.
// UI resources are pre-declared templates that can be associated with tools
// to provide rich, interactive experiences in MCP hosts.

#[cfg(feature = "schema-generation")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// UI Resource declaration
///
/// UI resources are pre-declared interface templates that can be rendered by MCP hosts.
/// They use the `ui://` URI scheme and are typically associated with tools via metadata.
///
/// # Example
///
/// ```rust
/// use pmcp::types::ui::UIResource;
///
/// let resource = UIResource {
///     uri: "ui://settings/form".to_string(),
///     name: "Settings Form".to_string(),
///     description: Some("Configure application settings".to_string()),
///     mime_type: "text/html;profile=mcp-app".to_string(),
/// };
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema-generation", derive(JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UIResource {
    /// URI with `ui://` scheme
    ///
    /// Must start with "ui://" followed by a path-like identifier.
    /// Example: <ui://charts/bar-chart>
    pub uri: String,

    /// Human-readable name for the UI resource
    pub name: String,

    /// Optional description of what this UI resource provides
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// MIME type of the UI resource
    ///
    /// Standard: `"text/html;profile=mcp-app"` (recommended for all hosts)
    /// Legacy: `"text/html+mcp"` (still accepted by some hosts)
    pub mime_type: String,
}

impl UIResource {
    /// Create a new UI resource
    pub fn new(uri: impl Into<String>, name: impl Into<String>, mime_type: UIMimeType) -> Self {
        Self {
            uri: uri.into(),
            name: name.into(),
            description: None,
            mime_type: mime_type.as_str().to_string(),
        }
    }

    /// Create a new HTML UI resource with the standard MCP Apps MIME type
    /// (`text/html;profile=mcp-app`).
    ///
    /// This is the recommended constructor for widget resources that work
    /// across Claude Desktop, `ChatGPT`, and other MCP hosts.
    ///
    /// # Example
    ///
    /// ```rust
    /// use pmcp::types::ui::UIResource;
    ///
    /// let resource = UIResource::html_mcp_app(
    ///     "ui://settings/form",
    ///     "Settings Form",
    /// );
    /// assert_eq!(resource.mime_type, "text/html;profile=mcp-app");
    /// ```
    pub fn html_mcp_app(uri: impl Into<String>, name: impl Into<String>) -> Self {
        Self::new(uri, name, UIMimeType::HtmlMcpApp)
    }

    /// Create a new HTML UI resource with legacy MCP mime type (`text/html+mcp`).
    ///
    /// **Deprecated:** Prefer [`html_mcp_app()`](Self::html_mcp_app) which uses
    /// `text/html;profile=mcp-app` — the standard MIME type recognized by
    /// Claude Desktop and other MCP hosts.
    ///
    /// # Example
    ///
    /// ```rust
    /// #[allow(deprecated)]
    /// let resource = pmcp::types::ui::UIResource::html_mcp(
    ///     "ui://settings/form",
    ///     "Settings Form",
    /// );
    /// ```
    #[deprecated(
        since = "1.16.1",
        note = "Use html_mcp_app() which produces text/html;profile=mcp-app recognized by Claude Desktop"
    )]
    pub fn html_mcp(uri: impl Into<String>, name: impl Into<String>) -> Self {
        Self::new(uri, name, UIMimeType::HtmlMcp)
    }

    /// Create a new HTML UI resource with `ChatGPT` Skybridge mime type.
    ///
    /// # Example
    ///
    /// ```rust
    /// use pmcp::types::ui::UIResource;
    ///
    /// let resource = UIResource::html_skybridge(
    ///     "ui://chess/board",
    ///     "Chess Board",
    /// );
    /// ```
    pub fn html_skybridge(uri: impl Into<String>, name: impl Into<String>) -> Self {
        Self::new(uri, name, UIMimeType::HtmlSkybridge)
    }

    /// Set the description
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Validate that the URI starts with "ui://"
    pub fn validate_uri(&self) -> crate::Result<()> {
        if !self.uri.starts_with("ui://") {
            return Err(crate::Error::validation(format!(
                "UI resource URI must start with 'ui://', got: {}",
                self.uri
            )));
        }
        Ok(())
    }
}

/// Supported MIME types for UI resources
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UIMimeType {
    /// HTML with MCP postMessage support (`text/html+mcp`)
    ///
    /// The UI is rendered in a sandboxed iframe and communicates with the host
    /// via MCP JSON-RPC over postMessage. Used by standard MCP Apps (SEP-1865).
    HtmlMcp,

    /// HTML with `ChatGPT` Skybridge support (`text/html+skybridge`)
    ///
    /// `ChatGPT` injects the `window.openai` API for widget communication.
    /// Used exclusively by `ChatGPT` Apps (`OpenAI` Apps SDK).
    HtmlSkybridge,

    /// HTML with MCP App profile (`text/html;profile=mcp-app`)
    ///
    /// The standard MIME type for MCP Apps widgets, recognized by
    /// Claude Desktop, `ChatGPT`, and other MCP hosts.
    HtmlMcpApp,
    // Future MIME types (commented out for Phase 1):
    // /// WebAssembly with MCP support (`application/wasm+mcp`)
    // WasmMcp,
    //
    // /// Remote DOM with MCP support (`application/x-remote-dom+mcp`)
    // RemoteDomMcp,
}

impl UIMimeType {
    /// Get the MIME type string
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::HtmlMcp => "text/html+mcp",
            Self::HtmlSkybridge => "text/html+skybridge",
            Self::HtmlMcpApp => "text/html;profile=mcp-app",
        }
    }

    /// Check if this is a `ChatGPT` Apps MIME type
    pub fn is_chatgpt(&self) -> bool {
        matches!(self, Self::HtmlSkybridge | Self::HtmlMcpApp)
    }

    /// Check if this is a standard MCP Apps MIME type
    pub fn is_mcp_apps(&self) -> bool {
        matches!(self, Self::HtmlMcp | Self::HtmlMcpApp)
    }
}

impl std::fmt::Display for UIMimeType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for UIMimeType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "text/html+mcp" => Ok(Self::HtmlMcp),
            "text/html+skybridge" => Ok(Self::HtmlSkybridge),
            "text/html;profile=mcp-app" => Ok(Self::HtmlMcpApp),
            _ => Err(format!("Unknown UI MIME type: {}", s)),
        }
    }
}

/// UI Resource contents for delivery to the host
///
/// This represents the actual content of a UI resource that can be rendered.
/// For HTML resources, the content is provided in the `text` field.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema-generation", derive(JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UIResourceContents {
    /// The resource URI
    pub uri: String,

    /// MIME type of the content
    pub mime_type: String,

    /// Text content (for text/html+mcp)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,

    /// Binary content as base64 (for future WASM support)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,

    /// Optional metadata for resource content (e.g., widget description, CSP, domain)
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Map<String, serde_json::Value>>,
}

impl UIResourceContents {
    /// Create new HTML contents with the standard MCP Apps MIME type
    /// (`text/html;profile=mcp-app`).
    ///
    /// This is the correct MIME type for widgets rendered by Claude Desktop,
    /// `ChatGPT`, and other MCP hosts that support the ext-apps protocol.
    pub fn html(uri: impl Into<String>, html: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            mime_type: UIMimeType::HtmlMcpApp.as_str().to_string(),
            text: Some(html.into()),
            blob: None,
            meta: None,
        }
    }
}

/// Tool metadata for UI resource association
///
/// This extends the tool's `_meta` field to reference a UI resource.
/// Uses nested `_meta.ui.resourceUri` format (MCP Apps standard).
///
/// Backward compatible: `from_metadata()` reads both nested `"ui"` object
/// and legacy flat `"ui/resourceUri"` key for reading old-format metadata.
///
/// # Example
///
/// ```rust
/// use pmcp::types::ui::ToolUIMetadata;
/// use std::collections::HashMap;
/// use serde_json::Value;
///
/// // Nested format (preferred)
/// let mut meta = HashMap::new();
/// meta.insert("ui".to_string(), serde_json::json!({"resourceUri": "ui://settings/form"}));
///
/// let ui_meta = ToolUIMetadata::from_metadata(&meta);
/// assert_eq!(ui_meta.ui_resource_uri, Some("ui://settings/form".to_string()));
///
/// // Legacy flat format also works
/// let mut legacy = HashMap::new();
/// legacy.insert("ui/resourceUri".to_string(), Value::String("ui://settings/form".to_string()));
///
/// let ui_meta = ToolUIMetadata::from_metadata(&legacy);
/// assert_eq!(ui_meta.ui_resource_uri, Some("ui://settings/form".to_string()));
/// ```
#[derive(Debug, Clone, Default)]
pub struct ToolUIMetadata {
    /// UI resource URI (from `_meta.ui.resourceUri` or legacy `_meta["ui/resourceUri"]`)
    pub ui_resource_uri: Option<String>,

    /// Additional metadata fields
    pub additional: HashMap<String, serde_json::Value>,
}

/// Recursively merge `overlay` into `base` in place.
///
/// - If both `base[key]` and the overlay value are JSON objects, they are
///   merged recursively (deep merge).
/// - Arrays and all other leaf values are **replaced** entirely by the
///   overlay (last-in wins). A `tracing::debug!` message is emitted when
///   an existing non-object key is overwritten.
/// - New keys from `overlay` are inserted directly.
///
/// # Example
///
/// ```rust
/// use serde_json::json;
///
/// let mut base = serde_json::Map::new();
/// base.insert("ui".into(), json!({"resourceUri": "ui://x"}));
///
/// let mut overlay = serde_json::Map::new();
/// overlay.insert("ui".into(), json!({"prefersBorder": true}));
///
/// pmcp::types::ui::deep_merge(&mut base, overlay);
///
/// assert_eq!(base["ui"]["resourceUri"], "ui://x");
/// assert_eq!(base["ui"]["prefersBorder"], true);
/// ```
pub fn deep_merge(
    base: &mut serde_json::Map<String, serde_json::Value>,
    overlay: serde_json::Map<String, serde_json::Value>,
) {
    for (key, overlay_value) in overlay {
        match base.get_mut(&key) {
            Some(base_value) if base_value.is_object() && overlay_value.is_object() => {
                // Both are objects: recurse
                let base_obj = base_value.as_object_mut().expect("checked is_object");
                if let serde_json::Value::Object(overlay_obj) = overlay_value {
                    deep_merge(base_obj, overlay_obj);
                }
            },
            Some(_existing) => {
                // Leaf collision: last-in wins
                tracing::debug!(key = %key, "deep_merge: overwriting existing _meta key");
                base.insert(key, overlay_value);
            },
            None => {
                // New key: just insert
                base.insert(key, overlay_value);
            },
        }
    }
}

/// The 4 descriptor keys `ChatGPT` expects on `_meta`.
///
/// For tools/list, resources/list, and resources/read. Everything else a
/// [`WidgetMeta`](crate::types::mcp_apps::WidgetMeta) can carry is filtered out
/// of the SDK-propagated resource `_meta`, except the widget domain and CSP,
/// which go on `resources/read` contents (see
/// [`CHATGPT_RESOURCE_CONTENTS_KEYS`], which also records why the others are
/// excluded).
pub const CHATGPT_DESCRIPTOR_KEYS: &[&str] = &[
    "openai/outputTemplate",
    "openai/toolInvocation/invoking",
    "openai/toolInvocation/invoked",
    "openai/widgetAccessible",
];

/// Filter a meta map to only the `ChatGPT` descriptor keys.
///
/// Returns a new map containing only the 4 keys `ChatGPT` expects.
/// Used by `ChatGptAdapter::transform`.
pub fn filter_to_descriptor_keys(
    meta: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    filter_meta_by_keys(meta, CHATGPT_DESCRIPTOR_KEYS)
}

/// The entries of `meta` whose key is in `keys`.
fn filter_meta_by_keys(
    meta: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> serde_json::Map<String, serde_json::Value> {
    meta.iter()
        .filter(|(k, _)| keys.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `ChatGPT` widget keys that belong on `resources/read` **contents** only.
///
/// `OpenAI`'s plugin reference (read 2026-12-07) gives "Resource contents" as
/// the placement of the widget domain (`_meta.ui.domain`, alias
/// `_meta["openai/widgetDomain"]`, "Required when submitting a plugin with UI")
/// and of the widget CSP (`_meta.ui.csp`, legacy alias
/// `_meta["openai/widgetCSP"]`). Neither belongs on the tool descriptor or on a
/// `resources/list` entry, so this list is kept apart from
/// [`CHATGPT_DESCRIPTOR_KEYS`] and is consulted only where resource contents
/// are produced: the `resources/read` merge in the server and
/// `ChatGptAdapter::transform`.
///
/// Only the `openai/*` aliases are listed. The nested `ui.domain` is not
/// propagated because its format is host-specific (Claude's differs) and a
/// resource body is served to every host alike.
///
/// History: pmcp 1.16.0 (2026-03-08, commit `d7743149d`) narrowed resource
/// `_meta` to [`CHATGPT_DESCRIPTOR_KEYS`] after "display keys"
/// (`openai/widgetCSP`, `openai/widgetPrefersBorder`,
/// `openai/widgetDescription`, and with them `openai/widgetDomain`) were seen
/// to break `ChatGPT`'s Templates section. The commit does not record which key
/// or which method was at fault, and the finding has not been re-tested.
/// `openai/widgetPrefersBorder` and `openai/widgetDescription` stay excluded.
///
/// **To restore the pre-2026-12 exclusion, make this list empty** (`&[]`).
/// Every propagation path reads it, so that one edit is a full revert.
pub const CHATGPT_RESOURCE_CONTENTS_KEYS: &[&str] = &["openai/widgetDomain", "openai/widgetCSP"];

/// Why a widget domain is not the bare `https` origin `OpenAI` requires.
///
/// `OpenAI`'s plugin reference asks for the app's own domain as an `https://`
/// origin, such as `https://app.example.com`: no path, query or fragment, and
/// not the sandbox origin `ChatGPT` generates for the widget. Returns `None`
/// for a value of that shape, or a short description of the problem.
///
/// ```rust
/// use pmcp::types::ui::widget_domain_problem;
///
/// assert_eq!(widget_domain_problem("https://app.example.com"), None);
/// assert!(widget_domain_problem("app.example.com").is_some());
/// assert!(widget_domain_problem("https://app.example.com/mcp").is_some());
/// ```
pub fn widget_domain_problem(domain: &str) -> Option<&'static str> {
    // The URL parser strips surrounding whitespace and inner tabs/newlines,
    // but the value is served verbatim, so refuse them before parsing.
    if domain.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("contains whitespace or control characters");
    }
    let Ok(url) = url::Url::parse(domain) else {
        return Some("is not a URL");
    };
    if url.scheme() != "https" {
        return Some("is not an https:// origin");
    }
    let Some(host) = url.host_str() else {
        return Some("has no host");
    };
    let has_extra = !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || domain.ends_with('/')
        || url.query().is_some()
        || url.fragment().is_some();
    if has_extra {
        return Some("has a path, query, fragment or credentials; use the bare origin");
    }
    if host == "web-sandbox.oaiusercontent.com" || host.ends_with(".web-sandbox.oaiusercontent.com")
    {
        return Some("is ChatGPT's generated sandbox origin, not the app's own domain");
    }
    None
}

/// Filter a meta map to the `ChatGPT` keys that go on resource contents only.
///
/// Returns the entries of `meta` named in [`CHATGPT_RESOURCE_CONTENTS_KEYS`],
/// skipping JSON `null` values. The result is empty when `meta` sets neither a
/// widget domain nor a widget CSP.
pub fn filter_to_resource_contents_keys(
    meta: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut filtered = filter_meta_by_keys(meta, CHATGPT_RESOURCE_CONTENTS_KEYS);
    filtered.retain(|_, v| !v.is_null());
    filtered
}

/// Filter a meta map to keys matching a given prefix.
///
/// Used to extract subsets of `_meta` for different protocol contexts:
/// - `"openai/toolInvocation/"` for tools/call response keys
pub fn filter_meta_by_prefix(
    meta: &serde_json::Map<String, serde_json::Value>,
    prefix: &str,
) -> serde_json::Map<String, serde_json::Value> {
    meta.iter()
        .filter(|(k, _)| k.starts_with(prefix))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Emit the standard MCP Apps resource URI key into the nested `ui` object.
///
/// Inserts `resourceUri` into `ui_obj` only. The companion flat key
/// (`ui/resourceUri`) is emitted by `insert_legacy_resource_uri_key`, which
/// callers should invoke on the top-level `_meta` map immediately after.
///
/// Host-specific keys (e.g., `openai/outputTemplate` for `ChatGPT`) are added
/// by the host-layer enrichment pipeline at server build time.
pub fn emit_resource_uri_keys(ui_obj: &mut serde_json::Map<String, serde_json::Value>, uri: &str) {
    let uri_val = serde_json::Value::String(uri.to_string());
    ui_obj.insert("resourceUri".to_string(), uri_val);
}

/// Legacy flat `_meta` key for the UI resource URI.
///
/// Hosts like Claude Desktop read `_meta["ui/resourceUri"]` in addition to the
/// nested `_meta.ui.resourceUri` path. Both formats should be emitted.
pub(crate) const META_KEY_UI_RESOURCE_URI: &str = "ui/resourceUri";

/// Insert legacy flat `ui/resourceUri` key into a top-level `_meta` map.
///
/// Hosts like Claude Desktop and `ChatGPT` read this flat key to identify
/// MCP App tools. Called by both `ToolUIMetadata::build_meta_map` and
/// `WidgetMeta::to_meta_map` to keep the logic in one place.
pub(crate) fn insert_legacy_resource_uri_key(
    meta: &mut serde_json::Map<String, serde_json::Value>,
    uri: &str,
) {
    meta.insert(
        META_KEY_UI_RESOURCE_URI.to_string(),
        serde_json::Value::String(uri.to_string()),
    );
}

/// Build `_meta` from an optional UI resource URI.
///
/// Returns `None` when no URI is provided, avoiding unnecessary allocation.
/// Used by `TypedTool`, `TypedSyncTool`, `TypedToolWithOutput`, and
/// `WasmTypedTool` to keep the metadata construction logic in one place.
pub(crate) fn build_ui_meta(
    ui_resource_uri: Option<&str>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let uri = ui_resource_uri?;
    Some(ToolUIMetadata::build_meta_map(uri))
}

/// Build a typed tool's `_meta` from its UI resource URI and any widget
/// metadata set with `with_widget_meta`.
///
/// The widget map is deep-merged over the URI keys, so `ui.resourceUri` and
/// widget fields such as `ui.prefersBorder` coexist. Returns `None` when
/// neither is set.
// Only server-side callers (typed tools, the widget indexes), none on wasm32.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn build_tool_ui_meta(
    ui_resource_uri: Option<&str>,
    widget_meta: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let mut meta = build_ui_meta(ui_resource_uri);
    if let Some(widget) = widget_meta {
        deep_merge(
            meta.get_or_insert_with(serde_json::Map::new),
            widget.clone(),
        );
    }
    meta
}

/// The widget URI a tool's `_meta` names in the standard `ui.resourceUri`.
// Only server-side callers (typed tools, the widget indexes), none on wasm32.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn ui_resource_uri(meta: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    meta.get("ui")?.get("resourceUri")?.as_str()
}

impl ToolUIMetadata {
    /// Create new tool UI metadata
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the UI resource URI
    pub fn with_ui_resource(mut self, uri: impl Into<String>) -> Self {
        self.ui_resource_uri = Some(uri.into());
        self
    }

    /// Build a `serde_json::Map` with the standard UI resource `_meta` keys.
    ///
    /// Produces two top-level keys for host compatibility:
    ///
    /// - `"ui": { "resourceUri": "<uri>" }` -- MCP standard nested format
    ///
    /// Host-specific keys (e.g., `openai/outputTemplate`) are added by the
    /// host-layer enrichment pipeline, not by this function.
    ///
    /// Used by `ToolInfo::with_ui()`, `TypedTool::metadata()`, and
    /// `ToolUIMetadata::to_metadata()` to ensure consistent `_meta` format.
    pub fn build_meta_map(uri: &str) -> serde_json::Map<String, serde_json::Value> {
        let mut meta = serde_json::Map::with_capacity(2);
        let mut ui_obj = serde_json::Map::with_capacity(1);
        emit_resource_uri_keys(&mut ui_obj, uri);
        meta.insert("ui".to_string(), serde_json::Value::Object(ui_obj));
        insert_legacy_resource_uri_key(&mut meta, uri);
        meta
    }

    /// Extract from a metadata `HashMap`
    ///
    /// Reads from nested `"ui"` object first, falling back to legacy flat
    /// `"ui/resourceUri"` key for backward compatibility.
    pub fn from_metadata(metadata: &HashMap<String, serde_json::Value>) -> Self {
        // Try nested format first: {"ui": {"resourceUri": "..."}}
        let ui_resource_uri = metadata
            .get("ui")
            .and_then(|v| v.get("resourceUri"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            // Fall back to legacy flat format: {"ui/resourceUri": "..."}
            .or_else(|| {
                metadata
                    .get(META_KEY_UI_RESOURCE_URI)
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });

        let additional = metadata
            .iter()
            .filter(|(k, _)| {
                !matches!(
                    k.as_str(),
                    "ui" | META_KEY_UI_RESOURCE_URI | "openai/outputTemplate"
                )
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        Self {
            ui_resource_uri,
            additional,
        }
    }

    /// Convert to metadata `HashMap`
    ///
    /// Emits standard nested `"ui"` format only. Host-specific keys are added
    /// by the host-layer enrichment pipeline.
    pub fn to_metadata(&self) -> HashMap<String, serde_json::Value> {
        let mut map = self.additional.clone();
        if let Some(uri) = &self.ui_resource_uri {
            let meta = Self::build_meta_map(uri);
            map.extend(meta);
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_ui_resource_creation() {
        let resource = UIResource::new("ui://test/resource", "Test Resource", UIMimeType::HtmlMcp);

        assert_eq!(resource.uri, "ui://test/resource");
        assert_eq!(resource.name, "Test Resource");
        assert_eq!(resource.mime_type, "text/html+mcp");
        assert_eq!(resource.description, None);
    }

    #[test]
    fn test_ui_resource_with_description() {
        let resource = UIResource::new("ui://test/resource", "Test", UIMimeType::HtmlMcp)
            .with_description("A test resource");

        assert_eq!(resource.description, Some("A test resource".to_string()));
    }

    #[test]
    fn test_ui_resource_validation() {
        let valid = UIResource::new("ui://valid", "Valid", UIMimeType::HtmlMcp);
        assert!(valid.validate_uri().is_ok());

        let invalid = UIResource {
            uri: "http://invalid".to_string(),
            name: "Invalid".to_string(),
            description: None,
            mime_type: "text/html+mcp".to_string(),
        };
        assert!(invalid.validate_uri().is_err());
    }

    #[test]
    fn test_mime_type_conversions() {
        use std::str::FromStr;

        assert_eq!(UIMimeType::HtmlMcp.as_str(), "text/html+mcp");
        assert_eq!(UIMimeType::HtmlSkybridge.as_str(), "text/html+skybridge");
        assert_eq!(UIMimeType::HtmlMcpApp.as_str(), "text/html;profile=mcp-app");
        assert_eq!(
            UIMimeType::from_str("text/html+mcp"),
            Ok(UIMimeType::HtmlMcp)
        );
        assert_eq!(
            UIMimeType::from_str("text/html+skybridge"),
            Ok(UIMimeType::HtmlSkybridge)
        );
        assert_eq!(
            UIMimeType::from_str("text/html;profile=mcp-app"),
            Ok(UIMimeType::HtmlMcpApp)
        );
        assert!(UIMimeType::from_str("invalid").is_err());
    }

    #[test]
    fn test_mime_type_platform_checks() {
        assert!(UIMimeType::HtmlSkybridge.is_chatgpt());
        assert!(!UIMimeType::HtmlSkybridge.is_mcp_apps());
        assert!(UIMimeType::HtmlMcp.is_mcp_apps());
        assert!(!UIMimeType::HtmlMcp.is_chatgpt());
        assert!(UIMimeType::HtmlMcpApp.is_chatgpt());
        assert!(UIMimeType::HtmlMcpApp.is_mcp_apps());
    }

    #[test]
    fn test_ui_resource_contents_html() {
        let contents = UIResourceContents::html("ui://test", "<html>test</html>");

        assert_eq!(contents.uri, "ui://test");
        assert_eq!(contents.mime_type, "text/html;profile=mcp-app");
        assert_eq!(contents.text, Some("<html>test</html>".to_string()));
        assert_eq!(contents.blob, None);
    }

    #[test]
    fn test_tool_ui_metadata_to_nested_format() {
        let meta = ToolUIMetadata::new().with_ui_resource("ui://test");

        assert_eq!(meta.ui_resource_uri, Some("ui://test".to_string()));

        let map = meta.to_metadata();
        // Must emit nested format
        let ui_obj = map.get("ui").expect("must have nested 'ui' key");
        assert_eq!(ui_obj["resourceUri"], "ui://test");
        // Must NOT emit openai/outputTemplate in standard-only mode
        assert!(
            !map.contains_key("openai/outputTemplate"),
            "must NOT emit openai/outputTemplate in standard-only mode"
        );
        // Must emit legacy flat key for host compatibility
        assert_eq!(
            map.get("ui/resourceUri"),
            Some(&serde_json::Value::String("ui://test".to_string())),
            "must emit legacy flat ui/resourceUri key for Claude Desktop/ChatGPT"
        );
    }

    #[test]
    fn test_tool_ui_metadata_from_nested_format() {
        let mut map = HashMap::new();
        map.insert(
            "ui".to_string(),
            serde_json::json!({"resourceUri": "ui://test"}),
        );
        map.insert(
            "custom".to_string(),
            serde_json::Value::String("value".to_string()),
        );

        let meta = ToolUIMetadata::from_metadata(&map);
        assert_eq!(meta.ui_resource_uri, Some("ui://test".to_string()));
        assert_eq!(
            meta.additional.get("custom"),
            Some(&serde_json::Value::String("value".to_string()))
        );
    }

    #[test]
    fn test_deep_merge_disjoint_keys() {
        let mut base = serde_json::Map::new();
        base.insert("a".into(), json!(1));
        let mut overlay = serde_json::Map::new();
        overlay.insert("b".into(), json!(2));
        super::deep_merge(&mut base, overlay);
        assert_eq!(base.get("a"), Some(&json!(1)));
        assert_eq!(base.get("b"), Some(&json!(2)));
    }

    #[test]
    fn test_deep_merge_nested_objects() {
        let mut base = serde_json::Map::new();
        base.insert("ui".into(), json!({"resourceUri": "x"}));
        let mut overlay = serde_json::Map::new();
        overlay.insert("ui".into(), json!({"prefersBorder": true}));
        super::deep_merge(&mut base, overlay);
        let ui = base.get("ui").unwrap();
        assert_eq!(ui["resourceUri"], "x");
        assert_eq!(ui["prefersBorder"], true);
    }

    #[test]
    fn test_deep_merge_leaf_collision_last_in_wins() {
        let mut base = serde_json::Map::new();
        base.insert("key".into(), json!("old"));
        let mut overlay = serde_json::Map::new();
        overlay.insert("key".into(), json!("new"));
        super::deep_merge(&mut base, overlay);
        assert_eq!(base.get("key"), Some(&json!("new")));
    }

    #[test]
    fn test_deep_merge_array_replaced_not_concatenated() {
        let mut base = serde_json::Map::new();
        base.insert("tags".into(), json!(["a", "b"]));
        let mut overlay = serde_json::Map::new();
        overlay.insert("tags".into(), json!(["c"]));
        super::deep_merge(&mut base, overlay);
        assert_eq!(base.get("tags"), Some(&json!(["c"])));
    }

    #[test]
    fn test_deep_merge_empty_overlay() {
        let mut base = serde_json::Map::new();
        base.insert("a".into(), json!(1));
        let overlay = serde_json::Map::new();
        super::deep_merge(&mut base, overlay);
        assert_eq!(base.get("a"), Some(&json!(1)));
        assert_eq!(base.len(), 1);
    }

    #[test]
    fn test_deep_merge_empty_base() {
        let mut base = serde_json::Map::new();
        let mut overlay = serde_json::Map::new();
        overlay.insert("b".into(), json!(2));
        super::deep_merge(&mut base, overlay);
        assert_eq!(base.get("b"), Some(&json!(2)));
    }

    #[test]
    fn test_deep_merge_three_levels_deep() {
        let mut base = serde_json::Map::new();
        base.insert("a".into(), json!({"b": {"c": 1}}));
        let mut overlay = serde_json::Map::new();
        overlay.insert("a".into(), json!({"b": {"d": 2}}));
        super::deep_merge(&mut base, overlay);
        let a = base.get("a").unwrap();
        assert_eq!(a["b"]["c"], 1);
        assert_eq!(a["b"]["d"], 2);
    }

    #[test]
    fn test_build_meta_map_emits_dual_keys() {
        let map = ToolUIMetadata::build_meta_map("ui://chess/board");

        // 1. Nested ui.resourceUri (standard key)
        let ui_obj = map.get("ui").expect("must have nested 'ui' key");
        assert_eq!(ui_obj["resourceUri"], "ui://chess/board");

        // 2. Legacy flat key (required by Claude Desktop and ChatGPT)
        assert_eq!(
            map.get("ui/resourceUri"),
            Some(&serde_json::Value::String("ui://chess/board".to_string())),
            "must emit legacy flat ui/resourceUri key for host compatibility"
        );

        // 3. No OpenAI alias (added by host enrichment, not here)
        assert!(
            !map.contains_key("openai/outputTemplate"),
            "must NOT emit openai/outputTemplate in standard-only mode"
        );

        // Exactly 2 top-level keys: "ui" and "ui/resourceUri"
        assert_eq!(
            map.len(),
            2,
            "build_meta_map must produce exactly 2 keys (ui + ui/resourceUri)"
        );
    }

    #[test]
    fn test_deep_merge_preserves_standard_key() {
        let mut map = ToolUIMetadata::build_meta_map("ui://x");

        // Deep merge with additional ui properties
        let mut overlay = serde_json::Map::new();
        overlay.insert("ui".into(), json!({"prefersBorder": true}));
        super::deep_merge(&mut map, overlay);

        // Legacy flat key preserved after deep merge
        assert_eq!(
            map.get("ui/resourceUri"),
            Some(&serde_json::Value::String("ui://x".to_string())),
            "legacy flat key must survive deep merge"
        );

        // Nested ui.resourceUri still present
        let ui_obj = map.get("ui").unwrap();
        assert_eq!(ui_obj["resourceUri"], "ui://x");

        // New property merged in
        assert_eq!(ui_obj["prefersBorder"], true);
    }

    #[test]
    fn test_emit_resource_uri_keys_standard_only() {
        let mut ui_obj = serde_json::Map::new();
        emit_resource_uri_keys(&mut ui_obj, "ui://test/widget");

        // Only inserts into ui_obj
        assert_eq!(
            ui_obj.get("resourceUri"),
            Some(&serde_json::Value::String("ui://test/widget".to_string()))
        );
    }

    #[test]
    fn test_from_metadata_reads_both_nested_and_legacy() {
        // Nested format
        let mut nested = HashMap::new();
        nested.insert("ui".to_string(), json!({"resourceUri": "ui://a"}));
        let meta = ToolUIMetadata::from_metadata(&nested);
        assert_eq!(meta.ui_resource_uri, Some("ui://a".to_string()));

        // Legacy flat format (backward compat for reading)
        let mut legacy = HashMap::new();
        legacy.insert(
            "ui/resourceUri".to_string(),
            serde_json::Value::String("ui://b".to_string()),
        );
        let meta = ToolUIMetadata::from_metadata(&legacy);
        assert_eq!(meta.ui_resource_uri, Some("ui://b".to_string()));
    }

    #[test]
    fn test_tool_ui_metadata_from_legacy_flat_format() {
        let mut map = HashMap::new();
        map.insert(
            "ui/resourceUri".to_string(),
            serde_json::Value::String("ui://test".to_string()),
        );
        map.insert(
            "custom".to_string(),
            serde_json::Value::String("value".to_string()),
        );

        let meta = ToolUIMetadata::from_metadata(&map);
        assert_eq!(meta.ui_resource_uri, Some("ui://test".to_string()));
        assert_eq!(
            meta.additional.get("custom"),
            Some(&serde_json::Value::String("value".to_string()))
        );
    }

    #[test]
    fn widget_domain_problem_accepts_only_a_bare_https_origin() {
        use super::widget_domain_problem;
        assert_eq!(widget_domain_problem("https://app.example.com"), None);
        assert_eq!(widget_domain_problem("https://app.example.com:8443"), None);
        assert_eq!(widget_domain_problem("HTTPS://App.example.com"), None);
        for bad in [
            "app.example.com",
            "http://app.example.com",
            "https://",
            "https://app.example.com/",
            "https://app.example.com/mcp",
            "https://app.example.com?x=1",
            "https://user:pw@app.example.com",
            "https://mcp-endpoint-0123.web-sandbox.oaiusercontent.com",
            " https://app.example.com",
            "https://app.example.com ",
            "https://app.exa\tmple.com",
        ] {
            assert!(
                widget_domain_problem(bad).is_some(),
                "{bad} must be refused"
            );
        }
    }

    #[test]
    fn build_tool_ui_meta_merges_widget_over_uri() {
        let mut widget = serde_json::Map::new();
        widget.insert("ui".into(), serde_json::json!({"prefersBorder": true}));
        widget.insert(
            "openai/widgetDomain".into(),
            serde_json::json!("https://a.example.com"),
        );
        let meta = super::build_tool_ui_meta(Some("ui://x"), Some(&widget)).unwrap();
        assert_eq!(meta["ui"]["resourceUri"], "ui://x");
        assert_eq!(meta["ui"]["prefersBorder"], true);
        assert_eq!(meta["openai/widgetDomain"], "https://a.example.com");
        assert_eq!(super::build_tool_ui_meta(None, None), None);
        assert_eq!(
            super::build_tool_ui_meta(Some("ui://x"), None),
            super::build_ui_meta(Some("ui://x"))
        );
    }

    #[test]
    fn test_resource_contents_keys_are_disjoint_from_descriptor_keys() {
        // The two lists drive different methods; a key in both would reach
        // resources/list through the descriptor index.
        for key in super::CHATGPT_RESOURCE_CONTENTS_KEYS {
            assert!(
                !super::CHATGPT_DESCRIPTOR_KEYS.contains(key),
                "{key} must not be both a descriptor key and a contents-only key"
            );
        }
    }

    #[test]
    fn test_filter_to_resource_contents_keys_keeps_domain_and_csp_only() {
        let meta = serde_json::json!({
            "ui": { "resourceUri": "ui://a", "domain": "https://a.example" },
            "openai/outputTemplate": "ui://a",
            "openai/widgetDomain": "https://a.example",
            "openai/widgetCSP": { "connect_domains": ["https://api.example"] },
            "openai/widgetPrefersBorder": true,
            "openai/widgetDescription": "A widget"
        });
        let filtered = super::filter_to_resource_contents_keys(meta.as_object().unwrap());

        let mut got: Vec<&str> = filtered.keys().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            ["openai/widgetCSP", "openai/widgetDomain"],
            "exactly the contents-only keys survive"
        );
        assert!(
            !filtered.contains_key("ui"),
            "nested ui.domain is not propagated"
        );
        assert!(!filtered.contains_key("openai/widgetPrefersBorder"));
        assert!(!filtered.contains_key("openai/widgetDescription"));
    }

    #[test]
    fn test_filter_to_resource_contents_keys_empty_when_unset_or_null() {
        let meta = serde_json::json!({
            "ui": { "resourceUri": "ui://a" },
            "openai/outputTemplate": "ui://a",
            "openai/widgetDomain": null
        });
        let filtered = super::filter_to_resource_contents_keys(meta.as_object().unwrap());
        assert!(
            filtered.is_empty(),
            "no domain / CSP set: nothing to propagate"
        );
    }
}
