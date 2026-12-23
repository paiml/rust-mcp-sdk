# pmcp

High-quality Rust SDK for the Model Context Protocol (MCP), providing both
client and server implementations with full TypeScript SDK compatibility,
multiple transport options (stdio, HTTP streaming, WebSocket), and built-in
authentication support.

pmcp is designed as a zero-compromise production SDK: every feature is behind
an explicit cargo feature flag so downstream builds stay lean, every public API
ships with a doctest that runs under `cargo test --doc`, and the transport
layer is interchangeable so the same `Server` handles stdio for local
assistants, HTTP streaming for cloud deployments, and WebSocket for browser
clients without rewriting your handlers.

The crate is organized around three primitives that mirror the MCP
specification: **tools** (callable functions with typed arguments and
structured output), **prompts** (parameterized templates with auto-generated
argument schemas), and **resources** (URI-addressable content with optional
change notifications). Builder APIs wire your handlers to each primitive, and
the `#[mcp_tool]`, `#[mcp_prompt]`, and `#[mcp_server]` attribute macros
(behind the `macros` feature) eliminate the per-handler boilerplate entirely
by deriving schemas from your Rust types.

## Quick Start

Add pmcp to `Cargo.toml` with the features you need. The `full` meta-feature
turns everything on for prototyping; production builds should cherry-pick
individual features to keep compile time and binary size under control.

```toml
[dependencies]
pmcp = { version = "2.27", features = ["full"] }
tokio = { version = "1.46", features = ["full"] }
```

### Client Example

Connect to an MCP server over stdio, initialize the session, and enumerate the
tools that server exposes. This is the minimum end-to-end client flow — wire it
into your own assistant or test harness as-is, then layer on tool calls and
prompt fetches as your use case grows.

```rust,no_run
use pmcp::{Client, StdioTransport, ClientCapabilities};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
// Create a client with stdio transport
let transport = StdioTransport::new();
let mut client = Client::new(transport);

// Initialize the connection
let server_info = client.initialize(ClientCapabilities::default()).await?;

// List available tools
let tools = client.list_tools(None).await?;
# Ok(())
# }
```

### Server Example

Expose a single tool backed by a custom `ToolHandler` implementation and run it
over stdio. The same `Server::builder()` chain works with any transport; just
call a different `run_*` method or hand the server to the `pmcp::axum::router`
helper behind the `streamable-http` feature.

```rust,no_run
use pmcp::{Server, ServerCapabilities, ToolHandler};
use async_trait::async_trait;
use serde_json::Value;

struct MyTool;

#[async_trait]
impl ToolHandler for MyTool {
    async fn handle(&self, args: Value, _extra: pmcp::RequestHandlerExtra) -> Result<Value, pmcp::Error> {
        Ok(serde_json::json!({"result": "success"}))
    }
}

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let server = Server::builder()
    .name("my-server")
    .version("1.0.0")
    .capabilities(ServerCapabilities::default())
    .tool("my-tool", MyTool)
    .build()?;

// Run with stdio transport
server.run_stdio().await?;
# Ok(())
# }
```

## Cargo Features

pmcp uses cargo features to keep the default build minimal and to let you opt
into exactly the transports, integrations, and helpers you need. The table
below documents every user-facing feature, what it gives you, and what it pulls
into your dependency tree so you can weigh capability against binary size
before turning a flag on.

<!-- update when Cargo.toml [features] changes -->

