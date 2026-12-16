//! Graceful shutdown with `GET` SSE session streams open (#462).
#![cfg(all(
    feature = "streamable-http",
    feature = "v1-compat",
    not(target_arch = "wasm32")
))]

use pmcp::server::axum_router::{concurrent_router, router};
use pmcp::Server;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, Mutex};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(5);

struct Running {
    base: String,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

fn server() -> Server {
    Server::builder()
        .name("session-stream-shutdown")
        .version("1.0.0")
        .build()
        .expect("server builds")
}

async fn serve(app: axum::Router) -> Running {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("binds");
    let base = format!("http://{}/", listener.local_addr().expect("address"));
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = stopped.await;
            })
            .await
    });
    Running { base, stop, task }
}

/// Initialize a session and open its `GET` stream.
async fn open_stream(client: &reqwest::Client, base: &str) -> reqwest::Response {
    let init = client
        .post(base)
        .header("accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0.0" }
            }
        }))
        .send()
        .await
        .expect("initialize answers");
    let session = init.headers()["mcp-session-id"].clone();
    let _ = init.bytes().await;
    let stream = timeout(
        LIMIT,
        client
            .get(base)
            .header("accept", "text/event-stream")
            .header("mcp-session-id", session)
            .header("mcp-protocol-version", "2025-11-25")
            .send(),
    )
    .await
    .expect("opening a stream must not wait for the server mutex")
    .expect("stream opens");
    assert_eq!(stream.status(), 200);
    stream
}

async fn assert_ends(mut stream: reqwest::Response) {
    timeout(LIMIT, async {
        while let Ok(Some(_)) = stream.chunk().await {}
    })
    .await
    .expect("the session stream must end");
}

#[tokio::test]
async fn shutdown_finishes_after_closing_session_streams() {
    let server = Arc::new(server());
    let running = serve(concurrent_router(server.clone())).await;
    let client = reqwest::Client::new();
    let first = open_stream(&client, &running.base).await;
    let second = open_stream(&client, &running.base).await;

    running.stop.send(()).expect("server is running");
    let mut task = running.task;
    assert!(
        timeout(Duration::from_millis(300), &mut task)
            .await
            .is_err(),
        "control: open streams hold the shutdown until they are closed"
    );

    server.close_session_streams();
    assert_ends(first).await;
    assert_ends(second).await;
    timeout(LIMIT, task)
        .await
        .expect("shutdown must finish")
        .expect("server task")
        .expect("serve result");
}

#[tokio::test]
async fn a_stream_opened_after_closing_ends_at_once() {
    let server = Arc::new(server());
    let running = serve(concurrent_router(server.clone())).await;
    server.close_session_streams();
    assert_ends(open_stream(&reqwest::Client::new(), &running.base).await).await;
    running.task.abort();
}

#[tokio::test]
async fn streams_of_a_mutex_wrapped_server_close() {
    let server = Arc::new(Mutex::new(server()));
    let running = serve(router(server.clone())).await;
    let stream = open_stream(&reqwest::Client::new(), &running.base).await;

    timeout(LIMIT, server.lock())
        .await
        .expect("an open stream must not hold the server mutex")
        .close_session_streams();
    assert_ends(stream).await;
    running.task.abort();
}
