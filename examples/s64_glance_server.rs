//! Glances: small summaries a phone shows as home-screen widgets.
//!
//! A server offers a glance with `.glance(..)`. The SDK then lists it as a
//! `glance://` resource, checks each descriptor against the contract before it
//! is sent, and marks the list as shared and each read as private. The
//! contract is `docs/glance/contract-v1.md`.
//!
//! This example offers two glances beside an ordinary tool-less server, asks
//! for them the way a phone does (one request, no `initialize`), and prints
//! what each widget size would show.
//!
//! Run with: `cargo run --example s64_glance_server --features glance,streamable-http,http-client`
//!
//! Add `-- --serve 127.0.0.1:8791` to keep it listening instead. The bearer
//! token is the user's name, so `Authorization: Bearer alice` is alice.

use async_trait::async_trait;
use pmcp::server::auth::{AuthContext, AuthProvider};
use pmcp::server::glance::{
    plan, Delta, Direction, Gauge, Glance, GlanceDescriptor, GlanceRow, GlanceSize, GlanceStatus,
    Headline, Sentiment,
};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::types::protocol::{
    ProtocolVersion, LATEST_PROTOCOL_VERSION, PROTOCOL_VERSION_2026_07_28,
};
use pmcp::Server;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::Mutex;

/// A stand-in for real sign-in: the bearer token is the user's name.
struct NameIsToken;

#[async_trait]
impl AuthProvider for NameIsToken {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        let name = header
            .and_then(|h| h.strip_prefix("Bearer "))
            .filter(|name| !name.is_empty())
            .ok_or_else(|| pmcp::Error::authentication("a bearer token is required"))?;
        Ok(Some(AuthContext::new(name)))
    }
}

/// A listening queue: a number, and the next few episodes as rows.
fn queue() -> Glance {
    Glance::new("queue", "Listening queue", |extra| async move {
        // The glance is for whoever is signed in.
        let user = extra.auth_context().map(|auth| auth.subject.clone());
        let episodes: &[(&str, &str, &str)] = match user.as_deref() {
            Some("alice") => &[
                ("Learning Rust, ep. 41", "Ownership in practice", "38 min"),
                ("The Changelog, ep. 612", "Shipping on Fridays", "52 min"),
                ("Oxide and Friends", "Debugging the debugger", "71 min"),
            ],
            _ => &[("Software Unscripted", "Parsers all the way down", "64 min")],
        };
        let mut glance = GlanceDescriptor::new("Listening queue")
            .status(GlanceStatus::Ok)
            .as_of_now()
            .ttl_seconds(900)
            .open("https://podcasts.example/queue")
            .headline(
                Headline::new(episodes.len().to_string())
                    .unit("eps")
                    .label("saved to listen to")
                    .delta(
                        Delta::new("+1")
                            .direction(Direction::Up)
                            .sentiment(Sentiment::Neutral),
                    ),
            )
            // The phone offers this as the first message of the chat a tap opens.
            .prompt("What should I listen to next from my queue?");
        for (title, subtitle, length) in episodes {
            glance = glance.row(GlanceRow::new(*title).subtitle(*subtitle).value(*length));
        }
        Ok(glance)
    })
    .description("What is next in your queue")
    .sizes([GlanceSize::Small, GlanceSize::Medium, GlanceSize::Large])
}

/// A status board: the server writes the summary, because only it knows that
/// twenty-six findings mean "2 problems".
fn health() -> Glance {
    Glance::new("health", "Environment health", |_extra| async {
        Ok(GlanceDescriptor::new("dev environment")
            .status(GlanceStatus::Problem)
            .as_of_now()
            .ttl_seconds(300)
            .headline(Headline::new("2").label("problems, 5 to watch"))
            .gauge(Gauge::new(0.92).label("92%"))
            .series([99.0, 98.5, 99.2, 97.0, 92.0])
            .row(
                GlanceRow::new("builder:alpha")
                    .subtitle("Most recent build failed")
                    .status(GlanceStatus::Problem),
            )
            .row(
                GlanceRow::new("server:timetable")
                    .subtitle("Proxy timing out")
                    .status(GlanceStatus::Problem),
            )
            .row(
                GlanceRow::new("server:ledger")
                    .subtitle("32 errors in 408 requests")
                    .status(GlanceStatus::Watch),
            )
            .footnote("Uptime over the last five hours")
            .prompt("Which problems in my dev environment should I fix first?"))
    })
    .description("Problems in the environment")
}

