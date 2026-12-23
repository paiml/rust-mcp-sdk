//! A stream or a WebSocket connection stops with the login that opened it, also
//! when its client has stopped reading.
#![cfg(all(
    not(target_arch = "wasm32"),
    feature = "websocket",
    feature = "streamable-http",
    feature = "http-client",
    feature = "v1-compat"
))]

mod common;

use async_trait::async_trait;
use common::v2::{spawn_default_config, spawn_shared, v2_body, v2_headers, SearchTool, V1, V2};
use futures::{SinkExt, StreamExt};
use pmcp::server::auth::{AuthContext, AuthProvider};
use pmcp::server::transport::websocket::{WebSocketServerConfig, WebSocketServerTransport};
use pmcp::shared::{StdioTransport, Transport, TransportMessage};
use pmcp::types::protocol::ProtocolVersion;
use pmcp::types::{
    ResourceCapabilities, ResourceUpdatedParams, ServerCapabilities, ServerNotification,
    ToolCapabilities,
};
use pmcp::{Error, RequestHandlerExtra, Server, ToolHandler};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, Mutex};
use tokio::time::{sleep, sleep_until, timeout, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const LIMIT: Duration = Duration::from_secs(15);
const LASTING: &str = "Bearer lasting";
const BRIEF: &str = "Bearer brief";

/// One user, `alice`, with a token that lasts and one that ends.
#[derive(Clone)]
struct Login {
    ends: u64,
    revoked: Arc<AtomicBool>,
}

impl Login {
    fn ending_in(seconds: u64) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        Self {
            ends: now + seconds,
            revoked: Arc::default(),
        }
    }
}

#[async_trait]
impl AuthProvider for Login {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        let ends = match header {
            Some(LASTING) if !self.revoked.load(Ordering::SeqCst) => None,
            Some(BRIEF) => Some(self.ends),
            _ => return Err(Error::authentication("not accepted")),
        };
        let mut context = AuthContext::new("alice");
        context.expires_at = ends;
        Ok(Some(context))
    }
}

/// Answers with a quarter of a megabyte.
struct BigTool;

#[async_trait]
impl ToolHandler for BigTool {
    async fn handle(&self, _args: Value, _extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        Ok(Value::String("x".repeat(256 * 1024)))
    }
}

fn server(login: Login) -> Server {
    let mut capabilities = ServerCapabilities::default();
    capabilities.tools = Some(ToolCapabilities {
        list_changed: Some(true),
    });
    Server::builder()
        .name("login-end")
        .version("1.0.0")
        .capabilities(capabilities)
        .with_supported_protocol_versions([
            ProtocolVersion(V1.to_string()),
            ProtocolVersion(V2.to_string()),
        ])
        .auth_provider(login)
        .tool("search", SearchTool)
        .tool("big", BigTool)
        .build()
        .expect("server builds")
}

// ---------------------------------------------------------------------------
// Streamable HTTP.
// ---------------------------------------------------------------------------

async fn initialize(client: &reqwest::Client, base: &str, token: &str) -> String {
    let answer = client
        .post(base)
        .header("authorization", token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": V1,
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0.0" }
            }
        }))
        .send()
        .await
        .expect("initialize answers");
    let session = answer.headers()["mcp-session-id"]
        .to_str()
        .expect("ascii")
        .to_string();
    let _ = answer.bytes().await;
    session
}

async fn open_session_stream(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    session: &str,
) -> reqwest::Response {
    timeout(
        LIMIT,
        client
            .get(base)
            .header("authorization", token)
            .header("accept", "text/event-stream")
            .header("mcp-session-id", session)
            .header("mcp-protocol-version", V1)
            .send(),
    )
    .await
    .expect("answers")
    .expect("sends")
}

async fn read_to_end(stream: &mut reqwest::Response) {
    while let Ok(Some(_)) = stream.chunk().await {}
}

#[tokio::test]
async fn a_session_stream_ends_with_the_login_and_can_be_opened_again() {
    let (address, task) = spawn_default_config(server(Login::ending_in(5))).await;
    let base = format!("http://{address}/");
    let client = reqwest::Client::new();
    let brief = initialize(&client, &base, BRIEF).await;
    let lasting = initialize(&client, &base, LASTING).await;
    let mut ending = open_session_stream(&client, &base, BRIEF, &brief).await;
    let mut staying = open_session_stream(&client, &base, LASTING, &lasting).await;
    assert_eq!(ending.status(), 200);

    timeout(LIMIT, read_to_end(&mut ending))
        .await
        .expect("the stream ends with the login");
    assert!(
        timeout(Duration::from_millis(500), read_to_end(&mut staying))
            .await
            .is_err(),
        "a login that does not end keeps its stream"
    );
    let again = open_session_stream(&client, &base, LASTING, &brief).await;
    assert_eq!(again.status(), 200, "a renewed login may listen again");
    task.abort();
}

async fn open_listen(client: &reqwest::Client, base: &str, token: &str) -> reqwest::Response {
    let filter = json!({ "toolsListChanged": true });
    listen(client, base, token, filter).await
}

