# mcp-preview

Browser-based development environment for testing and debugging MCP Apps widgets. Renders your widgets in an isolated iframe with a live MCP bridge, DevTools diagnostics, and multi-host preview modes.

## Features

- **Widget Preview**: Renders MCP Apps widgets in an iframe with a live MCP bridge connected to your server
- **Dual Bridge Modes**: Proxy bridge (default) routes widget calls through HTTP; WASM bridge connects directly to the MCP server
- **Multi-Host Preview**: Standard mode (default) for general MCP hosts; `--mode chatgpt` for ChatGPT strict protocol emulation with `window.openai` API stub
- **DevTools Panel**: Real-time bridge call logging with timing, expandable request/response details, and badge counts
- **Protocol Tab**: Metadata compliance checks for `_meta`, `ui.resourceUri`, `openai/*` keys, `structuredContent`, MIME types, and CSP
- **Bridge Diagnostics Tab**: PostMessage traffic inspector with handshake trace and message-level detail
- **Resource Picker**: Switch between multiple UI resources when the server exposes more than one widget
- **Connection Lifecycle**: Status indicator (connected/disconnected/reconnecting) with manual reconnect button
- **Environment Controls**: Theme toggle (light/dark), locale selection, display mode switching
- **Hot Reload**: File-based widgets reload on browser refresh without server restart (via `--widgets-dir`)
- **Theme CSS Variables**: Sends `styles.variables` in host context for ext-apps widget theming via CSS custom properties
- **WASM Builder**: Automated wasm-pack build orchestration with artifact caching
- **ChatGPT API Stub**: In ChatGPT mode, provides a `window.openai` stub so widgets using the OpenAI Apps SDK work without a real ChatGPT host

## Installation

mcp-preview is a library crate: it has no binary of its own and no pre-built
download. Its command-line front end is `cargo pmcp preview`, part of the PMCP
CLI toolkit:

```bash
cargo install cargo-pmcp
```

A program can also embed the preview: build a `PreviewConfig` and run it with
`PreviewServer::start` (both exported by this crate).

## Usage

The server URL is a positional argument, not a flag:

```bash
# Preview a running MCP server's widgets
cargo pmcp preview http://localhost:3000

# Open the browser automatically
cargo pmcp preview http://localhost:3000 --open

# ChatGPT strict protocol mode
cargo pmcp preview http://localhost:3000 --mode chatgpt --open

# With a file-based widgets directory (hot-reload)
cargo pmcp preview http://localhost:3000 --widgets-dir ./widgets --open

# Custom port
cargo pmcp preview http://localhost:3000 --port 9000 --open

# A narrow, right-to-left frame
cargo pmcp preview http://localhost:3000 --width 320 --dir rtl

# No server: widgets from files, synthetic results from a scenario file
cargo pmcp preview --widgets-dir ./widgets --scenarios widget-states.visual.yaml

# Several scenario files: repeat --scenarios; the URL may come before or after them
cargo pmcp preview http://localhost:3000 --scenarios a.yaml --scenarios b.yaml
cargo pmcp preview --scenarios a.yaml --scenarios b.yaml http://localhost:3000
```

`cargo pmcp preview --help` lists every flag, including the authentication
flags for the target server (`--api-key`, `--oauth-client-id` and the other
`--oauth-*` flags).

### Arguments and flags

| Argument or flag | Description | Default |
|------------------|-------------|---------|
| `<URL>` (positional) | URL of the target MCP server. Optional when `--widgets-dir` or `--scenarios` is given: the preview then starts with no MCP server, says so, and refuses every server call with `no MCP server configured` | none (required without `--widgets-dir` or `--scenarios`) |
| `--mode <MODE>` | Preview mode: `standard` or `chatgpt` | `standard` |
| `--open` | Open the browser automatically on start | off |
| `--widgets-dir <WIDGETS_DIR>` | Directory containing widget `.html` files for file-based authoring (hot-reload) | none |
| `--port <PORT>` | Port for the preview server | `8765` |
| `--tool <TOOL>` | Auto-select this tool on start | none |
| `--theme <THEME>` | Initial theme (`light` or `dark`) | `light` |
| `--locale <LOCALE>` | Initial locale | `en-US` |
| `--unsandboxed-widget` | Load widgets without the iframe sandbox, for legacy widgets that read `window.parent`. By default widgets run sandboxed (`allow-scripts`, opaque origin), as on real hosts | off |
| `--width <WIDTH>` | Widget frame width in CSS pixels, 100 to 4096 (`PreviewConfig.frame_width`). The widget sees it as `window.innerWidth` and as `containerDimensions.width` in its host context. The page's width selector offers 320, 390 and 700 px presets; these are provisional, because the widths claude.ai and ChatGPT really give a widget are unmeasured | fill the preview area |
| `--dir <DIR>` | Text direction of the widget document, `ltr` or `rtl`, set as its `dir` attribute (`PreviewConfig.dir`). An RTL `--locale` (he, ar, fa, ur) implies `rtl` unless `--dir` is given. The page has a live LTR/RTL toggle | from the locale |
| `--scenarios <SCENARIOS>` | A visual scenario file whose server-less `ui_open` steps (synthetic results) the page lists in its **Synthetic result** selector; **Deliver** renders the chosen one as `cargo pmcp test run` does (`PreviewConfig.synthetic`). One file per flag: repeat `--scenarios` for more files. The URL may come before or after it | none |

