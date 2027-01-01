# Chapter 12.18: Glances — Phone Widgets from an MCP Server

A glance is a small summary of a user's account that a phone shows as a
home-screen or lock-screen widget: the next episodes in a listening queue, the
number of problems in an environment, today's weather. The person sees it
without opening a chat. A tap opens the AI chat they chose, with the server's
connector, so they can go from looking to working.

Your server decides what the glance says. The PMCP Glance apps for iPhone and
Android draw it in the phone's own widget format. Nothing from your server runs
on the phone: a glance is data, not HTML.

> Glances are a PMCP extension, not part of the MCP specification. The names
> under `io.pmcp/` are provisional and may change if the idea is accepted into
> the protocol. Today the phone apps work with servers hosted on pmcp.run.

## What a glance is on the wire

A glance is an ordinary MCP resource:

- its URI is `glance://<name>` and its MIME type is
  `application/vnd.pmcp.glance+json`;
- its entry in `resources/list` carries `_meta["io.pmcp/glance"]` with a title,
  a description and the widget sizes it suits. The entry is the same for every
  caller, so the phone can show a catalog before the person picks one;
- `resources/read` returns a **descriptor**: a small JSON document for the
  signed-in caller.

The full rules are in
[`docs/glance/contract-v1.md`](https://github.com/paiml/rust-mcp-sdk/blob/main/docs/glance/contract-v1.md).
The SDK applies them for you.

## Adding a glance

Turn on the `glance` feature (it is part of `full`) and register a glance on
the server builder:

```rust,ignore
use pmcp::server::glance::{Glance, GlanceDescriptor, GlanceRow, GlanceSize, Headline};
use pmcp::Server;

let queue = Glance::new("queue", "Listening queue", |extra| async move {
    // The glance is for whoever is signed in.
    let user = extra.auth_context().map(|auth| auth.subject.clone());
    let episodes = load_queue(user.as_deref()).await?;

    let mut glance = GlanceDescriptor::new("Listening queue")
        .as_of_now()
        .ttl_seconds(900)
        .open("https://podcasts.example/queue")
        .headline(Headline::new(episodes.len().to_string()).unit("eps"))
        .prompt("What should I listen to next from my queue?");
    for episode in episodes.iter().take(6) {
        glance = glance.row(GlanceRow::new(&episode.title).value(&episode.length));
    }
    Ok(glance)
})
.description("What is next in your queue")
.sizes([GlanceSize::Small, GlanceSize::Medium, GlanceSize::Large]);

let server = Server::builder()
    .name("podcasts")
    .version("1.0.0")
    .glance(queue)
    .build()?;
```

`.glance(..)` works on both `Server::builder()` and `ServerCoreBuilder`, and
beside your own `.resources(..)` handler: glance entries are listed first, and
every URI outside `glance://` still goes to your handler.

The builder does the rest:

| The SDK does | Why |
|---|---|
| Lists each glance first, on the first page only | pmcp.run reads the first page to build its catalog |
| Marks the list `public` for 5 minutes (MCP 2026-07-28) | one cached list can serve every user |
| Marks each read `private`, for the descriptor's `ttlSeconds` | a shared cache must never show one user's glance to another |
| Checks every descriptor before it is sent | a phone must never receive one it cannot draw |
| Fails `build()` on a bad name, title or size list, or a repeated name | a server should not start with a glance a phone cannot address |

If your function returns a descriptor that breaks the contract, the caller gets
a plain internal error and the reasons go to your log (target `pmcp.glance`).
Text that is only too long is cut on the phone; the SDK logs a warning.

## The descriptor

A descriptor has a `title` and at least one of a headline, a gauge or a row.

| Part | What it is | Limits |
|---|---|---|
| `title` | names the glance | 28 characters |
| `status` | `ok`, `watch`, `problem` or `unknown`; tints the widget | |
| `asOf` | when the data was true (RFC 3339 with a zone) | shown at home-screen sizes |
| `ttlSeconds` | how long the phone may keep it | at least 60; default 900 |
| `open` | an https link a tap may open | |
| `prompt` | the first message of the chat a tap opens | 240 characters; no word starting with `@` |
| `headline` | one big value, with a unit, a label and a change | value 9, unit 6 |
| `gauge` | a share from 0 to 1, with a label | label 8 |
| `series` | 2 to 48 numbers, drawn as a small line | |
| `rows` | up to 6 lines: title, subtitle, value, status, image, link | 4 images at most |
| `footnote` | one line under the large size | 60 characters |

The whole descriptor must fit in 4096 bytes. Unknown keys are refused, so a
typing mistake is an error and not a silently missing part.

**Write the summary on the server.** A phone widget cannot decide that
twenty-six findings mean "2 problems". Put the conclusion in the headline and
the status, and the detail in the rows.

## Text and links from a feed or a user

A descriptor that breaks one rule is not sent at all, so the widget stays
empty. That is the right answer to a programming fault, and the wrong one when
a single podcast feed has a link with credentials in it, or six long links
take the descriptor over its 4096 bytes. Three helpers keep one bad value from
emptying the widget:

```rust,ignore
use pmcp::server::glance::{cut, is_https_link, limits, GlanceDescriptor, GlanceRow};

let mut glance = GlanceDescriptor::new("Listening queue").as_of_now();
for episode in episodes.iter().take(6) {
    // Cut the way the phone does, so nothing is cut later.
    let row = GlanceRow::new(cut(&episode.title, limits::TEXT));
    let linked = match &episode.link {
        Some(link) if is_https_link(link) => row.clone().open(link),
        _ => row.clone(),
    };
    // Left out, with the reasons, when the descriptor would no longer pass.
    if glance.try_row(linked).is_err() {
        let _ = glance.try_row(row);
    }
}
```

Text over its limit is cut on the phone and is not a fault. The SDK logs it at
`debug` (target `pmcp.glance`); `GlanceDescriptor::check()` returns it as a
warning, so a test can hold that nothing is cut.

## A server with other resources

A server with only glances has its list marked as shared on MCP 2026-07-28. A
server that also has its own resource handler is left unmarked, because only
you know whether that handler lists the same resources for every caller. When
it does, say so:

```rust,ignore
.glances(Glances::new().add(queue).shared_list())
```

## What each size shows

Six sizes exist: `small`, `medium` and `large` on the home screen, and
`lockRectangular`, `lockCircular` and `lockInline` on the lock screen. Each
shows a fixed part of the descriptor; for example the small size shows the
headline with the gauge or the line, and the medium size adds three rows.
`pmcp::server::glance::plan` computes exactly what a size shows, by the same
rules as both phone apps:

```rust,ignore
use pmcp::server::glance::{plan, GlanceSize};

for size in GlanceSize::ALL {
    println!("{size}: {}", plan(&descriptor, size).shown().join("+"));
}
```

## Checking a server

```bash
cargo pmcp test glance https://my-server.example/mcp
```

The command lists the server's glances, reads each one as the signed-in user,
and checks the list entry, the descriptor, the order of the list and the cache
hints. For each glance it prints what every size would show. `--strict` turns
warnings into failures. It works on any MCP server, built with this SDK or not.

## Protocol version

A phone widget has a few seconds to refresh, so it reads a glance with one
request and no `initialize`. That needs MCP 2026-07-28. Serve it beside the
older protocol:

```rust,ignore
.with_supported_protocol_versions([
    ProtocolVersion(LATEST_PROTOCOL_VERSION.to_string()),
    ProtocolVersion(PROTOCOL_VERSION_2026_07_28.to_string()),
])
```

See [Chapter 12.17](ch12-17-migrating-to-mcp-2026-07-28.md) for what that
changes. Glances also read correctly on 2025-11-25; only the cache hints are
missing there.

## A removed glance

A person may have a widget for a glance your server no longer offers. The
server answers that read with JSON-RPC error `-32602` and the URI in
`error.data.uri`, and the phone shows "no longer available". A glance that
failed for another reason answers `-32603`, and the phone keeps the last good
copy.

## Example

`examples/s64_glance_server.rs` offers two glances, reads them the way a phone
does and prints what each size shows:

```bash
cargo run --example s64_glance_server --features glance,streamable-http,http-client
```
