# Building MCP Apps with PMCP SDK

Guide for MCP server developers building interactive widget UIs.

## Architecture Overview

Building an MCP App involves two parts:

1. **Server side (Rust, PMCP SDK)** — registers tools with UI metadata, serves widget HTML as resources, returns `structuredContent` from tool calls
2. **Widget side (JS/TS, ext-apps SDK)** — the interactive UI that runs in the host's iframe, communicates with the host via the `App` class

```
┌─────────────────────────────────────────────────────┐
│  Host (Claude Desktop, ChatGPT, VS Code, etc.)      │
│                                                      │
│  tools/list ─── _meta.ui.resourceUri ──► knows which │
│                                          tool has UI │
│  tools/call ─── structuredContent ─────► data for UI │
│  resources/read ── HTML ───────────────► widget code │
│                                                      │
│  ┌────────────────────────────────────────────────┐  │
│  │  Widget iframe                                  │  │
│  │  @modelcontextprotocol/ext-apps (App class)     │  │
│  │  ← hostContext (theme, toolInput, toolOutput) → │  │
│  │  ← app.callServerTool() → tools/call            │  │
│  └────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────┘
```

## Server Side (Rust)

### 1. Enable ChatGPT host layer

Register the ChatGPT host layer so the server enriches `_meta` with `openai/*` descriptor keys. This is required for ChatGPT and harmless for other hosts:

```rust
use pmcp::types::mcp_apps::HostType;

Server::builder()
    .name("my-server")
    .version("1.0.0")
    .with_host_layer(HostType::ChatGpt)  // adds openai/* keys to _meta
    // ... tools, resources, etc.
    .build()
```

Without this, `tools/list` and `resources/read` will be missing `openai/outputTemplate`, `openai/widgetAccessible`, and `openai/toolInvocation/*` keys that ChatGPT requires.

### 2. Register tools with UI metadata

Associate a tool with its widget using `ToolInfo::with_ui()`:

```rust
use pmcp::types::protocol::ToolInfo;
use serde_json::json;

let tool = ToolInfo::with_ui(
    "search_images",
    Some("Search for images by class name".to_string()),
    json!({
        "type": "object",
        "properties": {
            "class_name": { "type": "string" }
        },
        "required": ["class_name"]
    }),
    "ui://my-app/explorer.html",  // points to the widget resource
);
```

This produces `_meta: { "ui": { "resourceUri": "ui://my-app/explorer.html" } }` in the `tools/list` response, which tells hosts like Claude Desktop and ChatGPT that this tool has a widget.

For ChatGPT-specific metadata (e.g., border preference, invoking messages), use `WidgetMeta`:

```rust
use pmcp::types::mcp_apps::WidgetMeta;

let tool = ToolInfo::with_ui("my_tool", None, schema, "ui://my-app/widget.html")
    .with_widget_meta(WidgetMeta::new().prefers_border(true));
```

### 3. Return structuredContent from tool calls

Return data alongside text content so the widget can render it:

```rust
use pmcp::types::protocol::{CallToolResult, Content};
use serde_json::json;

let result = CallToolResult::new(vec![
    Content::text("Found 42 images of dogs"),
])
.with_structured_content(json!({
    "columns": [
        { "name": "image_id", "data_type": "varchar" },
        { "name": "thumbnail_url", "data_type": "varchar" }
    ],
    "rows": [
        { "image_id": "abc123", "thumbnail_url": "https://..." }
    ]
}));
```

- `content` — text for the AI model to understand
- `structuredContent` — data for the widget to render (also visible to the model)

### 4. Register the widget HTML as a resource

Use `UIResource` and `UIResourceContents` to register with the correct MIME type:

```rust
use pmcp::types::ui::{UIResource, UIResourceContents};

// Create the resource declaration (for resources/list)
let resource = UIResource::html_mcp_app(
    "ui://my-app/explorer.html",
    "Image Explorer",
);

// Create the resource content (for resources/read)
let contents = UIResourceContents::html(
    "ui://my-app/explorer.html",
    &html_content,  // your widget HTML string
);
// contents.mime_type = "text/html;profile=mcp-app"

// Register with ResourceCollection
resources.add_ui_resource(resource, contents);
```

Both `UIResource::html_mcp_app()` and `UIResourceContents::html()` produce `mimeType: "text/html;profile=mcp-app"` — the standard MIME type recognized by Claude Desktop, ChatGPT, and other MCP hosts.

> **Important:** Do not use the legacy `UIResource::html_mcp()` constructor — it produces `text/html+mcp` which is not recognized by Claude Desktop.

<a id="csp-external-resources"></a>
### 5. Declare CSP for external domains

If your widget loads external resources (images, API calls, fonts), you **must** declare them in `_meta.ui.csp` on the resource contents. Without this, hosts like Claude.ai block all external domains via Content-Security-Policy.

```rust
use pmcp::types::mcp_apps::{WidgetCSP, WidgetMeta};

let csp = WidgetCSP::new()
    .resources("https://*.staticflickr.com")  // img-src: images, scripts, fonts
    .connect("https://*.staticflickr.com");   // connect-src: fetch/XHR

let meta = WidgetMeta::new()
    .resource_uri("ui://my-app/explorer.html")
    .prefers_border(true)
    .csp(csp);
```

This produces `_meta.ui.csp` with `connectDomains` and `resourceDomains` arrays on the `resources/read` response, which the host merges into its iframe CSP.