async fn listen(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    filter: Value,
) -> reqwest::Response {
    let body = v2_body(
        "subscriptions/listen",
        json!(1),
        json!({ "notifications": filter }),
    );
    let mut request = client
        .post(base)
        .header("authorization", token)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(body);
    for (name, value) in v2_headers("subscriptions/listen", "") {
        request = request.header(name, value);
    }
    timeout(LIMIT, request.send())
        .await
        .expect("answers")
        .expect("sends")
}

#[tokio::test]
async fn a_listen_stream_ends_with_the_login_and_frees_its_place() {
    let (address, task) = spawn_default_config(server(Login::ending_in(5))).await;
    let base = format!("http://{address}/");
    let client = reqwest::Client::new();
    let mut ending = open_listen(&client, &base, BRIEF).await;
    assert_eq!(ending.status(), 200);

    timeout(LIMIT, read_to_end(&mut ending))
        .await
        .expect("the stream ends with the login");
    // The same caller and id: refused as long as the first entry is registered.
    let mut again = open_listen(&client, &base, LASTING).await;
    let first = timeout(LIMIT, again.chunk())
        .await
        .expect("answers")
        .expect("reads")
        .expect("a frame");
    let first = String::from_utf8_lossy(&first);
    assert!(first.contains("acknowledged"), "{first}");
    task.abort();
}

/// How long after it began a login of `ending_in(5)` is surely over.
const PAST_THE_END: Duration = Duration::from_secs(7);

#[tokio::test]
async fn a_session_stream_nobody_reads_is_forgotten_at_the_login_s_end() {
    // Long enough for every call below, also on a slow machine.
    let over = Instant::now() + Duration::from_secs(17);
    let (address, task) = spawn_default_config(server(Login::ending_in(15))).await;
    let base = format!("http://{address}/");
    let client = reqwest::Client::new();
    let session = initialize(&client, &base, BRIEF).await;
    let mut unread = open_session_stream(&client, &base, BRIEF, &session).await;
    assert_eq!(unread.status(), 200);
    // More than the sockets hold, so the server stops asking the stream for more.
    for id in 0..40 {
        let call = client
            .post(&base)
            .header("authorization", LASTING)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-session-id", &session)
            .header("mcp-protocol-version", V1)
            .json(&json!({
                "jsonrpc": "2.0", "id": id + 2, "method": "tools/call",
                "params": { "name": "big", "arguments": {} }
            }))
            .send();
        let answer = timeout(LIMIT, call).await.unwrap().unwrap();
        assert_eq!(answer.status(), 202);
    }

    sleep_until(over).await;
    let again = open_session_stream(&client, &base, LASTING, &session).await;
    assert_eq!(again.status(), 200, "the first stream is still registered");
    // The answers that were waiting are still the caller's, and then it is over.
    let mut heard = Vec::new();
    let reading = async {
        while let Ok(Some(chunk)) = unread.chunk().await {
            heard.extend_from_slice(&chunk);
        }
    };
    timeout(LIMIT, reading).await.expect("the stream ends");
    let heard = String::from_utf8(heard).expect("text");
    let answers = heard.lines().filter(|line| line.starts_with("data:"));
    assert_eq!(answers.count(), 40);
    task.abort();
}

#[tokio::test]
async fn a_listen_stream_nobody_reads_is_forgotten_at_the_login_s_end() {
    let mut capabilities = ServerCapabilities::default();
    capabilities.resources = Some(ResourceCapabilities {
        subscribe: Some(true),
        list_changed: None,
    });
    let server = Server::builder()
        .name("login-end")
        .version("1.0.0")
        .capabilities(capabilities)
        .with_supported_protocol_versions([ProtocolVersion(V2.to_string())])
        .auth_provider(Login::ending_in(5))
        .build()
        .expect("server builds");
    let server = Arc::new(Mutex::new(server));
    let (address, task) = spawn_shared(server.clone()).await;
    let base = format!("http://{address}/");
    let client = reqwest::Client::new();
    // Big, so that a part of one frame is still waiting to be written when the
    // login ends: then nothing asks the stream for the next one.
    let uri = format!("mem://{}", "x".repeat(3 << 20));
    let filter = json!({ "resourceSubscriptions": [uri.clone()] });
    let mut unread = listen(&client, &base, BRIEF, filter).await;
    assert_eq!(unread.status(), 200);
    let first = timeout(LIMIT, unread.chunk()).await.unwrap().unwrap();
    let first = first.expect("the stream is being served");
    let first = String::from_utf8_lossy(&first);
    assert!(first.contains("resourceSubscriptions"), "{first:.300}");
    // More than the sockets hold, and fewer than the stream may have waiting.
    for _ in 0..12 {
        let updated = ResourceUpdatedParams::new(uri.clone());
        let notification = ServerNotification::ResourceUpdated(updated);
        server.lock().await.send_notification(notification).await;
        sleep(Duration::from_millis(10)).await;
    }

    sleep(PAST_THE_END).await;
    let mut again = open_listen(&client, &base, LASTING).await;
    let first = timeout(LIMIT, again.chunk())
        .await
        .expect("answers")
        .expect("reads")
        .expect("a frame");
    let first = String::from_utf8_lossy(&first);
    assert!(first.contains("acknowledged"), "{first}");
    drop(unread);
    task.abort();
}

