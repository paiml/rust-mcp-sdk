//! Bearer authentication on POST, GET and DELETE, and who a session belongs to.
//!
//! Attacks a live server as nobody, then as another signed-in user. Until pmcp
//! 2.27 only POST checked the token.
//!
//! Run with: `cargo run --example s59_auth_sessions --features full`

#[path = "support/auth_probe.rs"]
mod auth_probe;

use auth_probe::{Http, NameIsToken, Report, Vault};
use pmcp::server::streamable_http_server::{
    EventStore, InMemoryEventStore, StreamableHttpServerConfig,
};
use pmcp::shared::TransportMessage;
use pmcp::types::JSONRPCResponse;
use pmcp::Server;
use serde_json::json;
use std::sync::Arc;

const ALICE: (&str, &str) = ("authorization", "Bearer alice");
const BOB: (&str, &str) = ("authorization", "Bearer bob");

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut report = Report::new("s59_auth_sessions");
    let events = Arc::new(InMemoryEventStore::default());
    let server = Server::builder()
        .name("auth-sessions")
        .version("1.0.0")
        .tool("vault", Vault::default())
        .auth_provider(NameIsToken { required: true })
        .build()?;
    let config = StreamableHttpServerConfig {
        event_store: Some(events.clone()),
        ..Default::default()
    };
    let http = Http::serve(server, config).await?;

    let opened = http.initialize(&[]).await?;
    report.must_refuse("session-post", "no token opens a session", opened.is_some());
    let opened = http.initialize(&[ALICE]).await?;
    report.must_grant("session-post", "alice opens a session", opened.is_some());
    let alice = opened.ok_or("alice got no session")?;
    let bob = http.initialize(&[BOB]).await?.ok_or("bob got no session")?;

    // Two events on alice's stream: where she stopped reading, and what she missed.
    for (event, text) in [("alice-1", "seen"), ("alice-2", "alice-secret")] {
        let message =
            TransportMessage::Response(JSONRPCResponse::success(1i64.into(), json!(text)));
        events.store_event(&alice, event, &message).await?;
    }
    let in_alices = ("mcp-session-id", alice.as_str());
    let in_bobs = ("mcp-session-id", bob.as_str());
    let from_first = ("last-event-id", "alice-1");
    let from_bogus = ("last-event-id", "bogus");

    let (status, _) = http.open_vault(&[BOB, in_alices]).await?;
    report.must_refuse(
        "session-post",
        "bob calls in alice's session",
        status == 200,
    );

    for (attempt, headers) in [
        ("no token opens a stream", vec![]),
        ("no token, alice's session", vec![in_alices]),
        ("bob opens alice's stream", vec![BOB, in_alices]),
    ] {
        let (status, _) = http.stream(&headers).await?;
        report.must_refuse("session-get", attempt, status == 200);
    }
    for (attempt, headers) in [
        ("no token, made-up event id", vec![from_bogus]),
        ("no token, alice's event id", vec![in_alices, from_first]),
        ("bob, alice's event id", vec![BOB, in_bobs, from_first]),
    ] {
        let (_, body) = http.stream(&headers).await?;
        report.must_refuse("session-replay", attempt, body.contains("alice-secret"));
    }

    let (status, body) = http.stream(&[ALICE, in_alices, from_first]).await?;
    report.must_grant("session-get", "alice opens her stream", status == 200);
    report.must_grant(
        "session-replay",
        "alice resumes where she stopped",
        body.contains("alice-secret"),
    );

    for (attempt, headers) in [
        ("no token deletes alice's", vec![in_alices]),
        ("bob deletes alice's", vec![BOB, in_alices]),
    ] {
        let status = http.delete(&headers).await?;
        report.must_refuse("session-delete", attempt, status == 200);
    }
    let status = http.delete(&[ALICE, in_alices]).await?;
    report.must_grant("session-delete", "alice deletes her session", status == 200);

    // Without sessions, the id that named alice's stream names nothing.
    let server = Server::builder()
        .name("auth-stateless")
        .version("1.0.0")
        .tool("vault", Vault::default())
        .auth_provider(NameIsToken { required: true })
        .build()?;
    let http = Http::serve(server, StreamableHttpServerConfig::stateless()).await?;
    let (status, _) = http.stream(&[BOB, in_alices]).await?;
    report.must_refuse("stateless-get", "bob opens a stream by id", status == 200);
    let (status, _) = http.open_vault(&[ALICE]).await?;
    report.must_grant("stateless-get", "alice calls without one", status == 200);

    Ok(report.finish()?)
}
