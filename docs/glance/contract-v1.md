# Glance contract v1 (revision 3)

A glance is a small, server-written summary that a phone shows as a home-screen or lock-screen
widget. This document is the contract between a server, the phone apps and the tools. The owner
is the PMCP SDK. Key names under `io.pmcp/` are provisional until the idea is proposed to the MCP
specification.

- Executable form: `tests/glance-conformance/reference/glance.js` (`validate`, `plan`).
- Shared cases: `tests/glance-conformance/cases.json`. The Rust implementation
  (`pmcp::server::glance`) and both phone apps test against it.

Revision 2 (2026-12-31) changes what revision 1 left open or got wrong. The descriptor's `v`
stays `1`. See "Changes in revision 3" and "Changes in revision 2" at the end.

## Where a glance lives

- A glance is an MCP resource. URI: `glance://<name>`, where `<name>` is 1 to 64 characters of
  `a-z`, `0-9` and `-`, starting with a letter or digit. MIME type:
  `application/vnd.pmcp.glance+json`.
- Its entry in `resources/list` carries `_meta["io.pmcp/glance"]`:

  ```json
  { "v": 1, "title": "Listening queue", "description": "What is next in your queue",
    "sizes": ["small", "medium", "large"] }
  ```

  `title` is 1 to 28 characters, `description` up to 120, `sizes` a non-empty list of the six
  size names below. Unknown keys are ignored here, so the entry can grow.
- The glance entries are **the same for every caller**, come **before** a server's other
  resources, and are all on the **first page**. pmcp.run reads the list with its own
  credentials and shares the answer between users.
- `resources/read` returns one content item: the descriptor as JSON text, with the glance's URI
  and the MIME type above. The answer is for the signed-in caller only.
- The read works as one stateless POST with a bearer token on protocol `2026-07-28`, and after
  `initialize` on `2025-11-25`.
- On `2026-07-28` the list says `cacheScope: "public"` with a `ttlMs` of at least 1000, and the
  read says `cacheScope: "private"` with `ttlMs` equal to `ttlSeconds` × 1000 (900 000 when the
  descriptor has no `ttlSeconds`).
- A read of a glance the server does not have answers JSON-RPC error `-32602` (invalid
  params) with the URI in `data.uri`. On `2026-07-28` the HTTP status of that answer is 400,
  so the phone must read the body of a 400. It treats this error as "this glance was removed"
  and any other error as "not updated". (`-32002`, the older code for a missing resource, must
  not be sent on protocol `2026-07-28`.)

## The descriptor

```json
{
  "v": 1,
  "title": "dev environment",
  "status": "ok | watch | problem | unknown",
  "asOf": "2026-12-29T16:20:00Z",
  "ttlSeconds": 900,
  "open": "https://…",
  "prompt": "Which problems should I fix first?",
  "headline": { "value": "4", "unit": "", "label": "problems, 22 to watch",
                "delta": { "text": "+2", "direction": "up | down | flat",
                           "sentiment": "good | bad | neutral" } },
  "gauge": { "value": 0.8, "label": "80%" },
  "series": [5, 5, 4, 6, 7],
  "rows": [ { "title": "…", "subtitle": "…", "value": "…", "status": "problem",
              "image": "https://…", "open": "https://…" } ],
  "footnote": "…"
}
```

Required: `v` (the number 1), `title`, and at least one of `headline`, `gauge` or a row.

| Rule | Refused when broken |
|---|---|
| The descriptor text is at most 4096 bytes of UTF-8. A checker given a parsed value measures its compact JSON. | yes |
| Unknown keys, at every level | yes |
| `status` and a row's `status`: one of `ok`, `watch`, `problem`, `unknown` | yes |
| `asOf`: an RFC 3339 date-time with a zone (`Z` or `±hh:mm`), a real calendar date | yes |
| `ttlSeconds`: a whole number, 60 or more | yes |
| `open`, a row's `open` and `image`: `https://`, then a host with no `@` and no space | yes |
| `prompt`: 1 to 240 characters, and no word that starts with `@` | yes |
| `headline.value` and a row's `title`: present and not blank | yes |
| `gauge.value`: a number from 0 to 1 | yes |
| `series`: 2 to 48 numbers | yes |
| `rows`: at most 6; at most 4 rows with an `image` | yes |
| Text longer than its limit (below) | no: cut, with a warning |

