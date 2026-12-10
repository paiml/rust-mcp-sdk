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
running; the runner starts mcp-preview and Chrome itself.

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
  The report has `schema_version`, `run_id`, `run_dir`, `scenarios` (each with
  `step_results`, whose `status`, `intent`, `hosts`, `response`,
  `assertion_results` and `artifacts` are per step), `totals` and `exit_code`.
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

`cargo pmcp test upload` skips visual scenarios: the pmcp.run runner has no
browser.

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

The eight UI operation types, and the response each gives its assertions:

| `type` | Fields | Response |
|---|---|---|
| `ui_open` | `tool`, `arguments`, `ready` | `{tool, rendered}`: calls the tool, renders its widget, waits until the `ready` selector matches exactly one element |
| `ui_tap` | `target`, `with` | `{tapped, x, y}`: clicks the one element `target` resolves to, then waits for the bridge to settle |
| `ui_observe_states` | `target`, `with`, `attr` | `{states, current}`: every value the attribute took, recorded in the page as it changed (never polled) |
| `ui_observe_attr` | `target`, `with`, `attr` | `{value}`: the attribute's current value |
| `ui_observe_text` | `target`, `with` | `{text}`: the element's text |
| `ui_observe_bridge` | `method` | `{origin, method, count, messages, tool_calls_after_last}`: the widget's bridge messages for one method |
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

The bridge log records both directions (widget requests and host responses),
each entry carrying `seq`, `t` and `epoch`.

## Reference implementations

- **Open Images** (`built-in/sql-api/servers/open-images/`) — multi-widget server with image grid, relationship viewer, tree browser
- **Calculator** (`examples/mcp-apps-calculator/`) — single-widget TypeScript example
- **ext-apps examples:** https://github.com/modelcontextprotocol/ext-apps/tree/main/examples

## SDK links

- **ext-apps SDK (widget):** `npm install @modelcontextprotocol/ext-apps` ([GitHub](https://github.com/modelcontextprotocol/ext-apps))
- **PMCP SDK (server):** `cargo add pmcp --features mcp-apps` ([crates.io](https://crates.io/crates/pmcp))