| Feature | Description | Enables |
|---------|-------------|---------|
| `default` | `logging` and `v1-compat` | `tracing-subscriber` |
| `full` | Every feature below except `full-v2`, `oauth`, `simd` and `skills` — one switch for prototyping and tests | The features it lists |
| `full-v2` | `full` without `v1-compat`: a build that speaks only the 2026-07-28 protocol | The features it lists |
| `v1-compat` | The MCP 2025-11-25 session lifecycle: `initialize`, HTTP sessions, and SSE resumability with `Last-Event-ID` | (no extra deps) |
| `composition` | Compose multiple MCP servers into one streamable-HTTP endpoint | (via `streamable-http`) |
| `http` | HTTP transport primitives (Hyper server) | `hyper`, `hyper-util`, `bytes` |
| `http-client` | Async HTTP client (reqwest, rustls backend) | `reqwest` |
| `jwt-auth` | JWT validation of bearer tokens (RS256, JWKS) | `jsonwebtoken` (aws-lc-rs backend) + `http-client` |
| `logging` | Structured logging via the `tracing` ecosystem | `tracing-subscriber` |
| `macros` | Attribute proc macros (`#[mcp_tool]`, `#[mcp_server]`, `#[mcp_prompt]`) | `pmcp-macros` + `schema-generation` |
| `mcp-apps` | `ChatGPT` Apps / MCP-UI / SEP-1865 interactive UI types | (no extra deps) |
| `oauth` | OAuth 2.0 CLI helper for local token flows | `webbrowser`, `dirs`, `rand` + `http-client` |
| `rayon` | Parallel iterator support for batch operations | `rayon` |
| `resource-watcher` | File-system watcher for MCP resource notifications | `notify`, `glob-match` |
| `schema-generation` | Generate JSON Schema from Rust types | `schemars` |
| `schema-validation` | JSON Schema validation of tool input and output | `jsonschema` |
| `simd` | SIMD-optimized JSON parsing (code-only, uses target-feature detection) | (no extra deps) |
| `skills` | Agent Skills (SEP-2640) served as resources, with a prompt fallback | `serde_yaml` |
| `sse` | Server-Sent Events streaming transport | `bytes` + `http-client` |
| `streamable-http` | HTTP streaming transport with SSE and Axum integration | `hyper`, `hyper-util`, `hyper-rustls`, `rustls`, `axum`, `tower`, `tower-http`, `futures-util`, `bytes`, `ring`, `zeroize` |
| `testing` | Conformance helpers in `pmcp::testing` | (no extra deps) |
| `validation` | JSON Schema and struct-level validation | `schema-validation` + `garde` |
| `websocket` | WebSocket transport via `tokio-tungstenite` | `tokio-tungstenite` |

### Choosing features

Most deployments need one transport plus optional auth and validation. A
Cloudflare Workers or Lambda HTTP server typically wants
`streamable-http + jwt-auth + validation + macros`; a desktop assistant that
speaks stdio only needs the defaults plus `macros` and `schema-generation`; a
browser-facing server wants `websocket + validation`. Turn on `full` during
local prototyping and narrow the list before you ship.

### Transport notes

Feature flags divide cleanly along transport lines. `http` gives you the raw
Hyper primitives for custom server wiring; `streamable-http` layers Axum,
Tower middleware, and SSE framing on top for the common case of a production
HTTP MCP endpoint (DNS rebinding protection, CORS, security headers are all
built in). `sse` is a lighter-weight option when you only need server-push
streaming without the full Axum router. `websocket` is native tungstenite for
long-lived browser-facing connections. `composition` lets you merge several
`Server` instances under one `streamable-http` endpoint so a single process
can publish tools from multiple subsystems without per-subsystem HTTP
plumbing.

### Authentication notes

`jwt-auth` and `oauth` are additive: `jwt-auth` validates incoming bearer
tokens against the RSA keys in the issuer's JWKS, and `oauth` ships a desktop
CLI flow that obtains and refreshes tokens for clients. Both sit on top of
`http-client` (reqwest) which you can also enable on its own for plain
outbound HTTP calls from handlers.

### HTTP authentication and sessions

When a server has an `AuthProvider` (`ServerBuilder::auth_provider`), the
streamable HTTP server authenticates every request: `POST`, `GET` and
`DELETE`. A request without credentials gets `401` unless the provider's
`is_required()` returns `false`. Every other transport follows the same rule for
every request. Stdio carries no credential: `ServerBuilder::trust_local` lets in
whoever started the process. A `ToolAuthorizer` (`ServerBuilder::tool_authorizer`)
decides each tool call from a caller with an identity. While one is set, a
caller without an identity is refused every tool.

An HTTP session belongs to the caller that opened it. Another caller that sends
its session ID gets `404`, and a `Last-Event-ID` replays events only from the
caller's own session. The `X-PMCP-*` identity headers are ignored unless you
call `ServerBuilder::trust_proxy_identity_headers()`, and a configured
`AuthProvider` still wins over them. Trust them only behind a proxy that
authenticates callers and overwrites those headers.

## Learn More

- **API docs:** <https://docs.rs/pmcp>
- **Book:** <https://paiml.github.io/pmcp/book/> — architecture, transport
  selection, OAuth flows, and deployment recipes.
- **Course:** <https://paiml.github.io/pmcp/course/> — hands-on exercises
  covering tools, prompts, resources, and the full MCP protocol lifecycle.
- **Repository:** <https://github.com/paiml/rust-mcp-sdk> — issues, PRs,
  changelog, and examples directory with dozens of runnable MCP servers.
- **TypeScript parity:** pmcp tracks the reference TypeScript MCP SDK closely;
  wire-level messages are compatible, so a pmcp server works with any
  TypeScript client and vice versa.

## License

MIT
