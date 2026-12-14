# Changelog

All notable changes to the `mcp-preview` crate will be documented in this file.

The format is based on [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [0.4.0] - 2026-12-14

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
- **`PreviewConfig` gained the public fields `widget_sandbox`** (default
  `true`), **`frame_width`, `dir` and `synthetic`** (defaults `None`, `None`
  and empty). Code that builds `PreviewConfig` with a struct literal must add
  the fields, or use `..PreviewConfig::default()`.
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
- **Tool input and tool results are sent under the spec names only**,
  `ui/notifications/tool-input` and `ui/notifications/tool-result`, as
  claude.ai and ChatGPT do. 0.3.x also sent each one under a short legacy name
  (`ui/toolInput`, `ui/toolResult`), and the bundled widget runtime maps both
  names to one handler, so a bundled-runtime widget's `ontoolinput` and
  `ontoolresult` ran twice per delivery. Now each delivery posts one tool-input
  and one tool-result message, on the synthetic, server-backed, by-hand and
  ChatGPT-mode paths. A widget that listens only for a short legacy name
  receives nothing in the preview, as on a real host. The bundled `App` still
  accepts the legacy names from other hosts; its alias map is unchanged
  (G-130-R5-01). This covers tool data only.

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
- **Synthetic tool results.** `automation.renderSynthetic(spec)` renders a
  widget (a `ui://` resource or inline HTML) and hands it a tool result, a
  malformed result (sent verbatim) or a loading state (the tool input is
  delivered and the result withheld), without calling any tool. It goes through
  `deliverToolResult`, the same function that delivers a real tool result the
  host ran, so the widget receives the same `ui/notifications/tool-input` and
  `ui/notifications/tool-result` messages. It needs no MCP server.
- **Host environment.** `automation.setEnvironment(env)` and
  `automation.environment()` set and read the frame width and height (CSS
  pixels, 100 to 4096, or `null` to fill the container), the theme and the
  text direction. A change applies to the open widget live, without reloading
  it. The page sizes the frame element, as a host constrains its iframe, so
  the widget's `window.innerWidth` is the width. The host context reports
  the size as `containerDimensions` only when a size is set; with none set,
  the host context is unchanged.
- **Text direction.** The widget document's `<html>` element carries
  `dir="ltr"` or `dir="rtl"`, set when the document is built and changed live
  through the `preview/set-dir` message. A locale whose language is written
  right to left (he, ar, fa, ur) implies `rtl` unless a direction is set; with
  the default locale and no direction the document has no `dir` attribute.
  The locale picker gains four right-to-left options (`he-IL`, `ar-SA`,
  `fa-IR`, `ur-PK`). The direction is not added to the host context, because
  neither the MCP Apps host context nor ChatGPT's `window.openai` defines a
  direction key.
- `PreviewConfig.frame_width` and `PreviewConfig.dir` (with the new
  `TextDirection` enum), reported in the `/api/config` body only when set, and
  `PreviewConfig.synthetic` (a list of the new `SyntheticEntry`, each a
  `label` and the host `spec` to render), reported as `synthetic` only when it
  is not empty. With none of them set, `/api/config` is unchanged.
- **Page controls**: a width selector next to the locale picker (full width,
  320, 390 and 700 px, or a custom value) and an LTR/RTL toggle, both of which
  change the open widget live. The 320, 390 and 700 presets are provisional:
  the widths claude.ai and ChatGPT really give a widget are unmeasured, so a
  widget that fits at 390 here is not proven to fit on a host. A 700 px frame
  is wider than the default preview area (about 582 px in a 1280x900 window),
  and that area then scrolls. The light/dark theme toggle is unchanged.
- **Synthetic-result panel.** When `PreviewConfig.synthetic` is not empty,
  the page lists the entries by label (rendered as text, never as markup) and
  its Deliver button renders the chosen one through
  `automation.renderSynthetic`, the path a `cargo pmcp test run` uses.
- **Server-less start.** With an empty `mcp_url` the preview starts with no
  MCP server: the proxy refuses every server call, including the `/api/mcp`
  bridge, with `no MCP server configured` before any request is built, so no
  network request is made. The page says "No MCP server" instead of showing
  a connection error, lists the widgets from `widgets_dir`, and the startup
  banner reads `MCP Server: none (no MCP server)`.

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
- A tool result the host runs could be delivered into the widget document that
  was being replaced. The frame's window object survived a `srcdoc`
  navigation, so the previous document's queued handshake released the host's
  wait for the new one. (Each load now also gets a fresh frame element; see
  the G-130-R5-02 entry below.) Now the wrapper's first message in every widget
  document is `preview/document-start`, carrying the document's epoch in
  `_meta["pmcp-preview/document-epoch"]`. Tool input and the tool result are
  delivered only after the widget's `ui/initialize` has been answered and its
  App's own `ui/notifications/initialized` has arrived after that document's
  `preview/document-start`: initialize, response, initialized, tool input,
  tool result, the order claude.ai, ChatGPT and the ext-apps spec use. One
  gate, `waitForWidgetHandshake`, applies it to a tool the host runs (the run
  button, a scenario's `ui_open` or `model_turn`), to a synthetic result and
  to a tool run by hand (G-130-R4-01). A widget whose App never completes the
  handshake gets its data after 3 s, and the Events panel shows a
  `handshakeTimeout` event. That includes a widget wrongly detected as
  bringing its own App (its text mentions `_requestHandlers`, but it has no
  App): it gets its data 3 s late instead of at once. If loading the widget
  resource fails, the same 3 s wait now ends with a `handshakeTimeout` event.
- The bundled widget runtime's `App` now sends `ui/notifications/initialized`
  after it receives its `ui/initialize` result, as the ext-apps `App` does. It
  sends none when the host never answers or answers with an error, since there
  is then no host to tell (G-130-R4-01).
- Each widget load gets a fresh `#widget-frame` element, with the same id,
  sandbox, classes and width. Before, the one frame was reused across `srcdoc`
  loads and kept its window object, so a previous widget's late messages (for
  example its answer to `ui/teardown`) passed the host's source check and were
  logged, or acted on, under the next widget's document. Now they never reach
  the bridge log, and every handshake epoch starts with its own
  `preview/document-start`. Before the swap, the old widget is sent
  `ui/teardown` and then a `preview/teardown-flush` message, and the frame is
  replaced when it answers (`preview/teardown-flushed`) or after 250 ms
  (`TEARDOWN_FLUSH_MS`), whichever comes first. So a widget's `ui/teardown`
  handler still runs before its document unloads. A widget that answers costs
  only its reply; a widget that never answers (a blank or crashed document)
  delays each load by up to 250 ms. The first load does not wait. The page
  records the last exchange in `previewRuntime.lastTeardownFlush`
  (`epoch`, `answered`, `waitedMs`) (G-130-R5-02).
- In ChatGPT mode, a falsy `structuredContent` (`0`, `false` or `""`) now
  reaches `window.openai.toolOutput` and the initialize host context's
  `toolOutput` unchanged. Before, `structuredContent || null` turned it into
  `null` (G-130-R5-07).
- Fullscreen can be left. Before, the full-screen widget covered the page,
  including the Display mode select, the only control that left it, so a page
  reload was needed. Now a visible exit control (`#fullscreen-exit`) sits
  above the frame in full screen, and Escape returns to Inline both when the
  host page has focus and when the widget does (the widget's wrapper forwards
  an Escape the widget did not handle). Each path updates the select and
  tells the widget exactly as choosing Inline in the select does
  (G-130-R5-08).
- The README's command lines now name the real CLI, `cargo pmcp preview <URL>`
  (installed with `cargo install cargo-pmcp`), and its flags table matches
  `cargo pmcp preview --help`. Before, it documented a `mcp-preview` binary,
  which this library crate does not ship, and a `--url` flag that does not
  exist (G-130-R5-10).
