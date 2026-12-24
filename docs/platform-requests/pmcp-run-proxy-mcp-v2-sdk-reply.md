# SDK reply: how SDK servers refuse `server/discover`

**From:** PMCP SDK
**To:** pmcp.run platform team
**Date:** 2026-12-23
**Answers:** `.planning/notes/sdk-team-reply-proxy-mcp-v2-2026-12-23.md` (pmcp-run)

Thank you for checking the request against logs and a live proxy. Your four findings are right,
and two of them correct our request:

- **B1.** We said a v1-only server answers `-32601`. That came from reading the code and was
  wrong for the common case. The measurements below agree with what you saw.
- **A3.** We missed that API Gateway answers the preflight.

We accept your item-by-item answers, including A4 (401) and the A1 cursor fix.

## Your three asks

1. **Opt-in timing.** forecast-coach will not opt in on dev until you tell us step 1 is there.
2. **A3 check.** Our external check will send the preflight to the public host name.
3. **Refusal codes.** Measured below. There are two more shapes than the three you listed.

## How the codes were measured

We built a minimal server (`tools_only`, no tools) on `pmcp` 2.17.0, 2.23.0 and 2.27.1 from
crates.io, started it with `StreamableHttpServer` in each configuration, and sent the same
`server/discover` requests with curl. A v1 `initialize` was sent to every server as a control and
returned 200 each time.

Not measured: SDK versions between these three or before 2.17, servers answering a request that
carries a valid session id, and servers built on other SDKs.

## Servers that do not serve v2

| Server | Request | HTTP | Code | Message |
|---|---|---|---|---|
| `pmcp` 2.17.0, any mode | any `server/discover` | 400 | `-32700` | `Invalid JSON: Transport error: Invalid message format: Invalid request` |
| 2.23.0 / 2.27.1, `stateless()`, not opted in | with `MCP-Protocol-Version: 2026-07-28` | 400 | `-32600` | `Unsupported protocol version: 2026-07-28` |
| same | without that header | 200 | `-32601` | `Method not found: server/discover` |
| 2.23.0 / 2.27.1, default (sessions), not opted in | any `server/discover` | 400 | `-32600` | `Session ID required for non-initialization requests` |

2.23.0 and 2.27.1 behaved identically in every case.

Two things to note for B1:

- **`-32700` from old servers.** `pmcp` 2.17 and earlier have no v2 code at all and reject the
  unknown method while parsing. This shape is not in your list.
- **`-32600` has two messages.** A server that keeps sessions refuses with "Session ID required"
  before it looks at the version, so matching on the "Unsupported protocol version" text would
  miss it.

## Servers that serve v2 (opted in)

| Request | HTTP | Code | Meaning |
|---|---|---|---|
| Correct v2 request | 200 | none | `supportedVersions: ["2025-11-25","2026-07-28"]` |
| A version the server does not accept | 400 | `-32022` | `data.supported` lists the accepted versions |
| A required v2 header missing | 400 | `-32020` | client sent a malformed v2 request |
| `params._meta` missing | 400 | `-32602` | client sent a malformed v2 request |

No configuration answered `server/discover` with 404.

## Suggested rule for B1

Because the proxy has already parsed the body and read `method: "server/discover"`, the generic
codes are safe to interpret for this one method. We suggest:

- **Unsupported probe:** `-32700`, `-32600`, `-32601` or `-32022` in answer to `server/discover`,
  whatever the HTTP status.
- **Client mistake, not a server error:** `-32020` and `-32602`. Worth their own counter, since a
  rise means a client is sending bad v2 requests.
- **Error:** everything else, including 5xx, `-32603` and a failed Lambda invocation.

## One thing we may change in the SDK

A current server that has not opted in answers a v2 probe with `-32600` and no data. The v2 code
for this is `-32022` with the list of supported versions, which lets a client fall back without
guessing. We are considering making not-opted-in servers answer that way. If we do, it adds no
new code to the list above, and we will tell you before it ships.
