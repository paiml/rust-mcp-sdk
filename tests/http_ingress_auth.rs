//! Every HTTP verb answers to the same authentication, and a session answers
//! only to the caller that opened it.

#![cfg(all(
    feature = "streamable-http",
    feature = "http-client",
    feature = "v1-compat",
    not(target_arch = "wasm32")
))]

use async_trait::async_trait;
use pmcp::server::auth::{AuthContext, AuthProvider};
use pmcp::server::http_middleware::{
    ServerHttpContext, ServerHttpMiddleware, ServerHttpMiddlewareChain, ServerHttpRequest,
};
use pmcp::server::streamable_http_server::{
    EventStore, InMemoryEventStore, StreamableHttpServer, StreamableHttpServerConfig,
};
use pmcp::shared::TransportMessage;
use pmcp::{RequestHandlerExtra, Server, ToolHandler};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

const ALICE: (&str, &str) = ("authorization", "Bearer alice");
const BOB: (&str, &str) = ("authorization", "Bearer bob");

/// `Bearer <name>` is `<name>`; `Bearer <name>@<issuer>` carries an `iss` claim.
struct NameIsToken;

#[async_trait]
impl AuthProvider for NameIsToken {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        let token = header
            .and_then(|h| h.strip_prefix("Bearer "))
            .ok_or_else(|| pmcp::Error::authentication("no token"))?;
        let (subject, issuer) = token.split_once('@').unwrap_or((token, ""));
        let mut context = AuthContext::new(subject);
        if !issuer.is_empty() {
            context.claims.insert("iss".into(), json!(issuer));
        }
        Ok(Some(context))
    }
}

struct WhoAmI;

#[async_trait]
impl ToolHandler for WhoAmI {
    async fn handle(&self, _args: Value, extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        Ok(json!({ "caller": extra.auth_context().map(|c| c.subject.clone()) }))
    }
}

/// The `Last-Event-ID` a client of `session` would resume from.
fn cursor_of(session: &str) -> String {
    format!("cursor-{session}")
}

struct Harness {
    url: String,
    http: reqwest::Client,
    store: Arc<InMemoryEventStore>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Harness {
    async fn start(with_provider: bool, middleware: Option<ServerHttpMiddlewareChain>) -> Self {
        let mut builder = Server::builder()
            .name("ingress-auth")
            .version("1.0.0")
            .tool("whoami", WhoAmI);
        if with_provider {
            builder = builder.auth_provider(NameIsToken);
        }
        let store = Arc::new(InMemoryEventStore::default());
        let config = StreamableHttpServerConfig {
            event_store: Some(store.clone()),
            http_middleware: middleware.map(Arc::new),
            ..Default::default()
        };
        let (addr, task) = StreamableHttpServer::with_config(
            "127.0.0.1:0".parse().unwrap(),
            Arc::new(Mutex::new(builder.build().unwrap())),
            config,
        )
        .start()
        .await
        .unwrap();
        Self {
            url: format!("http://{addr}/"),
            http: reqwest::Client::new(),
            store,
            task,
        }
    }

    async fn post(&self, headers: &[(&str, &str)], body: Value) -> reqwest::Response {
        let mut request = self
            .http
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request.body(body.to_string()).send().await.unwrap()
    }

    async fn initialize(&self, headers: &[(&str, &str)]) -> reqwest::Response {
        self.post(
            headers,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "c", "version": "1"}
            }}),
        )
        .await
    }

    /// Open a session and make one call in it. The call's reply is the event
    /// right after [`cursor_of`] the session.
    async fn open_session(&self, headers: &[(&str, &str)]) -> String {
        let response = self.initialize(headers).await;
        assert_eq!(response.status(), 200);
        let session = response.headers()["mcp-session-id"]
            .to_str()
            .unwrap()
            .to_string();
        let cursor = TransportMessage::Response(pmcp::types::JSONRPCResponse::success(
            0i64.into(),
            json!({}),
        ));
        self.store
            .store_event(&session, &cursor_of(&session), &cursor)
            .await
            .unwrap();
        assert_eq!(self.call_in(&session, headers).await, 200);
        session
    }

    async fn call_in(&self, session: &str, headers: &[(&str, &str)]) -> u16 {
        let mut all = headers.to_vec();
        all.push(("mcp-session-id", session));
        self.post(
            &all,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                   "params": {"name": "whoami", "arguments": {}}}),
        )
        .await
        .status()
        .as_u16()
    }

    /// GET the stream: its status, and what arrives before it goes quiet.
    async fn get(&self, headers: &[(&str, &str)]) -> (u16, String) {
        let mut request = self
            .http
            .get(&self.url)
            .header("accept", "text/event-stream");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let mut text = String::new();
        while let Ok(Ok(Some(chunk))) =
            tokio::time::timeout(Duration::from_millis(500), response.chunk()).await
        {
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
        (status, text)
    }

    async fn delete(&self, headers: &[(&str, &str)]) -> u16 {
        let mut request = self.http.delete(&self.url);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request.send().await.unwrap().status().as_u16()
    }
}

