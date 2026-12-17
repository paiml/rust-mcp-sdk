//! A server that requires authentication, for load tests.
//!
//! It accepts any `Authorization: Bearer <name>` and has one tool, `vault`.
//! For measurement only: a real provider validates the token, see `s61`.
//!
//! Run with: `make perf`, or
//! `cargo run --release --example s63_perf_server --features full` and
//! `cargo pmcp loadtest run http://127.0.0.1:8099 --config benches/loadtest.toml --api-key alice`

#[path = "support/auth_probe.rs"]
mod auth_probe;

use auth_probe::{NameIsToken, Vault};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::Server;
use std::sync::Arc;
use tokio::sync::Mutex;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::var("PERF_ADDR").unwrap_or_else(|_| "127.0.0.1:8099".into());
    let server = Server::builder()
        .name("perf")
        .version("1.0.0")
        .tool("vault", Vault::default())
        .auth_provider(NameIsToken { required: true })
        .build()?;
    let (address, task) = StreamableHttpServer::with_config(
        address.parse()?,
        Arc::new(Mutex::new(server)),
        StreamableHttpServerConfig::default(),
    )
    .start()
    .await?;
    println!("listening on http://{address}");
    Ok(task.await?)
}