// ---------------------------------------------------------------------------
// `Server::run`.
// ---------------------------------------------------------------------------

/// A transport the test holds the other end of.
struct Pipe {
    inbound: mpsc::UnboundedReceiver<TransportMessage>,
    outbound: mpsc::UnboundedSender<TransportMessage>,
    closed: Arc<AtomicBool>,
}

impl std::fmt::Debug for Pipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pipe")
    }
}

#[async_trait]
impl Transport for Pipe {
    async fn send(&mut self, message: TransportMessage) -> pmcp::Result<()> {
        self.outbound
            .send(message)
            .map_err(|_| Error::internal("gone"))
    }
    async fn receive(&mut self) -> pmcp::Result<TransportMessage> {
        self.inbound
            .recv()
            .await
            .ok_or_else(|| Error::internal("gone"))
    }
    async fn close(&mut self) -> pmcp::Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn credential(&self) -> Option<String> {
        Some(LASTING.to_string())
    }
}

fn request(id: i64, method: &str, params: &Value) -> TransportMessage {
    let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    StdioTransport::parse_message(body.to_string().as_bytes()).expect("parses")
}

fn answer(message: &TransportMessage) -> Value {
    let bytes = StdioTransport::serialize_message(message).expect("serializes");
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn a_login_refused_later_gets_one_answer_and_the_connection_closes() {
    let login = Login::ending_in(3600);
    let revoked = login.revoked.clone();
    let (to_server, inbound) = mpsc::unbounded_channel();
    let (outbound, mut from_server) = mpsc::unbounded_channel();
    let closed = Arc::new(AtomicBool::new(false));
    let pipe = Pipe {
        inbound,
        outbound,
        closed: closed.clone(),
    };
    let run = tokio::spawn(server(login).run(pipe));

    to_server.send(request(1, "ping", &json!({}))).unwrap();
    let served = answer(&timeout(LIMIT, from_server.recv()).await.unwrap().unwrap());
    assert!(served.get("error").is_none(), "{served}");

    revoked.store(true, Ordering::SeqCst);
    to_server.send(request(2, "ping", &json!({}))).unwrap();
    to_server.send(request(3, "ping", &json!({}))).unwrap();

    let refusal = answer(&timeout(LIMIT, from_server.recv()).await.unwrap().unwrap());
    assert_eq!(refusal["id"], json!(2));
    assert_eq!(refusal["error"]["code"], json!(-32003), "{refusal}");
    let more = timeout(LIMIT, from_server.recv())
        .await
        .expect("the connection closes");
    assert!(more.is_none(), "nothing more is sent: {more:?}");
    assert!(closed.load(Ordering::SeqCst), "the transport was closed");
    timeout(LIMIT, run)
        .await
        .expect("run returns")
        .expect("task")
        .expect("run");
}

// ---------------------------------------------------------------------------
// WebSocket clients that stop reading.
// ---------------------------------------------------------------------------

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connected(login: &Login, token: &str) -> (WebSocketServerTransport, Client) {
    let free = std::net::TcpListener::bind("127.0.0.1:0").expect("binds");
    let address: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let mut transport = WebSocketServerTransport::new(WebSocketServerConfig {
        bind_addr: address,
        ..WebSocketServerConfig::default()
    })
    .with_auth_provider(Arc::new(login.clone()));
    transport.bind().await.expect("binds");
    let mut upgrade = format!("ws://{address}/")
        .into_client_request()
        .expect("request");
    upgrade
        .headers_mut()
        .insert("authorization", token.parse().expect("header"));
    let (accepted, client) = tokio::join!(
        transport.accept(),
        tokio_tungstenite::connect_async(upgrade)
    );
    accepted.expect("accepts");
    (transport, client.expect("connects").0)
}

/// How many text messages reach a client that only now starts to read.
async fn left_to_read(client: &mut Client) -> usize {
    let mut count = 0;
    while let Some(Ok(message)) = timeout(LIMIT, client.next())
        .await
        .expect("the socket must be closed")
    {
        count += usize::from(message.is_text());
    }
    count
}

/// Ask for far more than the sockets and queues hold, and read none of it.
async fn ask_and_do_not_read(client: &mut Client) {
    for id in 0..200 {
        let call = json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": "big", "arguments": {} }
        });
        client
            .send(Message::Text(call.to_string().into()))
            .await
            .expect("sends");
    }
}

#[tokio::test]
async fn the_end_of_a_login_stops_a_server_whose_client_stopped_reading() {
    let login = Login::ending_in(5);
    let (transport, mut client) = connected(&login, BRIEF).await;
    let run = tokio::spawn(server(login).run(transport));
    ask_and_do_not_read(&mut client).await;

    timeout(Duration::from_secs(20), run)
        .await
        .expect("run returns when the login ends")
        .expect("task")
        .expect("run");
    sleep(Duration::from_secs(8)).await;
    assert!(left_to_read(&mut client).await < 100, "the writer went on");
}
