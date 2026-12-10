# Changelog

All notable changes to the `mcp-preview` crate will be documented in this file.

The format is based on [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [0.4.0] - Unreleased

The preview host now runs widgets the way Claude and ChatGPT do: in a sandboxed
frame that talks to the host only by `postMessage`. To get the 0.3.x behaviour
back, start the preview with `cargo pmcp preview --unsandboxed-widget` (or set
`PreviewConfig.widget_sandbox = false`).

### Changed (breaking)

- **Widgets are sandboxed by default.** The widget iframe carries
  `sandbox="allow-scripts"`, so widget code runs with an opaque origin and
  reaches the host by `postMessage` only. A widget that read or called into its
  parent window directly worked in 0.3.x and fails now, as it does in a real
  host.
- **`PreviewConfig` gained the public field `widget_sandbox`** (default `true`).
  Code that builds `PreviewConfig` with a struct literal must add the field, or
  use `..PreviewConfig::default()`.
- **CORS is limited to `/assets` and `/wasm`.** The preview no longer sends
  permissive CORS headers on its other routes.
- **The host page, `/api/*`, `/api/auth/*`, `/api/mcp` and `/ws` answer only
  requests addressed to this preview's own loopback address, with the port it
  bound.** The request's `Host` must be `127.0.0.1`, `localhost` or `[::1]` with
  that port; anything else gets `403`, whether or not the request carries an
  `Origin`. A request that does carry an `Origin` must also come from that same
  address, or it gets `403` as a cross-origin request. So a page on another
  site, including one whose DNS name was rebound to 127.0.0.1 (DNS rebinding),
  cannot drive the API or reach the authorization the proxy forwards to the MCP
  server, and neither can the sandboxed widget itself (`Origin: null`). One
  consequence: a preview reached through a port forward on a different port, or
  under another host name, is now refused. Open it at the loopback address and
  port it printed.
- **`ui/openLink` from a widget opens only `http` and `https` URLs**, as real
  hosts do. Any other URL (`javascript:`, `data:`, `file:`, `blob:`, `mailto:`,
  or a relative URL) is refused with a JSON-RPC error, and nothing is opened.
  The host opens the normalized URL, not the widget's raw string.
- **`ToolCallResult` is `#[non_exhaustive]` and gains `is_error`**, serialized as
  `isError` and omitted when false. The type lives in the crate-private `proxy`
  module, so it was never constructible from outside the crate; the visible
  change is the `/api/tools/call` body, which now carries `isError: true` when
  the server flags a tool-level failure. `success` still means that the
  transport succeeded: it is `true` for any JSON-RPC success envelope, including
  one carrying `isError: true`.

### Added

- `PreviewConfig.widget_sandbox`, reported to the host page as
  `widget_sandbox` in the `/api/config` body.
- `PreviewServer::bind`, which binds the preview (port `0` picks a free port),
  returns the real address and the serve future, and writes nothing to stdout,
  so an automated runner can own its output.
- An automation API on the host page (`previewRuntime.automation`) with
  `since(seq)`, `entries(seq)`, `pending()`, `lastT()`, `lastSeq()`,
  `epoch()`, `now()`, `modelContext()` and `hostCallsDone()`, for test drivers
  that read the bridge log. `since` is
  exclusive: it returns entries with `seq` greater than the cursor.
  `entries(seq)` returns the same slice without message bodies.
  `hostCallsDone()` counts the host tool runs that have finished (the run
  button, a scenario's `ui_open` or `model_turn`), so a driver knows when a
  host call is done, whether or not it loaded a new widget.
- A **Model Context** tab showing the latest `ui/update-model-context` state the
  widget sent, with its timestamp.
- Host responses to the widget are logged alongside requests, each entry with
  `seq`, `t` and `epoch`, so a log reader can pair a request with its answer.
- String-id handling in the bundled widget runtime: a host request carrying a
  string id is answered with the same string id, and a response whose id
  matches none of the widget's own pending requests is ignored.
- The bundled widget runtime gains `App.updateModelContext` and the `onSend`
  and `onModelContext` hooks.
- A tool result's `isError` is forwarded to the widget, so it can tell a failed
  tool call from a successful one.

### Fixed

- A server's error text now reaches the widget, both from a JSON-RPC error and
  from an `isError` result. Before, the server's own text was lost.
- Strings from the MCP server under test are rendered as text wherever the host
  page displays them: tool and resource names and descriptions, a resource's
  `mimeType` and `_meta` keys in the Protocol tab, tool results and error text
  in the network and event logs, and OAuth error text. They are no longer
  inserted as HTML. Before, several Dev Tools and picker views inserted them as
  HTML, so a hostile server could run script in the host page despite the
  widget sandbox. This covers the page's markup sinks; the one server-fed value
  that reaches a navigation sink, the OAuth authorization endpoint, is covered
  by the next entry.
- The OAuth sign-in opens the authorization endpoint only when it parses as an
  absolute `http` or `https` URL. Any other endpoint (`javascript:`, `data:`,
  `file:`, or a relative or unparsable string) is refused with an `authError`
  event in the Events panel, and nothing is opened; the check runs before any
  PKCE state is generated. Before, the endpoint, which `cargo pmcp preview`
  takes from the MCP server's own OIDC discovery document when no
  `--oauth-issuer` is given, was joined to the query and passed to
  `window.open`, so a hostile server could run script in a sign-in popup that
  has the preview's origin. The PKCE parameters are now merged into the
  endpoint's own query, so an endpoint that already carries one (for example a
  tenant or policy parameter) keeps it.
- A tool the host runs itself (the run button, a scenario's `ui_open` or
  `model_turn`) now passes `isError: true` in its
  `ui/notifications/tool-result` when the server flagged the result, as the
  widget-initiated path already did. The key is omitted when the result is not
  an error.