A program that embeds the preview sets the `PreviewConfig` fields named above.
With none of `--width`, `--dir` and `--scenarios`, `/api/config` and the page
behave as before.

## DevTools Tabs

The preview UI includes a DevTools panel at the bottom of the page with three tabs for inspecting widget behavior:

### Bridge Tab

Logs every MCP bridge call between the widget and the server in real time. Each entry shows:

- Method name (e.g., `tools/call`, `resources/read`)
- Call timing (duration in milliseconds)
- Expandable request/response details with full JSON payloads
- Badge count of total calls

Use this tab to verify your widget is making the expected MCP calls and receiving correct responses.

### Protocol Tab

Runs metadata compliance checks against your server's `tools/list` and `resources/read` responses. Checks include:

| Check | What it validates |
|-------|-------------------|
| `tools/list` has `_meta.ui` | `{ "ui": { "resourceUri": "ui://..." } }` present |
| `tools/list` has openai keys | `openai/outputTemplate`, `openai/widgetAccessible`, etc. (ChatGPT mode) |
| `tools/call` returns `structuredContent` | JSON data object alongside text content |
| `tools/call` has `_meta` | `openai/toolInvocation/*` keys (ChatGPT mode) |
| `resources/read` mimeType | `"text/html;profile=mcp-app"` (standard MIME) |
| `resources/read` has `_meta` | `ui/resourceUri` + openai keys propagated |
| `resources/read` has CSP | `_meta.ui.csp.resourceDomains` / `connectDomains` (if external resources) |

All checks should show PASS for a correctly configured MCP Apps server.

### Bridge Diagnostics Tab

Inspects the raw PostMessage traffic between the preview host and the widget iframe. Shows:

- Every `postMessage` sent and received with timestamps
- Handshake trace (`ui/initialize` request and response)
- Message-level detail for debugging widget connection issues

## Bridge Modes

| Mode | How It Works | When to Use |
|------|-------------|-------------|
| **Proxy** (default) | Widget -> postMessage -> host -> HTTP fetch -> MCP server | Always works, no build step |
| **WASM** | Widget -> postMessage -> host -> WASM client -> MCP server | Direct connection, requires wasm-pack |

## Multi-Host Preview

### Standard Mode (default)

Standard MCP Apps preview mode. The host provides an AppBridge that implements the ext-apps protocol (`ui/initialize`, `ui/notifications/tool-input`, `ui/notifications/tool-result`, `ui/teardown`). Widgets use the `@modelcontextprotocol/ext-apps` SDK's `App` class to communicate. The preview sends tool input and tool results under the spec names only, as claude.ai and ChatGPT do, so a widget that listens only for a short legacy tool-data name receives nothing in the preview, as on those hosts. Known difference: host-context changes are still sent under the short legacy name only, so an ext-apps widget that listens for the spec host-context name does not see them in the preview.

```bash
cargo pmcp preview http://localhost:3000 --open
```

### ChatGPT Mode

Activates ChatGPT strict protocol emulation. In this mode, mcp-preview:

- Provides a `window.openai` API stub so widgets using the OpenAI Apps SDK work correctly
- Enriches tool and resource `_meta` with ChatGPT-specific `openai/*` keys
- Enables stricter Protocol tab checks (validates `openai/outputTemplate`, `openai/widgetAccessible`, and other ChatGPT-required keys)
- Emulates ChatGPT's host context delivery pattern

Use this mode to verify your widgets work in ChatGPT before deploying:

```bash
cargo pmcp preview http://localhost:3000 --mode chatgpt --open
```

## Architecture

- `server.rs` -- Preview server with Axum router, `PreviewMode` enum, and `PreviewConfig`
- `proxy.rs` -- Session-persistent MCP proxy with RwLock double-checked locking
- `handlers/api.rs` -- REST endpoints: resources, reconnect, status, widget serving
- `handlers/wasm.rs` -- WASM build trigger, status, and artifact serving
- `handlers/page.rs` -- Main preview page serving
- `handlers/websocket.rs` -- WebSocket for live updates
- `wasm_builder.rs` -- Async wasm-pack orchestration with status tracking
- `assets/index.html` -- Preview UI with AppBridge from shared widget-runtime library
- `assets/widget-runtime.mjs` -- Compiled ESM bridge library (embedded via rust_embed)

## License

MIT - See LICENSE file in the repository root.
