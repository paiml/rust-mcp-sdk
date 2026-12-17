//! A server with code mode, for load tests (`make perf`): OpenAPI, or SQL with
//! `PERF_SQL=1`.

#[path = "../support/targets.rs"]
mod targets;

use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), targets::AnyError> {
    let address = std::env::var("PERF_ADDR").unwrap_or_else(|_| "127.0.0.1:8099".into());
    let server = match std::env::var_os("PERF_SQL") {
        Some(_) => targets::sql_server()?,
        None => targets::openapi_server().await?,
    };
    let server = Arc::new(tokio::sync::Mutex::new(server));
    let config = StreamableHttpServerConfig::default();
    let (address, task) = StreamableHttpServer::with_config(address.parse()?, server, config)
        .start()
        .await?;
    println!("listening on http://{address}");
    Ok(task.await?)
}
