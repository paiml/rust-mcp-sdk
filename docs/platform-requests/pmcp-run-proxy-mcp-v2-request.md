# Change request: MCP 2026-07-28 (v2) support in the pmcp.run proxy

**From:** PMCP SDK
**To:** pmcp.run platform team
**Date:** 2026-12-23
**Status:** draft for discussion
**Affects:** `amplify/functions/mcp-proxy-rust/src/main.rs` (and the CORS policy `oauth-proxy` mirrors)

In this note **v1** means protocol revision `2025-11-25` and earlier, and **v2** means `2026-07-28`.

## Summary

Clients have started speaking v2. Claude Code now sends `server/discover` first, and the proxy
logs it as a failure:

```
jsonrpc_method=server/discover  client_type=claude-code  success=false  server_id=forecast-coach
```

Two things are needed for v2 clients to work end to end through pmcp.run:

1. **Servers opt in.** This is an SDK-side change, one builder call per server. We own it.
2. **The proxy carries v2 correctly.** Today it has no v2 handling. This note asks for that.

Without the proxy changes, opting a server in would make things worse for some clients: the
discovery cache would hand v2 clients a v1-shaped answer.

## How this was established

By reading `mcp-proxy-rust/src/main.rs` in the pmcp-run working tree (last commit to the file
`6e3fa0076`, 2026-12-15) and the SDK source at `pmcp` 2.27.1. Line numbers below refer to that
file.

**Nothing here was run against a deployed proxy.** API Gateway configuration, the authorizer
Lambda and `oauth-proxy` were not reviewed, so CORS or header rules set there may add to or
override what is listed.

## What a v2 request looks like

There is no `initialize` and no session id. Every request declares its version itself, in three
headers and in `params._meta`:

```http
POST /mcp
MCP-Protocol-Version: 2026-07-28
Mcp-Method: tools/call
Mcp-Name: forecast_series
Content-Type: application/json

{"jsonrpc":"2.0","id":7,"method":"tools/call",
 "params":{"name":"forecast_series","arguments":{},
  "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
           "io.modelcontextprotocol/clientInfo":{"name":"claude-code","version":"x"},
           "io.modelcontextprotocol/clientCapabilities":{}}}}
```

Rules the SDK server enforces, each answered with HTTP 400 when broken:

- `MCP-Protocol-Version` and `Mcp-Method` are required on every v2 request.
- `Mcp-Method` must equal the body's `method`.
- `Mcp-Name` is required on `tools/call`, `prompts/get` (`params.name`), `resources/read`
  (`params.uri`) and `tasks/get|update|cancel` (`params.taskId`), and must equal that value.
- All three `_meta` keys above are required.

So the proxy must pass these headers through unchanged and must not rewrite `method` or the name.

A successful `server/discover` result:

```json
{"protocolVersion":"2026-07-28",
 "capabilities":{"tools":{"listChanged":true}},
 "serverInfo":{"name":"forecast-coach","version":"0.3.2"},
 "supportedVersions":["2025-11-25","2026-07-28"]}
```

Every v2 result also carries `resultType`, and the list results carry `ttlMs` and `cacheScope`
(`"private"` or `"public"`). A v1 result has none of these.

A runnable reference server and client are in the SDK: `examples/s47_v2_stateless_mrtr.rs` and
`examples/s48_v2_mrtr_client.rs`.

## Requested changes

### A. Needed for v2 to work correctly

**A1. Make the discovery cache version-aware** (`discovery_cache_key`, line 1059; use at 4436)

- **Today:** `tools/list`, `resources/list` and `prompts/list` are cached for 300 s under
  `server_id|team_id|method`.
- **Problem:** once a server serves both versions, whichever client warms the entry decides what
  everyone gets. A v2 client receives a v1 result with no `resultType`, `ttlMs` or `cacheScope`,
  which is not a valid v2 result. A cache hit also skips the server's v2 header checks.
- **Minimum fix:** add the protocol version to the key. Treat a request as v2 when it carries
  `Mcp-Method`; use the `MCP-Protocol-Version` value, or `v1` when absent.
- **Better fix for v2 entries:** honour the server's own hints. Cache only when `cacheScope` is
  `"public"`, for `min(ttlMs, 300 s)`. The SDK default is `"private"`, which means "do not share
  across callers", and this cache is shared across callers. That makes v2 list calls reach the
  Lambda unless the server author marks them public, so tell us if that cost is a problem.

**A2. Forward the v2 headers on the `remote_http` path** (line ~3269)

- **Today:** only `x-amzn-trace-id`, `mcp-session-id` and `accept` are forwarded to an external
  server. On the way back only `content-type` and `mcp-session-id` are kept.
- **Problem:** a v2 request loses its required headers, so a v2-capable external server answers
  400.
- **Fix:** also forward `mcp-protocol-version`, `mcp-method` and `mcp-name`.
- The hosted Lambda path needs no change: `should_forward_header` (line 251) already passes every
  header that is not `x-pmcp-*`.

**A3. Allow the v2 headers in CORS** (`CORS_ALLOW_HEADERS`, line 3714)