Text limits, in characters (Unicode code points): `title` 28, `headline.value` 9,
`headline.unit` 6, `headline.delta.text` 10, `gauge.label` 8, a row's `value` 10, and 60 for
`headline.label`, a row's `title` and `subtitle`, and `footnote`. Text over its limit is cut to
the limit less one character and `…` is added. A text field that is `null` counts as absent; for
every other field `null` is refused.

### The prompt

`prompt` is the server's suggested opening message for the chat a tap opens. The user can
replace it per widget. A server cannot know the name the user gave it in a chat app, so it must
not write an `@name`. The phone adds the connector's name after the prompt, in the way the
chosen chat understands. Where the chat reads an `@name` (ChatGPT), that is a space, `@` and a
name of at most 38 characters: with a 240-character prompt the whole message stays within 280
characters, the longest that was tested in a chat link (Android spike 028). Where an `@name`
from a link stays plain text (Claude), the phone adds a sentence that names the connector. An
over-long prompt is refused, not cut, because a cut question is worse than none.

## What each size shows

Six sizes: `small`, `medium`, `large` (home screen), and `lockRectangular`, `lockCircular`,
`lockInline` (lock screen, one colour). Android implements the three home-screen sizes.
`first row` means the first of `rows` after cutting.

| Size | Shows |
|---|---|
| `small` | Title and `asOf`. The headline. A gauge, or else a line (`series`). With a gauge or a line, the headline's label is dropped. With no headline and no gauge: the first row. With a headline and neither gauge nor line: the first row's title as a caption. |
| `medium` | Title and `asOf`. The headline and the gauge. Rows: 3 when there is a headline or a gauge, otherwise 4. The line only when there are no rows. |
| `large` | Title and `asOf`. The headline, the gauge, the line, the footnote. Rows: 5 when there is a line, otherwise 6. |
| `lockRectangular` | Title. The headline. A caption: the headline's label, or else the first row's title. The gauge only when there is no headline. |
| `lockCircular` | The gauge; or else the headline's value and unit; or else the number of rows. |
| `lockInline` | `title: value unit`, or `title: first row's title` without a headline; cut to 40 characters. |

`asOf` is shown beside the title at the home-screen sizes, as a time or as an age ("4 min ago"),
and not at the lock-screen sizes. An app that shows an age keeps it correct between refreshes.

The number of rows in the table is the most a size shows. An app may leave out rows from the
end when they would be cut off or too small to tap.

### Taps

At the home-screen sizes a widget can have several tap targets: a row with `open`, the chosen
chat's icon, and the rest of the widget, which opens the chat or the glance's own `open`. A tap
on a row with `open` opens that link, whatever chat the user chose. A lock-screen widget has
one tap target.

## Known gaps

- A gauge does not say what it measures at small size ("80%" of what?).
- At `small`, the first row's title under a headline can read as if it explained the number.
- Right-to-left text and very large accessibility text sizes are untested.

## Changes in revision 3

Text only, after both phone apps and two servers used glances. The descriptor, its limits and
the checker's answers are the same; the shared cases change in their revision number only.

1. A tap on a row with `open` opens that link (it was a known gap).
2. A home-screen widget can have several tap targets, at `small` too.
3. `asOf` may be shown as a time of day or as an age.
4. The row counts are the most a size shows; an app may show fewer.
5. The phone names the connector in the way the chosen chat understands, not only as `@name`.

## Changes in revision 2

1. `prompt` is part of the descriptor in the reference checker (it refused it before).
2. `prompt` is at most 240 characters (was 280), is refused when over-long, and must not
   contain an `@name`.
3. `asOf` has a place: the three home-screen sizes. It must be RFC 3339 with a zone; the
   reference checker accepted looser text before.
4. The size table states the row counts the reference checker always used (medium 4 without a
   headline or gauge; large 5 with a line).
5. Every text the checker warns about is now cut in the plan (`headline.unit`,
   `headline.delta.text`, `gauge.label` and a row's `value` were not).
6. A list in place of an object (`"headline": []`) is refused.
7. New: the name rule, the list entry's limits, the cache hints and the error for an unknown
   glance.
