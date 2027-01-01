//! Glances: small, server-written summaries a phone shows as widgets.
//!
//! A glance lets a user see the state of an account (a listening queue, an
//! environment's health, the weather) on a phone's home screen or lock screen
//! without opening a chat and calling a tool. The server fills named slots (a
//! headline number, a gauge, a line, a few rows); each phone lays them out its
//! own way for each widget size. There is no layout language.
//!
//! The contract is `docs/glance/contract-v1.md` in the SDK repository. In
//! short:
//!
//! - A glance is an MCP resource, `glance://<name>`, with MIME type
//!   [`GLANCE_MIME_TYPE`].
//! - Its `resources/list` entry carries `_meta["io.pmcp/glance"]` and is the
//!   same for every caller.
//! - `resources/read` returns a [`GlanceDescriptor`] as JSON text, for the
//!   signed-in caller.
//!
//! The key names are provisional: they stay under `io.pmcp/` until the idea
//! is proposed to the MCP specification.
//!
//! # Offering a glance
//!
//! ```rust,no_run
//! use pmcp::server::glance::{Glance, GlanceDescriptor, GlanceRow, Headline};
//! use pmcp::Server;
//!
//! # fn main() -> pmcp::Result<()> {
//! let server = Server::builder()
//!     .name("podcasts")
//!     .version("1.0.0")
//!     .glance(
//!         Glance::new("queue", "Listening queue", |extra| async move {
//!             // What to show for this caller.
//!             let user = extra.auth_context().map(|auth| auth.subject.clone());
//!             let _ = user;
//!             Ok(GlanceDescriptor::new("Listening queue")
//!                 .as_of_now()
//!                 .ttl_seconds(900)
//!                 .headline(Headline::new("3").unit("eps").label("saved to listen to"))
//!                 .row(GlanceRow::new("Learning Rust, ep. 41").subtitle("next up"))
//!                 .prompt("What should I listen to next from my queue?"))
//!         })
//!         .description("What is next in your queue"),
//!     )
//!     .build()?;
//! # let _ = server;
//! # Ok(())
//! # }
//! ```
//!
//! The SDK then answers `resources/list` and `resources/read` for the glance,
//! checks every descriptor against the contract before it is sent, sets the
//! cache hints protocol 2026-07-28 carries, and keeps the glance entries ahead
//! of the server's other resources.
//!
//! # Text and links that come from somewhere else
//!
//! A descriptor that breaks one rule is not sent at all. When titles, links or
//! images come from a feed or a user, keep one bad value from emptying the
//! widget: cut text with [`cut`], test a link with [`is_https_link`], and add
//! rows with [`GlanceDescriptor::try_row`], which leaves out a row that does
//! not fit and says why.
//!
//! # What the SDK guarantees, and what it cannot
//!
//! - A descriptor that breaks the contract is never sent: the caller gets an
//!   error and the reasons go to the server's log (target `pmcp.glance`).
//! - The list entry is built only from what was registered, so it cannot
//!   differ between callers.
//! - The SDK cannot know whether the server is deployed where a phone can
//!   sign in. The first release of the phone apps works with servers hosted on
//!   pmcp.run.

mod contract;
mod descriptor;
mod plan;
mod registry;

pub use contract::{check_text, check_value, cut, is_https_link, limits, GlanceReport};
pub use descriptor::{
    Delta, Direction, Gauge, GlanceDescriptor, GlanceRow, GlanceSize, GlanceStatus, Headline,
    Sentiment,
};
pub use plan::{plan, GlancePlan};
pub(crate) use registry::finalize_glance_resources;
pub use registry::{
    is_glance_name, Glance, GlanceResources, Glances, GLANCE_DEFAULT_TTL_SECONDS,
    GLANCE_LIST_TTL_MS, GLANCE_META_KEY, GLANCE_MIME_TYPE, GLANCE_URI_SCHEME,
};