- **Today:** `Authorization, Content-Type, mcp-session-id, mcp-protocol-version`.
- **Problem:** a browser client's preflight for `Mcp-Method` or `Mcp-Name` is refused.
- **Fix:** add `mcp-method, mcp-name`. The comment says `oauth-proxy` mirrors this constant, so it
  needs the same edit.

**A4. Decide how `server/discover` is treated before authentication** (line 3828)

- **Today:** `initialize` and `notifications/initialized` pass when the authorizer returns an
  error, so a client can learn the server's capabilities and then log in.
- **Question for you:** `server/discover` is the v2 equivalent and returns the same information.
  We suggest giving it the same exemption, so v1 and v2 clients behave alike. If you would rather
  answer 401 and let the client start OAuth from there, that also conforms; we only ask that it is
  a decision and not an accident.

### B. Observability

**B1. Do not count an unsupported `server/discover` as an error** (line 4560)

- **Today:** any JSON-RPC error in a 2xx body sets `success=false`, adds `ErrorCount` and logs a
  warning.
- **Problem:** a v1-only server correctly answers `-32601` to `server/discover`, and the client
  falls back to `initialize`. This is the entry in the summary. It will keep appearing for every
  server not yet opted in.
- **Fix:** classify `server/discover` + `-32601` as an unsupported probe, not a failure. A
  separate counter would show how many clients are asking for v2.

**B2. Read client identity from `_meta`** (lines 3794 to 3830, 3899)

- **Today:** `clientInfo`, protocol version and capabilities are read from `initialize` params,
  then remembered per `mcp-session-id`.
- **Problem:** v2 has neither. Detection falls back to User-Agent, and the protocol version is
  not logged.
- **Fix:** on a v2 request read `params._meta["io.modelcontextprotocol/clientInfo"]`,
  `…/protocolVersion` and `…/clientCapabilities`. They are present on every request, so no session
  cache is needed.

**B3. Count v2 connections** (`build_emf_lines`, `is_initialize`)

- **Today:** `ConnectionCount` is emitted on `initialize` only.
- **Problem:** v2 clients never send it, so they disappear from the connection metric.
- **Suggestion:** emit it on a successful `server/discover` too, and add the protocol version as
  a field. Note that a v2 client is allowed to skip `server/discover`, so this undercounts.

**B4. Apply branding to `server/discover`** (`enrich_initialize_response`, line 4676)

- **Today:** icons and `websiteUrl` are injected into `result.serverInfo` on `initialize`.
- **Fix:** do the same for a successful `server/discover`; `result.serverInfo` has the same shape.

### C. Limits to state, not to build now

**C1. `subscriptions/listen`.** In v2 this is a POST that returns a long-lived event stream. The
proxy already answers `GET /mcp` with 405 because a buffered Lambda cannot stream (line 3688), but
this POST would be forwarded and held until timeout. Please refuse it in the proxy the same way
until streaming exists.

**C2. Scheduled tests.** `mcp-tester-lambda` should move to `mcp-tester` 0.9 or later so the
scheduled runs can cover both versions.

## What already works

- Request headers reach hosted Lambdas unchanged.
- HTTP 400 answers from the server pass through with their status.
- A cached response has its JSON-RPC `id` rewritten to the caller's (line 4708).

## What the SDK side will do

1. `cargo pmcp test conformance` gains `--dual-run` and `--fail-on-era-findings`, which
   `mcp-tester` already has. They run the suite under both versions and compare.
2. `cargo pmcp test check` reports which protocol versions a server serves.
3. A new check that the v2 headers and CORS survive a deployed endpoint, so A2 and A3 can be
   verified from outside.
4. forecast-coach opts in on dev first, as the test server for this work. Its own Lambda wrapper
   has the same CORS gap as A3 and will be fixed with it.
5. We will confirm how an SDK server that offers no subscriptions answers `subscriptions/listen`,
   for C1.

## Suggested order

1. B1, which removes today's false errors and needs no server change.
2. A1, A2, A3, A4 on dev.
3. forecast-coach opts in on dev; both sides run the dual-version check through the dev proxy.
4. B2, B3, B4.
5. Prod, then the remaining servers opt in one at a time.

## Acceptance checks

Against a dev server that has opted in:

- `server/discover` with v2 headers returns 200 with `supportedVersions` containing both versions,
  and is logged `success=true`.
- `tools/list` sent as v2 returns `resultType`, `ttlMs` and `cacheScope`, including straight
  after a v1 client has called `tools/list`.
- `tools/list` sent as v1 after a v2 call still returns the v1 shape.
- An `OPTIONS` preflight asking for `mcp-method, mcp-name` is allowed.
- A v2 `tools/call` with `Mcp-Name` different from `params.name` returns 400 from the server.
- A v1 client (`initialize`, session id) behaves exactly as before.

Against a server that has not opted in:

- `server/discover` returns `-32601` and adds nothing to `ErrorCount`.

## Questions for the platform team

1. A4: exempt `server/discover` from authentication like `initialize`, or answer 401?
2. A1: is "cache v2 list results only when the server marks them public" acceptable, given the
   extra Lambda invocations?
3. Is any CORS or header filtering done in API Gateway or the authorizer that this note misses?
4. Do any hosted servers rely on the proxy's session cache in a way v2 would break?