#[tokio::test]
async fn get_and_delete_without_a_token_are_refused() {
    let server = Harness::start(true, None).await;
    let session = server.open_session(&[ALICE]).await;

    for headers in [
        vec![],
        vec![("last-event-id", "bogus")],
        vec![("mcp-session-id", session.as_str())],
    ] {
        let (status, body) = server.get(&headers).await;
        assert_eq!(status, 401, "GET {headers:?}");
        assert!(!body.contains("alice"), "GET {headers:?} leaked: {body}");
    }
    assert_eq!(server.delete(&[("mcp-session-id", &session)]).await, 401);
    assert_eq!(server.call_in(&session, &[ALICE]).await, 200);
}

#[tokio::test]
async fn an_unauthenticated_post_mints_no_session_and_confirms_none() {
    let server = Harness::start(true, None).await;
    let session = server.open_session(&[ALICE]).await;

    let response = server.initialize(&[]).await;
    assert_eq!(response.status(), 401);
    assert!(response.headers().get("mcp-session-id").is_none());
    // The same answer whether or not the session exists.
    assert_eq!(server.call_in(&session, &[]).await, 401);
    assert_eq!(server.call_in("no-such-session", &[]).await, 401);
}

#[tokio::test]
async fn a_session_is_unknown_to_everyone_but_its_opener() {
    let server = Harness::start(true, None).await;
    let session = server.open_session(&[ALICE]).await;
    let in_session = ("mcp-session-id", session.as_str());

    for stranger in [BOB, ("authorization", "Bearer alice@other-issuer")] {
        assert_eq!(server.call_in(&session, &[stranger]).await, 404);
        assert_eq!(server.get(&[stranger, in_session]).await.0, 404);
        assert_eq!(server.delete(&[stranger, in_session]).await, 404);
        let reinitialize = server.initialize(&[stranger, in_session]).await;
        assert_eq!(reinitialize.status(), 404);
    }

    assert_eq!(server.call_in(&session, &[ALICE]).await, 200);
    assert_eq!(server.get(&[ALICE, in_session]).await.0, 200);
    assert_eq!(server.delete(&[ALICE, in_session]).await, 200);
    assert_eq!(server.call_in(&session, &[ALICE]).await, 404);
}

