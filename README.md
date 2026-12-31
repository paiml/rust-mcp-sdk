# pmcp: a Rust SDK for the Model Context Protocol
<!-- QUALITY BADGES START -->
[![Quality Gate](https://img.shields.io/badge/Quality%20Gate-passing-brightgreen)](https://github.com/paiml/rust-mcp-sdk/actions/workflows/quality-badges.yml)
[![TDG Score](https://img.shields.io/badge/TDG%20Score-0.000.00-red)](https://github.com/paiml/rust-mcp-sdk/actions/workflows/quality-badges.yml)
[![Complexity](https://img.shields.io/badge/Complexity-clean-brightgreen)](https://github.com/paiml/rust-mcp-sdk/actions/workflows/quality-badges.yml)
[![Technical Debt](https://img.shields.io/badge/Tech%20Debt-00h-brightgreen)](https://github.com/paiml/rust-mcp-sdk/actions/workflows/quality-badges.yml)
<!-- QUALITY BADGES END -->

[![CI](https://github.com/paiml/rust-mcp-sdk/actions/workflows/ci.yml/badge.svg)](https://github.com/paiml/rust-mcp-sdk/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/pmcp.svg)](https://crates.io/crates/pmcp)
[![Documentation](https://docs.rs/pmcp/badge.svg)](https://docs.rs/pmcp)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://github.com/paiml/rust-mcp-sdk/blob/main/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.91.0-orange.svg)](https://github.com/paiml/rust-mcp-sdk/blob/main/Cargo.toml)

The [Model Context Protocol](https://modelcontextprotocol.io) (MCP) lets an AI
application call tools, read resources and fetch prompts that another program
serves. pmcp implements both sides of it in Rust: servers that expose tools,
resources and prompts, and clients that connect to them. It speaks MCP over
stdio, streamable HTTP and WebSocket, and builds for WebAssembly.

This repository is a workspace. Besides the `pmcp` crate it holds `cargo-pmcp`,
a command-line tool that scaffolds, tests and deploys servers, and ready-made
servers that are configured instead of programmed.

New in 2.28: [glances](#glances-your-server-on-the-phones-home-screen), which
put a summary from your server on a phone's home screen.

## Install

pmcp 2.28 needs Rust 1.91.0 or later. Add it with the features you use:

```toml
[dependencies]
pmcp = { version = "2.28", features = ["schema-generation"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
schemars = "1"
```

The default features are `logging` and `v1-compat`. Every transport and
integration is behind its own feature, listed in the crate documentation on
[docs.rs](https://docs.rs/pmcp). The `full` feature turns on all the common
ones, which is convenient for trying things out.

## A first server

This server offers one tool, `add`, and talks to its client over stdio. The
tool's JSON schema is generated from `AddArgs`.

```rust no_run
use pmcp::ServerBuilder;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, JsonSchema)]
struct AddArgs {
    /// The first number.
    a: f64,
    /// The second number.
    b: f64,
}

#[tokio::main]
async fn main() -> pmcp::Result<()> {
    let server = ServerBuilder::new()
        .name("adder")
        .version(env!("CARGO_PKG_VERSION"))
        .tool_typed("add", |args: AddArgs, _extra| async move {
            Ok(json!({ "sum": args.a + args.b }))
        })
        .build()?;
    server.run_stdio().await
}
```

Build it with `cargo build`, then register the binary as a stdio server in an
MCP client such as Claude Desktop or Claude Code.

## Other ways in

**Servers from configuration.** Three binaries serve MCP without any Rust code
of yours. Each is installed with `cargo install` and started with a
configuration file.

| Binary | Serves | Example configuration |
|--------|--------|-----------------------|
| `pmcp-sql-server` | SQLite, Postgres, MySQL or Athena, from `--config` and `--schema` | [sqlite-explorer.toml](https://github.com/paiml/rust-mcp-sdk/blob/main/crates/pmcp-sql-server/examples/sqlite-explorer.toml) |
| `pmcp-openapi-server` | Any HTTP API described by OpenAPI, from `--config` | [london-tube.toml](https://github.com/paiml/rust-mcp-sdk/blob/main/crates/pmcp-openapi-server/examples/london-tube.toml) |
| `pmcp-workbook-server` | An Excel workbook compiled into a bundle, from `--bundle-dir` | see its [README](https://github.com/paiml/rust-mcp-sdk/blob/main/crates/pmcp-workbook-server/README.md) |

From a checkout of this repository, the SQL example runs like this:

```bash
cargo install pmcp-sql-server
sqlite3 /tmp/pmcp-sqlite-explorer.db < crates/pmcp-sql-server/examples/sqlite-explorer.sql
pmcp-sql-server \
  --config crates/pmcp-sql-server/examples/sqlite-explorer.toml \
  --schema crates/pmcp-sql-server/examples/sqlite-explorer.sql
```

**cargo-pmcp.** The `cargo pmcp` subcommand creates and runs projects:

```bash
cargo install cargo-pmcp
cargo pmcp new my-workspace                    # a workspace for one or more servers
cd my-workspace
cargo pmcp add server calc --template calculator
cargo pmcp dev --server calc                   # build it and serve it over HTTP (port 3000)
cargo pmcp test check http://localhost:3000    # protocol checks against a running server
```

`cargo pmcp new NAME --kind sql-server` (or `openapi-server`, `workbook-server`)
creates a crate around one of the configured servers instead. Other subcommands
deploy servers, preview MCP Apps widgets, load-test and run security checks; the
[cargo-pmcp README](https://github.com/paiml/rust-mcp-sdk/blob/main/cargo-pmcp/README.md)
lists them all.

## Transports

| Transport | Feature | Example |
|-----------|---------|---------|
| stdio | none (always available) | `s01_basic_server`, `c01_client_initialize` |
| Streamable HTTP, server and client | `streamable-http` | `t04_streamable_http_stateful`, `t06_streamable_http_client` |
| WebSocket | `websocket` | `t01_websocket_transport` |
| Server-sent events (client) | `sse` | `t03_sse_optimized` |
| WebAssembly | `wasm` | [docs/WASM_TARGETS.md](https://github.com/paiml/rust-mcp-sdk/blob/main/docs/WASM_TARGETS.md) |

The streamable HTTP server runs with or without sessions. Its Axum router adds
DNS rebinding protection, CORS and security headers.

## Authentication

A server authenticates callers with an `AuthProvider`, set with
`ServerBuilder::auth_provider`. With one configured:

- A provider whose `is_required()` returns `true` (the default) lets no request
  through without an identity, on any transport. Return `false` if anonymous
  callers are allowed.
- Over HTTP, `POST`, `GET` and `DELETE` all authenticate the caller before they
  touch a session or a tool, and answer `401` to a caller who is not let in.
- Over WebSocket with `Server::run`, a client signs in with the `Authorization`
  header of the handshake, and the connection closes when that login expires.
  `EnhancedWebSocketServer` does the same when it has the provider too
  (`with_auth_provider`) and is asked for the `caller` of each request.
- Over WebSocket, `with_allowed_origins` names the web pages that may connect, and
  every other one is answered `403`, with or without a provider. By default these
  are the pages of the address and port the server listens on (for loopback also
  `localhost`, `127.0.0.1` and `[::1]`), and none when it listens on every address.
- Stdio carries no credential. `ServerBuilder::trust_local` lets whoever started
  the process in.
- A session belongs to the caller who opened it. Every other caller gets `404`
  for it, and `Last-Event-ID` replays only events of that session. Anonymous
  callers, where allowed, share one identity: each can use the others' sessions.
- A `ToolAuthorizer`, set with `ServerBuilder::tool_authorizer`, is asked before
  every tool call: direct, task-augmented and as a workflow step. A caller with
  no identity is refused.

`X-PMCP-*` identity headers are ignored unless the server opts in with
`ServerBuilder::trust_proxy_identity_headers()`. Opt in only when the server sits
behind a proxy that sets those headers and clients cannot reach the server
directly; [docs/proxy-contract.md](https://github.com/paiml/rust-mcp-sdk/blob/main/docs/proxy-contract.md)
describes what the proxy must guarantee.

The `jwt-auth` feature validates JSON Web Tokens. A token must name the
configured issuer in `iss` and the configured audience in `aud`; an AWS Cognito
access token, which has no `aud`, is matched by its `client_id`. An empty
configured audience is a configuration error. Every decision is logged as a
`tracing` event with target `mcp.auth`, without credentials. The examples
`s59_auth_sessions` to `s62_auth_tool_authorizer` show each rule against a live
server. Report vulnerabilities as described in
[SECURITY.md](https://github.com/paiml/rust-mcp-sdk/blob/main/SECURITY.md).

## Protocol versions

pmcp negotiates MCP `2025-11-25`, `2025-06-18`, `2025-03-26` and `2024-11-05`
with every client. That is the session-based protocol, called v1 in this
repository.

MCP `2026-07-28` (v2) is stateless and opt-in. A server accepts it after
`ServerBuilder::with_supported_protocol_versions(...)` lists it next to a v1
version, and answers each request in the era that request uses, so v1 and v2
clients can share one server. A client asks for it with
`ClientBuilder::with_protocol_version(...)`. The
[migration chapter](https://paiml.github.io/rust-mcp-sdk/book/ch12-17-migrating-to-mcp-2026-07-28.html)
of the book covers the differences, and
[docs/v1-sunset-policy.md](https://github.com/paiml/rust-mcp-sdk/blob/main/docs/v1-sunset-policy.md)
says how long v1 stays.

## Glances: your server on the phone's home screen

A person who uses an MCP server through a chat has to open the chat, pick the
connector and ask, even for a question they ask every morning. A **glance**
answers that question on the phone itself: a home-screen or lock-screen widget
that shows the next episodes in a listening queue, the number of problems in an
environment, or today's forecast. A tap opens the AI chat the person chose,
with your connector and a first message your server wrote, so they go from
looking to working.

```text
phone widget ──(one request, about every 15 min)──▶ your MCP server
     ▲                                                   │
     └──── a small JSON descriptor: title, headline, ◀───┘
           status, rows, prompt

tap ──▶ Claude or ChatGPT, with your connector
```

Your server decides what the glance says; the PMCP Glance apps for iPhone and
Android draw it with the phone's own widget toolkit. A glance is data, not
HTML: nothing from your server runs on the phone. On the wire it is an
ordinary MCP resource, `glance://<name>`, so no new protocol method is needed.

Adding one takes a function and one builder call (feature `glance`, part of
`full`):

```rust ignore
use pmcp::server::glance::{Glance, GlanceDescriptor, GlanceRow, Headline};

let queue = Glance::new("queue", "Listening queue", |extra| async move {
    // The glance is for whoever is signed in.
    let episodes = load_queue(extra.auth_context()).await?;
    let mut glance = GlanceDescriptor::new("Listening queue")
        .as_of_now()
        .headline(Headline::new(episodes.len().to_string()).unit("eps"))
        .prompt("What should I listen to next from my queue?");
    for episode in episodes.iter().take(6) {
        glance = glance.row(GlanceRow::new(&episode.title).value(&episode.length));
    }
    Ok(glance)
})
.description("What is next in your queue");

let server = pmcp::Server::builder()
    .name("podcasts")
    .version("1.0.0")
    .glance(queue)
    .build()?;
```

The SDK does the rest:

- lists the glance first in `resources/list`, the same for every user, so a
  phone can show a catalog before anyone picks one;
- checks every descriptor against the
  [glance contract](https://github.com/paiml/rust-mcp-sdk/blob/main/docs/glance/contract-v1.md)
  before it is sent, so a phone never receives one it cannot draw;
- on MCP `2026-07-28`, marks the list as shared and each read as private to
  the signed-in user, so a cache never shows one person's glance to another;
- tells you what each of the six widget sizes will show
  (`pmcp::server::glance::plan`).

Check a running server, built with this SDK or not:

```bash
cargo pmcp test glance https://my-server.example/mcp
```

Try it: `cargo run --example s64_glance_server --features full`.

**Status.** Glances are a PMCP extension, not part of the MCP specification,
and the names under `io.pmcp/` may change if the idea is accepted into the
protocol. The phone apps are in development and work with servers hosted on
pmcp.run. Read more in the
[glances chapter](https://paiml.github.io/rust-mcp-sdk/book/ch12-18-glances.html)
of the book.

## Workspace crates

| Crate | What it is |
|-------|------------|
| `pmcp` | The SDK: protocol types, client, server and transports |
| `pmcp-macros` | The `#[mcp_tool]`, `#[mcp_prompt]` and `#[mcp_server]` attributes (feature `macros`) |
| `pmcp-macros-support` | Helpers shared by the macros and their tests |
| `cargo-pmcp` | The `cargo pmcp` command |
| `mcp-tester` | A command-line tester for any MCP server |
| `mcp-preview` | A browser preview for MCP Apps widgets |
| `pmcp-widget-utils` | Widget loading for MCP Apps |
| `pmcp-tasks` | Task stores for MCP Tasks |
| `pmcp-server` | An MCP server with tools for pmcp developers |
| `pmcp-agent` | An agent loop that acts as an MCP client |
| `pmcp-team-servers` | Reference servers for small agent teams |
| `pmcp-package` | The portable package format for agents and teams |
| `pmcp-code-mode` | Validation and execution of scripts submitted to Code Mode |
| `pmcp-code-mode-derive` | The derive macro for Code Mode |
| `pmcp-server-toolkit` | The library behind the configured servers |
| `pmcp-sql-server` | The configured SQL server |
| `pmcp-toolkit-postgres` | Postgres connector for the toolkit |
| `pmcp-toolkit-mysql` | MySQL connector for the toolkit |
| `pmcp-toolkit-athena` | Athena connector for the toolkit |
| `pmcp-openapi-server` | The configured OpenAPI server |
| `pmcp-workbook-server` | The configured workbook server |
| `pmcp-workbook-compiler` | Compiles an Excel workbook into a bundle |
| `pmcp-workbook-runtime` | Runs a compiled workbook bundle |
| `pmcp-workbook-dialect` | The rules a workbook must follow |
| `pmcp-cfn-renderer` | Renders AWS CloudFormation templates for deployment |

## Examples

The [examples directory](https://github.com/paiml/rust-mcp-sdk/tree/main/examples)
holds runnable programs; its
[README](https://github.com/paiml/rust-mcp-sdk/blob/main/examples/README.md)
describes them. An example that needs a feature says so, and `cargo` refuses
to run it without that feature.

```bash
cargo run --example s01_basic_server                                # a stdio server
cargo run --example c01_client_initialize                           # a client
cargo run --example s16_typed_tools --features schema-generation    # typed tools
cargo run --example s59_auth_sessions --features full               # authentication
cargo run --example s47_v2_stateless_mrtr --features full           # a v2 server
cargo run --example s64_glance_server --features full               # phone widgets
cargo run -p pmcp-agent --example s50_standalone_vs_sampled         # an agent loop
cargo run -p pmcp-team-servers --example doc_review_team --features runtime
```

To test a running server from outside, install the tester:

```bash
cargo install mcp-tester
mcp-tester test http://localhost:8080
```

## Documentation

- API reference: [docs.rs/pmcp](https://docs.rs/pmcp)
- The pmcp book: [paiml.github.io/rust-mcp-sdk/book](https://paiml.github.io/rust-mcp-sdk/book/)
- The pmcp course: [paiml.github.io/rust-mcp-sdk/course](https://paiml.github.io/rust-mcp-sdk/course/)
- Changes in each release: [CHANGELOG.md](https://github.com/paiml/rust-mcp-sdk/blob/main/CHANGELOG.md)

## Contributing

Issues and pull requests are welcome at
[github.com/paiml/rust-mcp-sdk](https://github.com/paiml/rust-mcp-sdk). Before
opening a pull request, run:

```bash
make quality-gate
```

It checks formatting, runs Clippy, builds the documentation and runs the tests.
`make readme-contract` checks this README against the code.

## License

MIT. See [LICENSE](https://github.com/paiml/rust-mcp-sdk/blob/main/LICENSE).