fn server() -> pmcp::Result<Server> {
    Server::builder()
        .name("glance-example")
        .version("1.0.0")
        // A phone reads a glance with one 2026-07-28 request; the older
        // protocol keeps working for every other client.
        .with_supported_protocol_versions([
            ProtocolVersion(LATEST_PROTOCOL_VERSION.to_string()),
            ProtocolVersion(PROTOCOL_VERSION_2026_07_28.to_string()),
        ])
        .auth_provider(NameIsToken)
        .glance(queue())
        .glance(health())
        .build()
}

/// One request with no `initialize`: what a widget sends on each refresh.
async fn ask(
    url: &str,
    user: &str,
    method: &str,
    mut params: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": PROTOCOL_VERSION_2026_07_28,
        "io.modelcontextprotocol/clientInfo": {"name": "glance-example", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let mut request = reqwest::Client::new()
        .post(url)
        .bearer_auth(user)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", PROTOCOL_VERSION_2026_07_28)
        .header("mcp-method", method);
    if let Some(uri) = params["uri"].as_str() {
        request = request.header("mcp-name", uri);
    }
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    Ok(request.body(body.to_string()).send().await?.json().await?)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let serve = args.iter().position(|arg| arg == "--serve");
    let addr: SocketAddr = match serve.and_then(|at| args.get(at + 1)) {
        Some(addr) => addr.parse()?,
        None => "127.0.0.1:0".parse()?,
    };
    let http = StreamableHttpServer::with_config(
        addr,
        Arc::new(Mutex::new(server()?)),
        StreamableHttpServerConfig::default(),
    );
    let (bound, task) = http.start().await?;
    let url = format!("http://{bound}/");
    if serve.is_some() {
        println!("glances at {url} (bearer token = user name)");
        task.await?;
        return Ok(());
    }

    let list = ask(&url, "alice", "resources/list", json!({})).await?;
    println!(
        "resources/list (the same for every caller, {}):",
        list["result"]["cacheScope"]
    );
    for entry in list["result"]["resources"].as_array().into_iter().flatten() {
        let glance = &entry["_meta"]["io.pmcp/glance"];
        println!(
            "  {}  {}  sizes {}",
            entry["uri"], glance["title"], glance["sizes"]
        );
    }

    for (user, uri) in [
        ("alice", "glance://queue"),
        ("bob", "glance://queue"),
        ("alice", "glance://health"),
    ] {
        let read = ask(&url, user, "resources/read", json!({"uri": uri})).await?;
        let text = read["result"]["contents"][0]["text"]
            .as_str()
            .ok_or("no glance in the answer")?;
        let glance = GlanceDescriptor::from_text(text)?;
        println!(
            "\n{uri} for {user} ({} bytes, kept for {} s):",
            text.len(),
            read["result"]["ttlMs"].as_u64().unwrap_or(0) / 1000
        );
        for size in GlanceSize::ALL {
            let shown = plan(&glance, size);
            let number = shown.headline.as_ref().map_or("-", |h| h.value.as_str());
            println!(
                "  {size:<16} shows {:<40} headline {number}, {} rows",
                shown.shown().join(", "),
                shown.rows.len()
            );
        }
    }

    let gone = ask(
        &url,
        "alice",
        "resources/read",
        json!({"uri": "glance://gone"}),
    )
    .await?;
    println!(
        "\nglance://gone: error {} ({})",
        gone["error"]["code"], gone["error"]["message"]
    );
    task.abort();
    Ok(())
}