/// Without sessions there is nothing a session id could name, whoever sends it.
#[tokio::test]
async fn a_stateless_server_opens_and_closes_nothing() {
    let closed = Arc::new(AtomicUsize::new(0));
    let seen = closed.clone();
    let server = Server::builder()
        .name("stateless")
        .version("1")
        .auth_provider(NameIsToken)
        .build()
        .unwrap();
    let mut config = StreamableHttpServerConfig::stateless();
    config.on_session_closed = Some(Box::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    let (addr, task) = StreamableHttpServer::with_config(
        ([127, 0, 0, 1], 0).into(),
        Arc::new(Mutex::new(server)),
        config,
    )
    .start()
    .await
    .unwrap();
    let url = format!("http://{addr}/");
    let http = reqwest::Client::new();
    let request = |method| {
        http.request(method, &url)
            .header(BOB.0, BOB.1)
            .header("accept", "text/event-stream")
            .header("mcp-session-id", "alices-id")
            .send()
    };
    assert_eq!(request(reqwest::Method::GET).await.unwrap().status(), 405);
    assert_eq!(
        request(reqwest::Method::DELETE).await.unwrap().status(),
        200
    );
    assert_eq!(closed.load(Ordering::SeqCst), 0);
    task.abort();
}

#[tokio::test]
async fn replay_is_limited_to_the_callers_own_session() {
    let server = Harness::start(true, None).await;
    let alice = server.open_session(&[ALICE]).await;
    server.open_session(&[BOB]).await;
    let alice_cursor = cursor_of(&alice);

    let (status, body) = server
        .get(&[
            ALICE,
            ("mcp-session-id", &alice),
            ("last-event-id", &alice_cursor),
        ])
        .await;
    assert_eq!(status, 200);
    assert!(body.contains("alice"), "resume still works: {body}");
    assert!(!body.contains("bob"), "another session's events: {body}");

    for cursor in [alice_cursor.as_str(), "bogus"] {
        let bob = server.open_session(&[BOB]).await;
        let (status, body) = server
            .get(&[BOB, ("mcp-session-id", &bob), ("last-event-id", cursor)])
            .await;
        assert_eq!((status, body.as_str()), (200, ""), "cursor {cursor}");
    }
}

#[tokio::test]
async fn a_server_without_a_provider_still_streams_resumes_and_deletes() {
    let server = Harness::start(false, None).await;
    let session = server.open_session(&[]).await;
    let cursor = cursor_of(&session);
    let in_session = ("mcp-session-id", session.as_str());

    let (status, body) = server.get(&[in_session, ("last-event-id", &cursor)]).await;
    assert_eq!(status, 200);
    assert!(body.contains("caller"), "resume still works: {body}");
    assert_eq!(server.delete(&[in_session]).await, 200);
}

#[tokio::test]
async fn the_in_memory_store_replays_one_stream_and_nothing_for_an_unknown_cursor() {
    let store = InMemoryEventStore::default();
    let message = |id: i64| {
        TransportMessage::Response(pmcp::types::JSONRPCResponse::success(id.into(), json!(id)))
    };
    for (stream, event, id) in [
        ("a", "a1", 1),
        ("b", "b1", 2),
        ("a", "a2", 3),
        ("b", "b2", 4),
    ] {
        store
            .store_event(stream, event, &message(id))
            .await
            .unwrap();
    }
    let replayed = |events: Vec<(String, TransportMessage)>| {
        events.into_iter().map(|(id, _)| id).collect::<Vec<_>>()
    };
    assert_eq!(
        replayed(store.replay_events_after("a1").await.unwrap()),
        ["a2"]
    );
    assert!(store.replay_events_after("a2").await.unwrap().is_empty());
    assert!(store.replay_events_after("bogus").await.unwrap().is_empty());
}

/// Rejects any request that lacks `x-gate`, and turns `x-user` into a token.
struct Gate;

#[async_trait]
impl ServerHttpMiddleware for Gate {
    async fn on_request(
        &self,
        request: &mut ServerHttpRequest,
        _context: &ServerHttpContext,
    ) -> pmcp::Result<()> {
        if !request.headers.contains_key("x-gate") {
            return Err(pmcp::Error::authentication("gate closed"));
        }
        if let Some(user) = request.headers.get("x-user").cloned() {
            let token = format!("Bearer {}", user.to_str().unwrap());
            request
                .headers
                .insert("authorization", token.parse().unwrap());
        }
        Ok(())
    }
}

#[tokio::test]
async fn request_middleware_governs_get_and_delete_too() {
    let mut chain = ServerHttpMiddlewareChain::new();
    chain.add(Arc::new(Gate));
    let server = Harness::start(true, Some(chain)).await;
    let alice = [("x-gate", "1"), ("x-user", "alice")];
    let session = server.open_session(&alice).await;
    let in_session = ("mcp-session-id", session.as_str());

    // Middleware refuses: no stream, no teardown, even with a valid token.
    assert!(server.get(&[ALICE, in_session]).await.0 >= 400);
    assert!(server.delete(&[ALICE, in_session]).await >= 400);
    // Middleware admits, the provider does not.
    assert_eq!(server.get(&[("x-gate", "1"), in_session]).await.0, 401);
    assert_eq!(server.delete(&[("x-gate", "1"), in_session]).await, 401);
    // Both admit, through the header the middleware rewrote.
    assert_eq!(server.get(&[alice[0], alice[1], in_session]).await.0, 200);
    assert_eq!(server.delete(&[alice[0], alice[1], in_session]).await, 200);
}
