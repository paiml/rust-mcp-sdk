//! Graceful shutdown of an HTTP server whose clients hold SSE streams open.
//!
//! Adds a `/healthz` route and, on Ctrl-C, ends the open streams so that Axum
//! can finish. Without the two `close_*` calls, shutdown would wait for every
//! connected client to leave.
//!
//! Run: `cargo run --example s56_graceful_shutdown --features full`

use pmcp::server::axum_router::concurrent_router;
use pmcp::Server;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Arc::new(
        Server::builder()
            .name("graceful-shutdown")
            .version("1.0.0")
            .build()?,
    );
    let app =
        concurrent_router(server.clone()).route("/healthz", axum::routing::get(|| async { "ok" }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    println!("Listening on http://{}", listener.local_addr()?);

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            println!("Closing open streams");
            server.close_session_streams();
            server.close_subscription_streams();
        })
        .await?;
    println!("Shutdown complete");
    Ok(())
}
