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
- **`/api/*` refuses cross-origin requests with `403`.** A cross-origin page, or
  the sandboxed widget itself (`Origin: null`), cannot drive the preview's API;
  only the host page can.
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
  `since(seq)`, `lastSeq()`, `epoch()` and `now()`, for test drivers that read
  the bridge log. `since` is exclusive: it returns entries with `seq` greater
  than the cursor.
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