> **Important:** CSP metadata goes on the **resource contents** (returned by `resources/read`), not just the resource listing. See the [ext-apps CSP spec](https://apps.extensions.modelcontextprotocol.io/api/documents/csp-and-cors.html) for details.

### 6. Add outputSchema (optional but recommended)

`outputSchema` tells the host the shape of `structuredContent`, enabling validation:

```rust
let tool = ToolInfo::with_ui("search_images", None, input_schema, "ui://my-app/explorer.html")
    .with_output_schema(json!({
        "type": "object",
        "properties": {
            "columns": { "type": "array" },
            "rows": { "type": "array" }
        }
    }));
```

<a id="chatgpt-widget-domain"></a>
### 7. Widget domain for a published ChatGPT plugin

OpenAI's plugin reference ("Component resource `_meta` fields", read 2026-12-07) lists the widget domain as **required when submitting a plugin with UI**, and places it, together with the widget CSP, on the **resource contents** returned by `resources/read`:

| What | Key | Legacy alias |
|------|-----|--------------|
| Widget domain (an `https` origin) | `_meta.ui.domain` | `_meta["openai/widgetDomain"]` |
| Widget CSP | `_meta.ui.csp` | `_meta["openai/widgetCSP"]` |

Set them with `WidgetMeta::domain(..)` and `WidgetMeta::csp(..)`:

```rust
use pmcp::types::mcp_apps::{WidgetCSP, WidgetMeta};

let widget = WidgetMeta::new()
    .domain("https://widgets.example.com")              // an https origin
    .csp(WidgetCSP::new().connect("https://api.example.com"));
```

The SDK then puts `openai/widgetDomain` and `openai/widgetCSP` on the `resources/read` contents of the widget, on either of these paths:

- **Server:** the tool carries the metadata, through `TypedTool::with_ui(..).with_widget_meta(widget)` (also on `TypedSyncTool` and `TypedToolWithOutput`) or `ToolInfo::with_ui(..).with_widget_meta(widget)`. The keys are merged into the contents of that tool's `ui://` resource, with or without `.with_host_layer(HostType::ChatGpt)`, and taken off the tool's `tools/list` entry (the nested `ui.domain` / `ui.csp` written by `WidgetMeta` stay there, as before). A value your own `ResourceHandler::read` already set is kept.
- **Adapter:** `ChatGptAdapter::new().with_widget_meta(widget)`; `transform(..)` returns the keys in its metadata, which you attach to the `Content::Resource` you return.

What this does not do:

- Nothing is added to `resources/list` entries. A server that sets no domain and no CSP serves exactly what it served before.
- The domain must be the app's own `https://` origin with no path, not the `web-sandbox.oaiusercontent.com` origin ChatGPT generates. `WidgetMeta::domain` logs a warning otherwise (`pmcp::types::ui::widget_domain_problem`).
- Only the `openai/*` aliases are propagated. `_meta.ui.domain` is left alone because its format is host-specific and the same resource body is served to every host.
- `openai/widgetPrefersBorder` and `openai/widgetDescription` are still not propagated to resources.

#### In your own `ResourceHandler::read`

A server can also set the keys itself, on the `Content` it returns. It must do so for any URI that no tool names (see "Keep old widget URIs answering" below), because the SDK's index only knows the URI in each tool's `ui.resourceUri`. This is the form forecast-coach uses (`descriptor_meta` in its `src/lib.rs`):

```rust
use pmcp::types::{Content, ReadResourceResult};

/// The app's own https origin, not ChatGPT's sandbox origin.
const WIDGET_DOMAIN: &str = "https://app.example.com";

fn descriptor_meta(uri: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut meta = serde_json::Map::new();
    meta.insert("openai/outputTemplate".into(), serde_json::json!(uri));
    meta.insert("openai/widgetAccessible".into(), serde_json::json!(true));
    meta.insert("openai/widgetDomain".into(), serde_json::json!(WIDGET_DOMAIN));
    meta.insert(
        "openai/widgetCSP".into(),
        // Empty lists: a single-file bundle that makes no external request.
        serde_json::json!({ "connect_domains": [], "resource_domains": [] }),
    );
    meta
}

// In ResourceHandler::read, for every URI you serve:
let result = ReadResourceResult::new(vec![
    Content::resource_with_text(uri, html, "text/html;profile=mcp-app")
        .with_meta(descriptor_meta(uri)),
]);
```

- Values your handler sets win; the SDK only fills in keys you left out.
- An empty CSP is valid. It is what a self-contained single-file bundle should send.
- One domain for every environment is fine. forecast-coach serves its prod origin from dev too, and the dev custom connector still draws the panel.

#### Keep old widget URIs answering after a release

A published plugin keeps using the previous release's tool descriptor until OpenAI rescans the server, so it asks for the **previous** widget URI. If that URI no longer answers, the plugin shows a template error.

- Put the version in the widget URI (`ui://app/chart-0.3.2.html`). OpenAI's docs treat the URI as a cache key.
- Keep a short list of retained URIs that still answer, serving the current bundle.
- Serve the full key set on **every** URI you answer: the descriptor keys plus `openai/widgetDomain` and `openai/widgetCSP`. The SDK's index covers only the URI a tool names today, so a retained URI gets no merged keys unless your handler sets them.
- Test it: read every served URI and assert the full key set on each. forecast-coach's version of this test is `the_wire_serves_the_descriptor_meta_on_every_served_uri` in `tests/wire.rs`.

> **Status (2026-12-08): confirmed in production by forecast-coach.**
>
> Before the two keys were on the widget's `resources/read` contents, its published ChatGPT plugin called the tool and never read the widget, so no panel appeared. With them, the published plugin read the widget one second after the tool call and drew the panel. That happened on the first call after the deploy, with no resubmission. The ChatGPT custom connector and Claude kept drawing it on dev and prod.
>
> Limits of the result:
>
> - It doesn't show whether the domain or the CSP was the fix.
> - Nothing rules out a same-day change on OpenAI's side.
> - forecast-coach sets the keys in its own handler, so the SDK's merge path is covered by the SDK's tests only.
>
> pmcp 1.16 (March 2026) had removed these keys after "display keys" were seen to break ChatGPT's Templates section. Nothing of the kind was reported this time. The keys live in one list, `pmcp::types::ui::CHATGPT_RESOURCE_CONTENTS_KEYS`; emptying it restores the old behaviour.

### 8. Publishing a ChatGPT plugin, and releasing after it

These were found by running a published plugin (forecast-coach, 2026-12):

- **A custom-connector smoke does not prove the published plugin.** The same endpoint can draw its widget as a developer-mode custom connector and draw nothing as a published plugin. Check the published listing itself after every publication: the panel should appear, and a `resources/read` of the widget should follow the tool call in your server logs.
- **The published plugin reads the widget live.** At call time it fetches the URI named by its tool descriptor, which may be an old one; it does not serve a copy taken at review time. That is why section 7 keeps old URIs answering.
- **Refresh the custom connector after a server release.** Until you do, ChatGPT may say the tool is not available and make no call.
- **The published plugin uses the old input schema until OpenAI rescans.** It drops arguments the old schema does not list. So a release that adds a required argument to an existing flow breaks that flow in the published plugin until the rescan. Running the rescan from the plugin's page fixes it. Compare the released and the new `tools/list` input schemas before a release to predict this.

## Widget Side (JavaScript/TypeScript)

Widgets use the `@modelcontextprotocol/ext-apps` SDK and **must be bundled into self-contained HTML** using Vite + vite-plugin-singlefile. This is required because Claude Desktop's iframe CSP blocks external script loading — CDN imports will fail silently.

### Widget lifecycle

1. **Create `App`** — no capabilities needed (do not pass `tools`)
2. **Register ALL protocol handlers before `connect()`** — missing handlers cause connection teardown
3. **Call `app.connect()`** — performs the `ui/initialize` handshake with the host
4. **Read `app.getHostContext()`** — some hosts deliver data only at init time
5. **Use `app.callServerTool()`** — for interactive widgets that call back to the server. Check `result.isError` before reading `structuredContent`: a call the server refuses comes back as a result with `isError: true` and the refusal in `content`, not as a thrown error

<a id="handlers-before-connect"></a>
### Required protocol handlers

> **Critical:** You MUST register `onteardown`, `ontoolinput`, `ontoolcancelled`, and `onerror` handlers before calling `connect()`. Without these, hosts like Claude Desktop and Claude.ai will **tear down the entire MCP connection** after the first tool result — the widget briefly appears then everything dies.

```js
// ALL of these are required — not just ontoolresult
app.onteardown = async () => { return {}; };
app.ontoolinput = (params) => { console.debug("Tool input:", params); };
app.ontoolcancelled = (params) => { console.debug("Tool cancelled:", params.reason); };
app.onerror = (err) => { console.error("App error:", err); };
app.ontoolresult = (result) => { /* your data handler */ };
```

<a id="do-not-pass-tools"></a>
### Capabilities declaration

Do **not** pass `tools` capability to `new App()`. ChatGPT's adapter rejects it with a Zod validation error (`-32603: expected "object"`). Widgets still receive tool results via `hostContext.toolOutput` and `ontoolresult` notifications without this capability. The `callServerTool()` API also works without it on hosts that support it (mcp-preview, Claude Desktop) — add a `.catch()` fallback for hosts that don't.

```js
// Standard widget — receives tool results, can call server tools
const app = new App({ name: "my-widget", version: "1.0.0" });
```

> **Warning:** Do NOT pass `{ tools: true }` or `{ tools: {} }` as capabilities. ChatGPT's adapter validates `appCapabilities` with a strict Zod schema that rejects the `tools` key entirely, causing the widget to fail to initialize.

### Minimal widget example

Create your source HTML with a bare import (Vite resolves it from `node_modules`):

```html
<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>My Widget</title>
</head>
<body>
  <div id="output">Waiting for data...</div>

  <script type="module">
    import { App } from "@modelcontextprotocol/ext-apps";

    const app = new App({ name: "my-widget", version: "1.0.0" });

    // 1. Register ALL handlers BEFORE connecting (required by protocol)
    app.onteardown = async () => { return {}; };
    app.ontoolinput = (params) => { console.debug("Tool input:", params); };
    app.ontoolcancelled = (params) => { console.debug("Cancelled:", params.reason); };
    app.onerror = (err) => { console.error("App error:", err); };

    app.ontoolresult = (result) => {
      if (result.structuredContent) {
        renderData(result.structuredContent);
      }
    };

    // 2. Connect to host
    await app.connect();

    // 3. Read initial data from hostContext
    const ctx = app.getHostContext();
    if (ctx?.toolOutput) {
      renderData(ctx.toolOutput);
    }

    // 4. Optionally call server tools from the widget
    async function refresh() {
      const result = await app.callServerTool({
        name: "search_images",
        arguments: { class_name: "Dog" },
      });
      if (result.isError) {
        // A refused call returns a result with isError: true; it does not throw.
        showError(result.content?.[0]?.text ?? "The request was refused.");
        return;
      }
      if (result.structuredContent) {
        renderData(result.structuredContent);
      }
    }

    function renderData(data) {
      document.getElementById("output").textContent = JSON.stringify(data);
    }

    function showError(message) {
      document.getElementById("output").textContent = message;
    }
  </script>
</body>
</html>
```

### React widget

```tsx
import { useApp, useHostStyles } from "@modelcontextprotocol/ext-apps/react";

export default function MyWidget() {
  const { app, isConnected } = useApp({
    appInfo: { name: "my-widget", version: "1.0.0" },
    // Do not pass capabilities.tools — ChatGPT rejects it
    onAppCreated: (app) => {
      app.ontoolresult = (result) => {
        // handle new tool results
      };
    },
  });

  // Apply host theme, CSS variables, and fonts
  useHostStyles(app, app?.getHostContext());

  if (!isConnected) return <div>Connecting...</div>;

  const handleSearch = async () => {
    const result = await app.callServerTool({
      name: "search_images",
      arguments: { class_name: "Dog" },
    });
    if (result.isError) {
      // Show the server's refusal (result.content[0].text) rather than reading missing fields.
      return;
    }
    // use result.structuredContent
  };

  return <button onClick={handleSearch}>Search</button>;
}
```

### Loading external images

Hosts enforce strict CSP on widget iframes. To load external images reliably across all hosts:

1. **Server side:** Declare the image CDN in `WidgetCSP` (see section 5 above)
2. **Widget side:** Use fetch→blob as defense-in-depth for hosts that don't support `_meta.ui.csp`:

```js
function loadImage(img, url) {
    fetch(url, { mode: 'cors' }).then(function(r) {
        if (!r.ok) throw new Error(r.status);
        return r.blob();
    }).then(function(blob) {
        img.src = URL.createObjectURL(blob);
        // Revoke blob URL after render to prevent memory leaks
        img.onload = function() { URL.revokeObjectURL(img.src); img.onload = null; };
    }).catch(function() {
        // Fallback to direct URL — works on permissive hosts (ChatGPT, mcp-preview).
        // On strict hosts, onerror fires and shows a placeholder.
        img.src = url;
    });
}
```

> **Why both?** The `_meta.ui.csp` declaration tells the host to relax its CSP for the declared domains. The fetch→blob approach works even if the host ignores `_meta.ui.csp` — `blob:` URLs are typically allowed in `img-src`. Together they maximize cross-host compatibility.

> **Memory:** Always call `URL.revokeObjectURL()` after the image loads. Without this, each fetched image leaks a blob URL that persists for the page lifetime.

## Bundling widgets with Vite

Widgets must be self-contained HTML files with all JavaScript inlined. Use **Vite + vite-plugin-singlefile** to bundle the ext-apps SDK into each widget.

<a id="vite-singlefile"></a>
### Setup

```bash
cd widget/  # or widgets/
npm init -y
npm install @modelcontextprotocol/ext-apps
npm install -D vite vite-plugin-singlefile
```

### vite.config.ts

`vite-plugin-singlefile` uses `inlineDynamicImports` which only supports a single input per build. Use the `WIDGET` env var to select which widget to build:

```ts
import { defineConfig } from "vite";
import { viteSingleFile } from "vite-plugin-singlefile";

const widget = process.env.WIDGET || "mcp-app";

export default defineConfig({
  plugins: [viteSingleFile()],
  build: {
    target: "esnext",  // required — ext-apps SDK uses top-level await
    rollupOptions: {
      input: `${widget}.html`,
    },
    outDir: "dist",
    emptyOutDir: false,  // preserve other widgets' output
  },
});
```

### package.json scripts

For a single widget:
```json
{
  "scripts": {
    "build": "vite build"
  }
}
```

For multiple widgets:
```json
{
  "scripts": {
    "build": "rm -rf dist && WIDGET=image-explorer vite build && WIDGET=relationship-viewer vite build && WIDGET=tree-browser vite build"
  }
}
```

### Build and embed

```bash
npm run build
# → dist/image-explorer.html (~130KB, self-contained)
# → dist/relationship-viewer.html
# → dist/tree-browser.html
```

Embed the built output in your Rust binary:

```rust
const WIDGET_HTML: &str = include_str!("../../widget/dist/image-explorer.html");
```

### Build order

Widget HTML must exist before `cargo build` (since `include_str!` runs at compile time):

```bash
cd widget && npm ci && npm run build && cd ..
cargo lambda build --release --arm64 -p my-server-lambda
```

## Debugging with mcp-preview

### Protocol tab

Run `cargo pmcp preview` and check the Protocol tab. All checks should show PASS:

| Check | Expected | Source |
|-------|----------|--------|
| `tools/list` has `_meta.ui` | `{ "ui": { "resourceUri": "ui://..." } }` | `ToolInfo::with_ui()` |
| `tools/list` has openai keys | `openai/outputTemplate`, `openai/widgetAccessible`, etc. | `.with_host_layer(HostType::ChatGpt)` |
| `tools/call` returns `structuredContent` | JSON data object | `TypedToolWithOutput` or `CallToolResult::with_structured_content()` |
| `tools/call` has `_meta` | `openai/toolInvocation/*` keys | `with_widget_enrichment()` |
| `resources/read` mimeType | `"text/html;profile=mcp-app"` | `UIResourceContents::html()` |
| `resources/read` has `_meta` | `ui/resourceUri` + openai keys | `ResourceCollection` + `uri_to_tool_meta` |
| `resources/read` has CSP (if external resources) | `_meta.ui.csp.resourceDomains` / `connectDomains` | `WidgetMeta::csp()` |
| `resources/read` has widget domain (published ChatGPT plugin) | `_meta["openai/widgetDomain"]`, an `https` origin | `WidgetMeta::domain()`, see [section 7](#chatgpt-widget-domain) |

<a id="preview-chatgpt-checks"></a>
### ChatGPT checks (`--mode chatgpt`)

`cargo pmcp preview --mode chatgpt` and `cargo pmcp test apps --mode chatgpt` check what a published ChatGPT plugin needs from each widget's `resources/read` **contents** (see [section 7](#chatgpt-widget-domain)):

| Check | Passes when | Fails with |
|-------|-------------|------------|
| Widget domain on contents | `openai/widgetDomain` or `ui.domain` is an `https` origin (`https://app.example.com`, no path) | the key is missing, or its value is not an origin |
| Widget CSP on contents | `openai/widgetCSP` (`connect_domains`, `resource_domains`, `frame_domains`) or `ui.csp` (`connectDomains`, `resourceDomains`, `frameDomains`) is present and every list is a list of strings; empty lists pass | the key is missing, or a list is malformed |
| Widget origin for this URL | always (informational) | — |

- **Run `cargo pmcp test apps --mode chatgpt <url>` in CI.** It exits non-zero on a failed check, so a release missing the keys fails before it reaches the published plugin.
- **The preview enforces the declared CSP on the widget iframe.** Every fetch, script, style, image, font or frame the widget loads from an undeclared origin is blocked, as it would be in ChatGPT, and appears in the Protocol tab as `ChatGPT CSP blocked <directive>` with the list to add it to. A widget that declares no CSP gets none of these origins. The policy approximates ChatGPT's sandbox (OpenAI does not publish the exact one), so a clean preview is necessary, not sufficient.
- **Widget origin.** ChatGPT serves the widgets of a remote server from `https://mcp-endpoint-<hash>.web-sandbox.oaiusercontent.com`, where `<hash>` is the first 32 hex characters of the SHA-256 of the **exact** registered MCP URL; a trailing slash or query changes it. Both tools print it for the URL they were given. Run them against the URL you registered with ChatGPT, and allow that origin in the CORS policy of any API the widget calls.
- **Frame domains** pass, with a note: OpenAI asks for a justification of each one when the plugin is submitted.
- The preview also sets `<html lang>` in the widget document from the locale control, as hosts do.

<a id="common-failures-claude"></a>
### Common failures

**Widget shows briefly then connection drops (Claude Desktop/Claude.ai):**
- The widget is missing protocol handlers (`onteardown`, `ontoolinput`, `ontoolcancelled`). ALL handlers must be registered before `connect()`, even if they only log a debug message.
- After receiving a tool result, if the widget doesn't respond to `ui/teardown` properly, the host kills the entire MCP connection.
- This is the #1 issue when porting widgets from mcp-preview (which is more forgiving) to real hosts.

**Widget loads but never shows tool results:**
- Do NOT pass `tools` capability to `new App()`. ChatGPT rejects it. Tool results are delivered via `hostContext.toolOutput` and `ontoolresult` without it.
- Check `ontoolresult` is registered BEFORE `connect()`, not after.

**"Received a response for an unknown message ID" (mcp-preview) / dual-App conflict:**
- Two App instances on the same postMessage channel. This happens when:
  - `McpAppsAdapter::transform()` is applied to a widget that already bundles the ext-apps SDK via Vite — do NOT use `McpAppsAdapter` on pre-bundled widgets
  - mcp-preview's wrapper injects its own App, AND the widget bundles its own App (mcp-preview auto-detects this and skips, but `McpAppsAdapter` does not)
  - If your Vite-bundled widget still triggers this, check that the build output is being used (not the source HTML)
- **Fix:** For Vite-bundled widgets, use `UIResource::html_mcp_app()` + `UIResourceContents::html()` directly, or set `mime_type: "text/html;profile=mcp-app"` and serve the HTML as-is.

**Widget renders as a custom connector but not as a published ChatGPT plugin:**
- A published plugin with UI requires a widget domain on the `resources/read` contents — see [section 7](#chatgpt-widget-domain). `cargo pmcp test apps --mode chatgpt` fails when it is missing ([ChatGPT checks](#preview-chatgpt-checks))
- A developer-mode custom connector rendering the widget is not evidence that the published plugin will
- After a release: the plugin may still name the previous widget URI. Keep it answering, with the full key set (section 7)

**Published plugin drops a new tool argument after a release:**
- It uses the old input schema until OpenAI rescans the server. Run the rescan from the plugin's page (section 8)

**Widget reports "incomplete result" instead of the server's message:**
- A widget-initiated call the server refuses comes back with `isError: true`; it does not throw. Check `result.isError` before reading `structuredContent`

**resources/read missing openai/* keys (ChatGPT mode):**
- Server needs `.with_host_layer(HostType::ChatGpt)` in the builder
- Without this, the `uri_to_tool_meta` propagation index has no openai keys to propagate

**Images/external resources blocked (Claude.ai):**
- Claude.ai enforces strict CSP on widget iframes: `img-src 'self' data: blob:` — external image URLs are blocked
- **Fix:** Declare external domains in `WidgetCSP` on the resource metadata (see section 5). Also use `fetch→blob→createObjectURL` in the widget as a fallback (see "Loading external images")
- Always use HTTPS — `http://` URLs are blocked by mixed-content policy even with CSP declarations

**Widget not rendered at all (Claude Desktop):**
- Check `resources/read` returns `_meta.ui.resourceUri` — required by Claude Desktop
- Check MIME type is `text/html;profile=mcp-app` (not `text/html+mcp`)
- Check widget is self-contained (no external script imports — CSP blocks them)

## Visual testing

A visual scenario tests the widget the way a user meets it: in a browser, inside
a host. `cargo pmcp test run` opens your widget in mcp-preview, drives it in a
real Chrome over the DevTools Protocol, and checks what it draws, what states it
passes through and what it sends over the bridge. The server must already be
running, unless every UI step hands the widget a synthetic result (see
[Synthetic results and server-less runs](#synthetic-results-and-server-less-runs));
the runner starts mcp-preview and Chrome itself.

A visual scenario is an ordinary mcp-tester scenario with UI operations in it, so
one file can mix `tool_call` steps and UI steps, and both report in one shape.

### Running it

```bash
cargo run &                                   # your server, e.g. on :3000
cargo pmcp test run http://localhost:3000 --scenarios scenarios/
cargo pmcp test run http://localhost:3000 --scenarios scenarios/shortlist.visual.yaml --format json
```

- The server URL is positional. `--scenarios` takes one file, which is always
  run whatever its extension, or a directory, which contributes its `.yaml`
  and `.yml` files (other files beside them, such as a `package.json` or a
  saved report, are ignored). A file runs on the visual path when its name ends `.visual.yaml` or
  `.visual.yml`, or when any of its steps is a UI operation.
- `--format json` prints one report on stdout (every other line goes to stderr).
  Its keys, level by level:
  - the report: `schema_version`, `run_id`, `run_dir`, `scenarios`, `totals`,
    `exit_code` and `warnings` (run-level warnings, such as layout findings
    without `--strict`);
  - each scenario: `scenario_name`, `success`, `duration`, `steps_completed`,
    `steps_total`, `step_results` and `error`;
  - each step: `step_name`, `success`, `duration`, `response`,
    `assertion_results`, `error`, `status`, `intent`, `hosts` and `artifacts`.
    `status` and `intent` are omitted when absent, `hosts` and `artifacts` when
    empty;
  - each assertion: `assertion`, `passed`, `actual_value`, `expected_value` and
    `message`;
  - `totals`: `pass`, `fail`, `selector_error`, `blocked`, `real_host_only`,
    `tolerated` and `executed`.

  A `duration` is `{secs, nanos}`. The text summary and these docs say "step"
  for what the JSON names `step_name`. The keys are stable: they are not
  renamed, and `visual_report_keys_match_guide` fails if this list and the
  serialized report drift apart.
- `--headed` shows the browser window. Runs are headless by default.
- `--artifacts on-failure` (the default) writes evidence only for steps that
  fail or hit a selector error; `--artifacts always` writes it for every UI step.
  Evidence goes under `{target-dir}/pmcp-visual/{run-id}/`, one directory per
  step, holding `widget.png`, `widget.html`, `bridge.json` and `states.json`.
  A `ui_open` whose `ready` selector failed also gets evidence, as long as a
  widget document loaded. If one part cannot be captured (say the screenshot),
  the others are still written and the failure is noted in `bridge.json`.
- `--unsandboxed-widget` turns off the widget iframe's `sandbox="allow-scripts"`.
  It is for diagnosis only; see [Sandbox caveats](#sandbox-caveats).
- `--chrome-no-sandbox` (or `PMCP_CHROME_NO_SANDBOX=1`) launches Chrome with
  `--no-sandbox`, turning off Chrome's process sandbox. It is a CI escape hatch
  for runners that cannot use the sandbox; a workstation never needs it.
- Chrome is found automatically. Set `CHROME=/path/to/chrome` to choose one.

- `--widgets-dir <dir>` serves `ui://app/{name}` from `{dir}/{name}.html`, as
  `cargo pmcp preview --widgets-dir` does.
- `--strict` turns `ui_layout` findings into failures; see
  [Layout testing](#layout-testing).

`cargo pmcp test upload` skips visual scenarios: the pmcp.run runner has no
browser.

### Synthetic results and server-less runs

A widget's states (a long title, an empty list, a failed call, a result that is
not the shape the widget expects, a tool still running) are hard to reach
through a real server. The widget form of `ui_open` skips the server: it names
the widget and gives the result itself, and the host delivers that result
exactly as it delivers a real tool result, through the same function, as
`ui/notifications/tool-input` and `ui/notifications/tool-result`. No tool is
called.

```yaml
steps:
  - name: open a long title
    operation:
      type: ui_open
      widget: ui://app/episode          # or an .html file next to this scenario
      arguments: { query: rust podcasts }  # the tool input the widget receives
      result:
        structuredContent: { title: "A very long episode title ..." }
      ready: rendered
  - name: open a result with the wrong fields
    operation:
      type: ui_open
      widget: ui://app/episode
      # An object with wrong or missing fields: reaches the widget's own
      # ontoolresult handler, on any App. Use this to test your widget.
      malformed_result: { structuredContent: { items: not-a-list } }
      ready: rendered
  - name: open a non-object structuredContent
    operation:
      type: ui_open
      widget: ui://app/episode
      # Not an object: an ext-apps App rejects it in the library and calls
      # onerror, so the widget's ontoolresult never runs.
      malformed_result: { structuredContent: oops }
      ready: rendered
  - name: open while the tool is still running
    operation:
      type: ui_open
      widget: ui://app/episode
      arguments: { query: rust podcasts }
      loading: true                     # input delivered, result withheld
      ready: loading
```

- `widget` is a `ui://` URI, or a path to an `.html` file (no `://`, ending in
  `.html` or `.htm`) resolved against the scenario file's directory. A
  `ui://app/` name must be a plain stem (`[A-Za-z0-9._-]+`, not starting with
  `.`).
- Give exactly one source (`tool` or `widget`) and, in the widget form, exactly
  one delivery: `result` (`structuredContent`, `content`, `_meta`, `isError`;
  any other key is a parse error), `malformed_result` (any JSON but `null`) or
  `loading: true`.
- The response is `{widget, rendered, delivered}`.

**Malformed results: what reaches the widget.** The preview sends
`malformed_result` verbatim. Whether the widget's own code sees it depends on
the App library in the widget, measured with ext-apps 1.7.5 and the preview's
bundled runtime:

| Shape | Widget that bundles ext-apps 1.7.5 | Bundled runtime or raw listener |
|---|---|---|
| Object with wrong fields, e.g. `{ items: not-a-list }` | `ontoolresult` runs | `ontoolresult` (or the listener) runs |
| Not an object, e.g. `oops` | the library's schema rejects it; `onerror` gets `Uncaught error in notification handler: ...` and `ontoolresult` never runs | `ontoolresult` (or the listener) runs, with the string |

The bundled runtime (what `https://esm.sh/@modelcontextprotocol/ext-apps...`
imports are redirected to in the preview) does not validate tool-result
params as ext-apps 1.7.5 does. A raw-listener widget, such as the episode card
below, reads the message itself. Both receive both shapes. So to test your own
malformed-data handling, use the object form: it reaches your handler whichever
library you bundle. The non-object form tests the App library, not the widget.
A conforming MCP server cannot return a non-object `structuredContent`, because
the MCP schema types it as an object. What claude.ai and ChatGPT do with one is
not measured here.

**When the data arrives.** On every path (a tool-form `ui_open`, a synthetic
result, or **Execute** and **Deliver** by hand) the preview sends
`ui/notifications/tool-input` and `ui/notifications/tool-result` only after the
widget's `ui/initialize` has been answered and its App has sent
`ui/notifications/initialized`, the order claude.ai, ChatGPT and the ext-apps
spec use. The preview's bundled App, and the wrapper App it adds to a widget
with no App of its own, send `ui/notifications/initialized` after the
initialize result. A widget whose App never completes the handshake still gets
its data, 3 s after the document loads, and the preview logs a
`handshakeTimeout` event in its Events panel; treat that event as a bug in the
widget.

**With no server.** Leave out the URL:

```bash
cargo pmcp test run --widgets-dir ./widgets --scenarios states.visual.yaml
```

The run goes server-less when `--widgets-dir` is given or a scenario needs no
server, says `Target: no MCP server (server-less run)`, and contacts no MCP
server. A scenario that would need one is refused before it runs, with exit
`2`: a step that talks to the server (`tool_call`, a list or read step, a
tool-form `ui_open`, a `model_turn` with a `preview_script`), or a `ui://`
widget when `--widgets-dir` is not given (an `.html` path widget needs
neither). Without `--widgets-dir` and
without a server-less scenario, a run with no URL fails as it always did
(`Either a URL or --server must be specified`, exit `1`).

The shipped example is the Podcast Coach widget harness, eleven states of one
episode card (long title, long show name, long matched list, markup in text,
no artwork, dead image URL, RTL title, empty, malformed, failed, loading):

```bash
cd cargo-pmcp
cargo pmcp test run --widgets-dir examples/fixtures/visual/widgets \
  --scenarios examples/fixtures/visual/episode-states.visual.yaml
# totals: 22 passed, 0 failed, ... 22 executed; exit 0
```

**By hand, in the preview.** The same file drives the preview:

```bash
cargo pmcp preview --widgets-dir examples/fixtures/visual/widgets \
  --scenarios examples/fixtures/visual/episode-states.visual.yaml
```

With no URL the preview starts without a server (`MCP Server: none`); it never
shows a connection error, and any server call is refused with `no MCP server
configured`. The page lists every server-less `ui_open` step of the file by
step name in a **Synthetic result** selector; **Deliver** renders the chosen
one through `automation.renderSynthetic`, the path a test run uses. Other
steps are ignored: the preview is not a runner. Step through the states, then
change the width and direction with the controls described under
[Host environment](#host-environment). `--scenarios` takes one file; repeat
it for each further file: `cargo pmcp preview --scenarios a.yaml --scenarios b.yaml`.
With a server, the URL may come before or after it:
`cargo pmcp preview http://localhost:3000 --scenarios a.yaml` and
`cargo pmcp preview --scenarios a.yaml http://localhost:3000` both work.

### Host environment

A host gives a widget a width, a theme and a text direction. A scenario can set
all three; a scenario that sets none runs as before:

```yaml
name: Episode card, narrow, dark, right to left
viewport: { width: 320 }   # height is optional; 100 to 4096 CSS pixels
theme: dark                # light or dark
dir: rtl                   # ltr or rtl
steps: ...
```

They apply once, before the first step, and only to scenarios with UI steps
(elsewhere they are a validation error). If the host cannot apply them, the
scenario is refused. In Chrome:

- **Width.** The preview sizes the widget's frame element, the way a host
  constrains its iframe, so the widget's `window.innerWidth` is the width. The
  host context reports it as `containerDimensions` only when a width (or
  height) is set; with none, the host context is unchanged.
- **Theme.** The same light or dark theme the preview's theme toggle sets.
- **Direction.** The widget document's `<html>` element gets `dir="rtl"` (or
  `ltr`). Direction travels only as that attribute plus the host context's
  `locale`: neither the MCP Apps host context nor ChatGPT's `window.openai`
  defines a direction key, so the preview does not invent one (a widget that
  read a preview-only key would pass here and fail on every host). A locale
  whose language is written right to left (he, ar, fa, ur) implies `rtl`
  unless a direction is given.

In the preview, `cargo pmcp preview <url> --width 320 --dir rtl` starts with
those values (`--width` takes 100 to 4096). The page has a width selector next
to the locale picker (full width, 320, 390, 700 or a custom value) and an
LTR/RTL toggle; both change the open widget live, without reloading it. The
light/dark toggle is the one the preview always had. An RTL `--locale` implies
`rtl` unless `--dir` is given.

> **The width presets are provisional.** 320, 390 and 700 px are guesses at a
> narrow phone, a wide phone and a chat column. Nobody has yet measured the
> inline width or the `containerDimensions` that claude.ai and ChatGPT really
> give a widget, so these presets are unmeasured. Do not treat a pass at 390
> as a pass on a host. In the default preview window the widget area is about
> 582 px wide, so a 700 px frame is wider than the area and the area scrolls.

### Writing scenarios

Write the test in prose first, then turn it into steps. The rules:

- **One prose sentence becomes one step.** Keep the sentence as the step's
  `intent`, so the report reads in the author's words.
- **"Tap X"** becomes `ui_tap`.
- **"Note the states of X"** becomes `ui_observe_states` with an `equals`
  assertion on `states`.
- **"Note whether X reads ..."** becomes `ui_observe_text` with an `equals`
  assertion on `text`.
- **"This is a write the widget calls itself"** becomes
  `ui_observe_bridge` for `tools/call`, with `hosts: [preview]`.
- **"Did the host show a confirmation prompt"** becomes `judge`, with
  `hosts: [chatgpt, claude]`.
- **"Say ..."** becomes `model_turn`. Give it a `preview_script` when the
  sentence implies a tool call, and an empty one when it should not.
- **"Did the model answer from context"** becomes `judge`. Its deterministic half
  is `ui_observe_bridge` for `ui/update-model-context`, asserting
  `tool_calls_after_last` equals `0`.
- **"When X is drawn again, does it show saved"** becomes `ui_observe_states`
  with an `equals` assertion on `current`.

The nine UI operation types, and the response each gives its assertions:

| `type` | Fields | Response |
|---|---|---|
| `ui_open` | `tool`, `arguments`, `ready` | `{tool, rendered}`: calls the tool, renders its widget, waits until the `ready` selector matches exactly one element |
| `ui_open` (widget form) | `widget`, `arguments`, one of `result` / `malformed_result` / `loading`, `ready` | `{widget, rendered, delivered}`: renders the widget and delivers the given result with no tool call; see [Synthetic results](#synthetic-results-and-server-less-runs) |
| `ui_tap` | `target`, `with` | `{tapped, x, y}`: clicks the one element `target` resolves to, then waits for the bridge to settle |
| `ui_observe_states` | `target`, `with`, `attr` | `{states, current}`: every value the attribute took, recorded in the page as it changed (never polled) |
| `ui_observe_attr` | `target`, `with`, `attr` | `{value}`: the attribute's current value |
| `ui_observe_text` | `target`, `with` | `{text}`: the element's text |
| `ui_observe_bridge` | `method` | `{origin, method, count, messages, tool_calls_after_last}`: the widget's bridge messages for one method |
| `ui_layout` | `target`, `with`, `checks`, `viewport` | `{width, height, count, findings, truncated}`: read-only layout checks in the widget frame; see [Layout testing](#layout-testing) |
| `model_turn` | `say`, `preview_script` | `{said, simulated, reply, tool_calls}`: preview replays `preview_script` as host tool calls; no model is called |
| `judge` | `question` | none: a question only a real host or a person can answer |

"Settled" has one definition: every widget request has been answered, and the
bridge has been quiet for 150 ms, measured from the action.

**Which widget a step acts on.** A host call (`ui_open`, or a `model_turn`'s
`preview_script` calls) checks the `ready` selector only when it loads a new
widget document; a call that loads none (a tool with no widget, or an error
result) leaves the current widget in use. A host call that fails (an unknown
tool, a run button that stays disabled, a run the host never finishes) also
leaves the current widget in use, so later and cleanup steps still reach it and
the failed step keeps its evidence. Later steps act on the live widget
document without re-checking `ready`, so a widget may move to a view where the
`ready` element is gone.

**Selectors.** A top-level `selectors` map names each CSS selector once. Steps
refer to the name. A selector may carry `{n}`-style parameters that a step fills
from its `with`:

```yaml
selectors:
  toggle: '[data-testid="card"]:nth-of-type({n}) [data-testid="save-toggle"]'
steps:
  - name: tap save on the first card
    operation: { type: ui_tap, target: toggle, with: { n: 1 } }
```

Every selector must match **exactly one** element when a step uses it. Zero or
several is a `selector_error`, never a tap on "the first match": a hook that
repeats needs `:nth-of-type({n})` or a parent scope.

**Hosts.** `hosts` on a step lists where it runs; empty means everywhere. A step
runs on preview when its `hosts` is empty or contains `preview`, and it is not a
`judge`. Otherwise it is reported `real_host_only`.

**Variables.** `store_result: name` keeps a step's response, and
`${name.path}` reads it later, in arguments and in assertion values. A value that
is exactly one `${...}` token keeps its JSON type.

**Example.** The prose "Tap the save toggle on the first card. Note the toggle's
states. Say 'save the second one'." becomes, abridged from the shortlist example
(`cargo-pmcp/examples/fixtures/visual/shortlist-w6-w8.visual.yaml`):

```yaml
name: Shortlist save flows
selectors:
  shortlist: '[data-testid="shortlist"][data-rendered]'
  card: '[data-testid="card"]:nth-of-type({n})'
  toggle: '[data-testid="card"]:nth-of-type({n}) [data-testid="save-toggle"]'
setup:
  - name: Show the shortlist
    operation: { type: ui_open, tool: show_shortlist, arguments: {}, ready: shortlist }
steps:
  - name: W6.1 tap save on the first card
    intent: Tap the save toggle on the first card of the shortlist.
    operation: { type: ui_tap, target: toggle, with: { n: 1 } }
  - name: W6.2 toggle states
    intent: Note the toggle's states, such as unsaved, saving and saved.
    operation: { type: ui_observe_states, target: toggle, with: { n: 1 }, attr: data-state }
    assertions:
      - { type: equals, path: states, value: [unsaved, saving, saved] }
  - name: W8.0a what "the second one" resolves to
    hosts: [preview]
    operation: { type: ui_observe_attr, target: card, with: { n: 2 }, attr: data-episode-id }
    store_result: second_card
  - name: W8.0 say save the second one
    intent: Say "save the second one".
    operation:
      type: model_turn
      say: save the second one
      preview_script:
        - { tool: save_episode, arguments: { id: "${second_card.value}" } }
  - name: W8.2 confirmation prompt
    intent: Was there a confirmation prompt? This is a write the model calls.
    hosts: [chatgpt, claude]
    operation: { type: judge, question: "Was there a confirmation prompt before the model's save_episode call ran?" }
```

A scripted `model_turn` proves the app's half of a chat flow only. It is not
evidence about what a model would do.

### Generating a skeleton

```bash
cargo pmcp test generate --visual http://localhost:3000 --output scenarios/app.visual.yaml
```

`generate --visual` connects to the running server and writes one `ui_open` step
per widget-linked tool, plus a `selectors` block seeded from every `data-testid`
hook in the widget HTML (both `data-testid="..."` attributes and
`dataset.testid = '...'` assignments). Without `--output` it writes
`scenarios/generated.visual.yaml` (or `scenarios/{server}/generated.visual.yaml`
with `--server`). No model is involved.

Everything it cannot know is the literal text `FILL IN`: each step's `intent`,
each required tool argument, and each widget's ready selector. Every `ui_open`
names a `{tool}_ready` selector whose value is a `FILL IN` placeholder, with a
comment listing hooks that occur once in the widget HTML as candidates. An
unfilled placeholder is not valid CSS, so the step reports `selector_error` and
the run exits 2 until you fill it in. Every seeded selector carries a comment
that it may match more than one element. A widget that could not be read keeps
its step, with the read error in a comment and a warning on stderr.

### Layout testing

A `ui_layout` step measures the live widget in its frame and reports what
would look broken to a user. It is read-only: it never changes the document,
its styles, the scroll position or the focus.

```yaml
viewport: { width: 320 }
steps:
  - name: layout at 320
    operation:
      type: ui_layout
      target: card                 # optional: a selector name, exactly one match
      checks:
        - { check: root_overflow }
        - { check: interactive_visible }
        - { check: tap_targets, min_tap_px: 24 }
        - { check: clamp, target: title, max_lines: 2 }
        - { check: accessible_names }
  - name: layout at 700
    operation:
      type: ui_layout
      viewport: { width: 700 }     # this step only; the scenario's size comes back after it
      checks:
        - { check: interactive_visible }
```

The checks run over the `target` element (a selector name, filled from `with`,
that must match exactly one element) or over the whole widget document. An
interactive element is a rendered `a[href]`, `button`, `input` (not hidden),
`select`, `textarea`, `summary`, editable element, element with a `tabindex`
other than `-1`, or element with a widget `role` (button, link, checkbox,
radio, switch, tab, menuitem, option, textbox).

| `check` | Fields | Finds |
|---|---|---|
| `root_overflow` | none | The scope is wider than its box (`scrollWidth > clientWidth`). The outermost elements that cross its left or right edge are listed (up to 10), except those inside an intentional scroller or clip (an ancestor whose `overflow-x` is not `visible`); with none found, the scope itself is the finding |
| `interactive_visible` | none | An interactive element cut off by an ancestor whose `overflow` is `hidden` or `clip`, or lying left or right of the frame outside a horizontal scroller. Only left and right count as outside the frame, since a widget may be taller than its frame. A part counts once at least 1 CSS pixel is cut off |
| `tap_targets` | `min_tap_px` (1 to 200) | An interactive element whose smaller side is below `min_tap_px` CSS pixels |
| `clamp` | `target`, `max_lines` (1 to 100) | An element of the `target` selector name (at least one must match) whose content is taller than `max_lines` lines, by more than 1 px. A line is the computed `line-height`, or the first line box when it is `normal` |
| `accessible_names` | none | An interactive element with no accessible name. This is an **approximation** of the accessible-name computation: it looks at `aria-labelledby`, `aria-label`, associated labels, a submit/button/reset input's value, text content, a contained image's `alt`, `title` and `placeholder`, in that order. It is not the full algorithm, so treat a finding as a lead rather than an accessibility audit |

**Thresholds are explicit.** `min_tap_px` and `max_lines` have no defaults: a
check that needs one and lacks it, or has it out of range, makes the scenario
fail to load, and so does a step with no check. A layout step fires only on
what its author asked about.

**Findings.** Each finding is `{check, element, detail, measured, limit}`, with
`element` a short description such as `button[data-testid="save"] "Save"` and
`measured`/`limit` numbers (CSS pixels or lines). At most 50 are returned
(`count` is how many were found and `truncated` says whether some were left
out), and their strings are cleaned of control and bidi characters and capped
at 120 characters. A scope `target` that matches nothing is a
`selector_error`; for a `clamp` target that matches nothing, the message says
"expected exactly 1" although the clamp target needs only at least one.

**Warnings or failures.** Without `--strict` a finding never fails a step: the
step passes and the run prints a warning, `layout: step '<name>': N
finding(s): ...`. The warning always states the total `N` and names up to five
findings; the step's `response` in the JSON report carries all of them (up to
the 50 above). With `cargo pmcp test run --strict` a step
with findings fails with the assertion `layout findings (--strict)`, the cascade
blocks the steps after it, and the run exits `1`. `--strict` changes nothing
else, so a run with no `ui_layout` step behaves the same with or without it.
A failing layout step gets its evidence (screenshot, DOM, bridge log) through
the ordinary `--artifacts` policy; there is no separate screenshot flag.

**Evidence is taken at the width that was checked.** A layout step with its own
`viewport` keeps that viewport applied while its evidence is captured, and the
scenario's size is restored afterwards. So its `widget.png` is the step's
`viewport` width times the device pixel ratio, and there is still one
screenshot per step, named `widget.png`. The restore's host messages, including
the `containerDimensions` host-context change, fall between two steps' bridge
slices: they appear at the start of the next step's `bridge.json`, not at the
end of the layout step's. A frame wider than the preview's visible widget area
is still captured whole, with no resize reaching the widget.

**Findings do not depend on how the widget was delivered.** The same widget
document and the same result give the same findings, counts and widths whether
the HTML comes from the MCP server or from `--widgets-dir`, and whether the
result comes from a tool call or a synthetic `result:` (pinned by
`visual_run_layout_findings_match_server_and_serverless`). `--widgets-dir` adds
one bridge script tag, which does not affect layout. Two things can still make
the paths differ, and both are the widget's own state, not the runner's:

- **Findings are only as good as the state being measured.** A widget that
  hides controls until its data is drawn reports fewer tap targets if the
  step runs before the drawn state. Make `ready` name the drawn state, such as
  a hook the widget sets only after drawing, not merely "the frame loaded".
- **A bundle that detects how it was served** (for example one that shows a
  development notice unless its build identity was substituted) shows different
  content server-less unless you give it the bytes the server delivers. Save
  the server's `resources/read` text as the `--widgets-dir` file to compare
  like with like.

**Worked example.** The acceptance pair ships with the tests:
`cargo-pmcp/examples/fixtures/visual/layout-broken.visual.yaml` and
`layout-fixed.visual.yaml`, identical except for the widget. Each opens a card
with a 50-character title from a synthetic result (no server) and checks it at
the scenario's 320 px and at 700 px.

```bash
cd cargo-pmcp
cargo pmcp test run --widgets-dir examples/fixtures/visual/widgets \
  --scenarios examples/fixtures/visual/layout-broken.visual.yaml --strict
# layout at 320 fails: interactive_visible button[data-testid="save"] "Save",
# 296 px cut off by the card; 1 passed, 1 failed, 2 blocked; exit 1
cargo pmcp test run --widgets-dir examples/fixtures/visual/widgets \
  --scenarios examples/fixtures/visual/layout-fixed.visual.yaml --strict
# 4 passed, both layout steps report count 0; exit 0
```

Without `--strict` the broken card passes (exit `0`) with one layout warning.
`cargo run -p cargo-pmcp --example visual_layout` runs both and prints
`broken: exit 1` and `fixed: exit 0`. Both legs also run in the CI
`visual-scenarios` job. The same caveat applies as for
[Host environment](#host-environment): 320 and 700 are provisional widths, so a
pass at a preset is a pass at that width, not on a host.

### Statuses and the cascade

| Status | Meaning |
|---|---|
| `pass` | The step ran and every assertion held |
| `fail` | The step ran, and an operation failed or an assertion did not hold |
| `selector_error` | A selector did not resolve to exactly one element, or is not valid CSS |
| `real_host_only` | Not run on preview: a `judge`, or a step whose `hosts` excludes `preview` |
| `blocked` | Not run, because an earlier step in the same scenario halted it |

A visual scenario halts at its first `fail` or `selector_error`, and every later
step is reported `blocked` rather than as a string of consequential failures. So
`stop_on_failure: false`, or `continue_on_failure: true` on a step, is a
validation error in a scenario with UI steps. `real_host_only` never halts and
never counts as a pass.

### Exit codes

| Code | Meaning | What to fix |
|---|---|---|
| `0` | Every executed step passed, and at least one step executed (`real_host_only` steps do not change it) | Nothing |
| `1` | A step failed or was blocked | The app: it did not do what the scenario says |
| `2` | A selector error, a scenario that does not parse, a runner setup failure, or nothing ran (no scenario file, or no step executed on preview) | The test or its setup |

With `--strict`, a `ui_layout` step with findings fails, so the run exits `1`.

A run that tests nothing never passes: a mistyped `--scenarios` path, an empty
directory, or a file whose every step is `real_host_only` exits `2`. The rule
holds on both routes. On the legacy route (scenarios without UI steps, run
without `--format json`), a run in which no scenario ran a main step on preview
exits `2`; a scenario that ran no main step in a run where others did is
reported and does not change the code. Whenever a step was not run because it
needs a real host, the run says how many, with or without `--verbose`: the
legacy route prints `N step(s) need a real host and were not run`, and the
report route's pretty summary prints `N steps need a real host` after its
totals line (the JSON report carries `totals.real_host_only`). In a legacy
scenario (no UI steps), a failing step marked `continue_on_failure` is reported
in `totals.tolerated` and does not change the code.

### Test hooks

Selectors are plain CSS, so the widget needs stable hooks:

- `data-testid` on every element a step taps or reads.
- `data-state` on anything with transient states (for example `idle`,
  `loading`, `done`, `error`), so `ui_observe_states` can record them.
- `role="status"` on status text.

The runner warns about every selector that does not use `data-testid`. The
`cargo pmcp app new` hello widget shows the convention: `hello-root`,
`name-input`, `greet-button`, and `result` with `role="status"` and a
`data-state` that moves through `idle`, `loading`, `done` and `error`.

### Sandbox caveats

The widget runs in an iframe with `sandbox="allow-scripts"`, as in a real host,
so it has an opaque origin (`null`):

- no `localStorage`, `sessionStorage`, IndexedDB or cookies;
- forms do not submit;
- no reaching into `window.parent`; talk to the host only through the bridge;
- the host opens only `http` and `https` links (`App.openLink`), as real hosts
  do; any other URL is refused with an error.

A widget that passes only with `--unsandboxed-widget` will fail in a real host.
Use that flag to diagnose such a widget, never as the normal way to run.

### Automation API

mcp-preview exposes `window.previewRuntime.automation` for drivers (the runner
reads it through the host page, never the widget):

| Method | Returns |
|---|---|
| `since(seq)` | `{entries, dropped, next_seq}`: bridge log entries with `seq` greater than `seq`, raw messages included |
| `entries(seq)` | The same, without the raw messages |
| `pending()` | Widget requests in the current document that no host response has answered yet |
| `lastT()` | Timestamp of the last bridge entry in the current document |
| `lastSeq()` | The newest entry's `seq`; pass it to `since` (which is exclusive) |
| `epoch()` | The widget document generation, incremented on every load |
| `now()` | The host page's clock |
| `modelContext()` | The latest `ui/update-model-context` as `{params, t}`, or `null` |
| `hostCallsDone()` | How many host tool runs have finished; a driver waits for it to advance after clicking run |
| `renderSynthetic(spec)` | Renders a widget and delivers a synthetic result, malformed result or loading state through the host's one tool-result delivery function; counted in `hostCallsDone()` |
| `setEnvironment(env)` | Applies `{width, height, theme?, dir?}` to the open widget live (sizes `null` mean fill the container) |
| `environment()` | The current `{width, height, theme, dir, locale}` (`dir` is the effective direction, including one a locale implies) |

The bridge log records both directions (widget requests and host responses),
each entry carrying `seq`, `t` and `epoch`. Each widget document starts with
one incoming `preview/document-start` entry, the wrapper's stamp, which carries
the document's epoch in `_meta["pmcp-preview/document-epoch"]`; it is not a
widget message. Every `ui/notifications/initialized` entry is the widget App's
own (the bundled App or the wrapper App sends it after the initialize result),
so a driver that reads the handshake of the current document should count from
that document's `preview/document-start` onward. A `handshakeTimeout` host
event means the widget's App never completed the handshake and its data was
delivered after the 3 s deadline.

## Reference implementations

- **Open Images** (`built-in/sql-api/servers/open-images/`) — multi-widget server with image grid, relationship viewer, tree browser
- **Calculator** (`examples/mcp-apps-calculator/`) — single-widget TypeScript example
- **ext-apps examples:** https://github.com/modelcontextprotocol/ext-apps/tree/main/examples

## SDK links

- **ext-apps SDK (widget):** `npm install @modelcontextprotocol/ext-apps` ([GitHub](https://github.com/modelcontextprotocol/ext-apps))
- **PMCP SDK (server):** `cargo add pmcp --features mcp-apps` ([crates.io](https://crates.io/crates/pmcp))
