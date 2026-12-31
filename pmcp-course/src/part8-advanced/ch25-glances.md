# Glances: Phone Widgets from Your Server

A person who uses your MCP server through a chat has to open the chat, pick the
connector and ask, even for a question they ask every morning. A **glance**
answers that question on the phone's home screen. Your server writes a small
summary; the PMCP Glance app for iPhone or Android draws it as a widget and
refreshes it about every fifteen minutes. A tap opens the AI chat the person
chose, where your tools are available for the real work.

Glances are a PMCP extension, not part of the MCP specification, and today the
phone apps work with servers hosted on pmcp.run. The working example is
`examples/s64_glance_server.rs`; the rules are in `docs/glance/contract-v1.md`.

## Learning Objectives

By the end of this chapter, you will be able to:

- Explain what a glance is on the wire: a `glance://` resource with a shared
  list entry and a per-user descriptor.
- Add a glance to a server with `.glance(..)` and say what the builder does for
  you.
- Choose what goes in the headline, the status and the rows, and say why the
  server writes the summary.
- Predict what each of the six widget sizes shows.
- Check a running server with `cargo pmcp test glance`.

## The idea in one picture

```text
phone widget ──(one request, every ~15 min)──▶ your server
     ▲                                             │
     │        descriptor: title, headline,         │
     └──────── status, rows, prompt ◀──────────────┘

tap ──▶ the chat app the person chose, with your connector and your prompt
```

The widget never runs code from your server. It receives a JSON descriptor and
draws it with the phone's own widget toolkit. That is why a glance is safe to
show on a lock screen and cheap to refresh.

## Your first glance

Turn on the `glance` feature (part of `full`):

```rust,ignore
use pmcp::server::glance::{Glance, GlanceDescriptor, GlanceStatus, Headline};

let health = Glance::new("health", "Environment health", |_extra| async {
    let report = check_environment().await?;
    Ok(GlanceDescriptor::new("dev environment")
        .status(if report.problems > 0 { GlanceStatus::Problem } else { GlanceStatus::Ok })
        .as_of_now()
        .ttl_seconds(300)
        .headline(Headline::new(report.problems.to_string()).label("problems"))
        .prompt("Which problems in my dev environment should I fix first?"))
})
.description("Problems in the environment");

let server = pmcp::Server::builder()
    .name("env-admin")
    .version("1.0.0")
    .glance(health)
    .build()?;
```

Three things are worth noticing.

1. **The name is an address.** `health` becomes `glance://health`. A person's
   widget keeps asking for that URI, so do not rename a glance lightly.
2. **The function gets the caller.** `extra.auth_context()` tells you who is
   signed in. Two people reading the same glance get different descriptors.
3. **The summary is yours.** The headline says "2 problems", not twenty-six raw
   findings. A widget cannot work that out, and should not try.

## What the builder does for you

- Lists the glance in `resources/list`, first and on the first page, with a
  title, description and sizes that are the same for every caller.
- Marks the list as shared and each read as private, so a cache between the
  phone and your server never shows one person's glance to another.
- Checks every descriptor against the contract before sending it. A descriptor
  that breaks a rule is not sent; the reasons go to your log.
- Fails `build()` when a name, title or size list is wrong, or a name repeats.

## Designing a descriptor

Think from the smallest size up. The lock-screen sizes show almost nothing: one
value, or one short line. So:

- put the one number or word that matters in `headline.value` (9 characters);
- set `status` so the widget can be tinted without being read;
- use `rows` for the next few items, most important first (6 at most);
- write a `prompt` that is the natural next question (240 characters, no
  `@name`: the phone adds the connector's name itself).

Text over its limit is cut on the phone with `…`, and the SDK logs a warning.
A descriptor over 4096 bytes, or with a key the contract does not know, is
refused.

| Size | Shows |
|---|---|
| `small` | headline, with the gauge or the line |
| `medium` | headline, gauge, 3 rows (4 without a headline or gauge) |
| `large` | headline, gauge, line, up to 6 rows, footnote |
| `lockRectangular` | headline and a caption |
| `lockCircular` | the gauge, or the headline value |
| `lockInline` | "title: value" on one line |

## Checking your work

```bash
cargo run --example s64_glance_server --features full -- --serve 127.0.0.1:8791
cargo pmcp test glance http://127.0.0.1:8791/ --api-key alice
```

The first command serves the example's two glances (the bearer token is the
user's name); without `-- --serve` it prints what each size shows and exits.
The second, in another terminal, checks any running server: the list entries, each descriptor, the
order of the list and the cache hints. Run it before each deploy; add
`--strict` in CI.

## Exercises

1. Add a third glance, `weather`, to the example. Use a gauge for the chance of
   rain and rows for the next three hours. Predict what `lockCircular` shows,
   then run the example to check.
2. Make the headline value twelve characters long. What does the checker say,
   and what does the small size show?
3. Return a descriptor with an `http://` link in `open`. What does the caller
   receive, and where do the reasons appear?
4. Remove a glance and read its URI. Which error code comes back, and how can a
   phone tell it from a server fault?

## Quiz

1. Why is the `resources/list` entry the same for every caller, while the
   descriptor is not?
2. Which protocol version lets a widget read a glance with one request, and
   why does that matter on a phone?
3. Where should "26 findings" become "2 problems": on the server or on the
   phone? Why?
4. A descriptor's title is 40 characters long. Is it refused?
