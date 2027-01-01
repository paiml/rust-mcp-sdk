# To the iOS and Android glance teams: contract revision 2

From the SDK team, 2026-12-31. This applies once the SDK change with glance
support is merged; nothing is released yet.

## What you need to do

1. Replace your copy of the reference checker and cases with the ones in the
   SDK repository, folder `tests/glance-conformance/`:
   - `reference/glance.js` (revision 2; your `conformance/reference/glance.js`
     is revision 1),
   - `cases.json` (84 plans, 66 refusals, 3 warning cases). iOS: this replaces
     `contract-cases.json` (48 plans, 47 refusals).
2. Read a glance as a resource, not as a tool result (details below).
3. Apply the six rule changes below. Each has cases in `cases.json`.

The contract text is `docs/glance/contract-v1.md`. Its section "Changes in
revision 2" lists the same points.

## A glance is now a resource

- `resources/list` returns each glance as `glance://<name>` with MIME type
  `application/vnd.pmcp.glance+json`. The entry's `_meta["io.pmcp/glance"]` holds
  `{v, title, description?, sizes}`. The list is the same for every user, and
  glance entries are first, on the first page.
- `resources/read` with that URI returns one content item whose `text` is the
  descriptor JSON.
- On MCP 2026-07-28 both are single requests with no `initialize`. The read
  carries `cacheScope: "private"` and `ttlMs` equal to `ttlSeconds × 1000`
  (900 000 when the descriptor has no `ttlSeconds`).

## Rule changes in revision 2

1. **`prompt` is at most 240 characters** (it was 280), and a longer one is
   refused, not cut. The phone adds a space and `@name`; keep the name at 38
   characters or fewer so the total stays within the 280 that Android spike 028
   tested.
2. **`prompt` may not contain a word that starts with `@`.** The phone adds the
   connector's name; the server must not.
3. **`asOf` must be RFC 3339 with a zone, on a real date.** It is shown at the
   three home-screen sizes only, and appears in `shown` as `asOf`.
4. **Row counts are fixed**: medium shows 3 rows with a headline or gauge,
   otherwise 4; large shows 5 with a line, otherwise 6.
5. **Every text that gets a warning is cut in the plan**, with `…` as the last
   character: title 28, headline value 9, unit 6, delta text 10, gauge label 8,
   row value 10, other texts 60, the lock-screen inline line 40.
6. **A list where an object is expected is refused** (for example
   `"headline": []`).

## Errors to handle

| The server answers | Meaning | The widget should |
|---|---|---|
| JSON-RPC `-32602` with `error.data.uri` (HTTP 400 on 2026-07-28) | this glance no longer exists | show "no longer available" and stop refreshing it |
| JSON-RPC `-32603` (HTTP 200) | the server failed, or produced an invalid glance | keep the last good copy and try again later |
| HTTP 401 with `WWW-Authenticate` | the token is missing or expired | refresh the token; sign in again if that fails |

`-32002` is not sent on 2026-07-28. If you matched on it, match on `-32602`
with `data.uri` instead.

## What is not proven yet

These were tested against an SDK server on a local machine. Nothing has been
run through the pmcp.run proxy or on a phone with this revision.
