//! A server that requires login refuses strangers on every transport, and lets
//! its users in on every transport that can carry a credential.
//!
//! Each transport is tried with the seven methods of `METHODS`, because a rule that
//! is checked per method or per transport is a rule somebody forgets.

#![cfg(all(
    not(target_arch = "wasm32"),
    feature = "websocket",
    feature = "streamable-http",
    feature = "http",
    feature = "http-client"
))]

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use pmcp::server::adapters::{GenericTransportAdapter, HttpAdapter, TransportAdapter};
use pmcp::server::auth::{AuthContext, AuthProvider, OptionalAuthProvider};
use pmcp::server::axum_router::{router_with_config, RouterConfig};
use pmcp::server::builder::ServerCoreBuilder;
use pmcp::server::core::ProtocolHandler;
use pmcp::server::simple_resources::{ResourceCollection, StaticResource};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::server::transport::{
    AllowedOrigins, EnhancedWebSocketConfig, EnhancedWebSocketServer, WebSocketServerConfig,
    WebSocketServerTransport,
};
use pmcp::server::PromptHandler;
use pmcp::shared::stdio::StdioTransport;
use pmcp::shared::{Transport, TransportMessage};
use pmcp::types::{Content, GetPromptResult, LoggingLevel, PromptMessage};
use pmcp::{RequestHandlerExtra, Server, ServerBuilder, ToolHandler};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write as _};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

const METHODS: [&str; 7] = [
    "initialize",
    "tools/list",
    "tools/call",
    "resources/list",
    "resources/read",
    "prompts/list",
    "prompts/get",
];
const NOBODY: [bool; 7] = [false; 7];
const EVERYTHING: [bool; 7] = [true; 7];
const ALICE: Option<&str> = Some("Bearer alice");
const PATIENCE: Duration = Duration::from_secs(20);

/// Knows alice. `required` and `ends` are what a test needs them to be, and
/// `revoked` can be set while a connection is open.
#[derive(Clone)]
struct Login {
    required: bool,
    ends: Option<u64>,
    revoked: Arc<AtomicBool>,
}

fn login() -> Login {
    Login {
        required: true,
        ends: None,
        revoked: Arc::default(),
    }
}

#[async_trait]
impl AuthProvider for Login {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        match header {
            None => Ok(None),
            Some("Bearer alice") if !self.revoked.load(Ordering::SeqCst) => {
                let mut alice = AuthContext::new("alice");
                alice.expires_at = self.ends;
                Ok(Some(alice))
            },
            Some(_) => Err(pmcp::Error::authentication("unknown token")),
        }
    }

    fn is_required(&self) -> bool {
        self.required
    }
}

struct WhoAmI;

#[async_trait]
impl ToolHandler for WhoAmI {
    async fn handle(&self, _args: Value, extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        Ok(json!({ "ran_for": extra.auth_context().map(|caller| caller.subject.clone()) }))
    }
}

struct Letter;

#[async_trait]
impl PromptHandler for Letter {
    async fn handle(
        &self,
        _args: HashMap<String, String>,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<GetPromptResult> {
        let message = PromptMessage::user(Content::text("private"));
        Ok(GetPromptResult::new(vec![message], None))
    }
}

fn files() -> ResourceCollection {
    ResourceCollection::new().add_resource(StaticResource::new_text("file:///private", "private"))
}

fn builder() -> ServerBuilder {
    Server::builder()
        .name("private")
        .version("1.0.0")
        .tool("whoami", WhoAmI)
        .prompt("letter", Letter)
        .resources(files())
}

fn server(login: impl AuthProvider + 'static) -> Server {
    builder().auth_provider(login).build().unwrap()
}

fn core(login: impl AuthProvider + 'static) -> Arc<dyn ProtocolHandler> {
    let core = ServerCoreBuilder::new()
        .name("private")
        .version("1.0.0")
        .auth_provider(login)
        .tool("whoami", WhoAmI)
        .prompt("letter", Letter)
        .resources(files())
        .build()
        .unwrap();
    Arc::new(core)
}

fn body(i: usize) -> String {
    let params = match METHODS[i] {
        "initialize" => json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "caller", "version": "1.0.0" },
        }),
        "tools/call" => json!({ "name": "whoami", "arguments": {} }),
        "resources/read" => json!({ "uri": "file:///private" }),
        "prompts/get" => json!({ "name": "letter", "arguments": {} }),
        _ => json!({}),
    };
    json!({ "jsonrpc": "2.0", "id": i, "method": METHODS[i], "params": params }).to_string()
}

fn message(i: usize) -> TransportMessage {
    StdioTransport::parse_message(body(i).as_bytes()).unwrap()
}

fn is_served(response: &Value) -> bool {
    response.get("error").is_none() && response.get("result").is_some()
}

fn free_addr() -> SocketAddr {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    probe.local_addr().unwrap()
}

// --- the transports ---------------------------------------------------------

/// A plain WebSocket server that answers one client.
fn websocket(
    server: Server,
    configure: impl FnOnce(WebSocketServerTransport) -> WebSocketServerTransport + Send + 'static,
) -> SocketAddr {
    let bind_addr = free_addr();
    let config = WebSocketServerConfig {
        bind_addr,
        ..Default::default()
    };
    tokio::spawn(async move {
        let mut transport = configure(WebSocketServerTransport::new(config));
        transport.bind().await.unwrap();
        transport.accept().await.unwrap();
        let _ = server.run(transport).await;
    });
    bind_addr
}

/// A multi-client WebSocket server run as its documentation says to.
fn websocket_enhanced(login: Login) -> SocketAddr {
    many_clients(Arc::new(login.clone()), core(login))
}

fn many_clients(provider: Arc<dyn AuthProvider>, handler: Arc<dyn ProtocolHandler>) -> SocketAddr {
    let bind_addr = free_addr();
    let config = EnhancedWebSocketConfig {
        bind_addr,
        ..Default::default()
    };
    tokio::spawn(async move {
        let mut clients = EnhancedWebSocketServer::new(config).with_auth_provider(provider);
        clients.start().await.unwrap();
        while let Ok((client, message)) = clients.receive_from_any().await {
            if let TransportMessage::Request { id, request } = message {
                let caller = clients.caller(client).await;
                if caller.is_none() && !clients.get_connected_clients().await.contains(&client) {
                    continue;
                }
                let response = handler.handle_request(id, request, caller).await;
                let _ = clients
                    .send_to_client(client, TransportMessage::Response(response))
                    .await;
            }
        }
    });
    bind_addr
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Open a socket, retrying while the server is still starting.
async fn open(
    addr: SocketAddr,
    token: Option<&str>,
    origins: &[&str],
) -> Result<Socket, Option<u16>> {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let mut request = format!("ws://{addr}").into_client_request().unwrap();
        if let Some(token) = token {
            let token = token.parse().unwrap();
            request.headers_mut().insert("authorization", token);
        }
        for origin in origins {
            let origin = origin.parse().unwrap();
            request.headers_mut().append("origin", origin);
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok((socket, _)) => return Ok(socket),
            Err(WsError::Http(response)) => return Err(Some(response.status().as_u16())),
            Err(WsError::Io(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "{addr} never opened"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            },
            Err(_) => return Err(None),
        }
    }
}

/// Connect without a WebSocket client, once the server has started.
async fn dial(addr: SocketAddr) -> tokio::net::TcpStream {
    let connect = async {
        loop {
            match tokio::net::TcpStream::connect(addr).await {
                Ok(stream) => return stream,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    tokio::time::timeout(PATIENCE, connect).await.unwrap()
}

/// Send request `i`; `None` once the socket is closed.
async fn ask(socket: &mut Socket, i: usize) -> Option<Value> {
    socket.send(Message::Text(body(i).into())).await.ok()?;
    let answer = async {
        while let Some(Ok(message)) = socket.next().await {
            if let Message::Text(text) = message {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["id"] == json!(i) {
                    return Some(value);
                }
            }
        }
        None
    };
    tokio::time::timeout(PATIENCE, answer).await.unwrap()
}

async fn over_websocket(addr: SocketAddr, token: Option<&str>) -> [bool; 7] {
    let Ok(mut socket) = open(addr, token, &[]).await else {
        return NOBODY;
    };
    let mut served = NOBODY;
    for (i, served) in served.iter_mut().enumerate() {
        *served = ask(&mut socket, i).await.is_some_and(|r| is_served(&r));
    }
    served
}

/// Refuses every one of `METHODS`, each on a connection of its own, and hangs up.
async fn assert_turned_away(server: impl Fn() -> Server, token: &str) {
    for (i, method) in METHODS.iter().enumerate() {
        let addr = websocket(server(), |transport| transport);
        let mut socket = open(addr, Some(token), &[]).await.unwrap();
        let response = ask(&mut socket, i).await.unwrap();
        assert_eq!(response["error"]["code"], json!(-32003), "{response}");
        let more = ask(&mut socket, 4).await;
        assert!(more.is_none(), "{method}: {more:?}");
    }
}

/// Whether an HTTP answer served the request.
fn http_served(success: bool, body: &str) -> bool {
    // The answer is the JSON itself, or the `data` line of an event stream.
    let data = body.lines().find_map(|line| line.strip_prefix("data:"));
    let answer = serde_json::from_str::<Value>(data.unwrap_or(body).trim());
    success && answer.is_ok_and(|answer| is_served(&answer))
}

#[test]
fn an_error_in_a_successful_answer_is_not_service() {
    let error = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32003,"message":"no"}}"#;
    assert!(!http_served(true, error));
    assert!(!http_served(
        true,
        &format!("event: message\ndata: {error}\n\n")
    ));
    let result = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
    assert!(http_served(true, result));
    assert!(http_served(
        true,
        &format!("event: message\ndata: {result}\n\n")
    ));
    assert!(!http_served(false, result));
}

async fn over_http(token: Option<&str>) -> [bool; 7] {
    over_http_with(login(), token).await
}

async fn over_http_with(provider: Login, token: Option<&str>) -> [bool; 7] {
    let server = Arc::new(Mutex::new(server(provider)));
    let config = StreamableHttpServerConfig::default();
    let bind = "127.0.0.1:0".parse().unwrap();
    let (addr, _task) = StreamableHttpServer::with_config(bind, server, config)
        .start()
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let mut session: Option<String> = None;
    let mut answered = NOBODY;
    for (i, answered) in answered.iter_mut().enumerate() {
        let mut request = client
            .post(format!("http://{addr}/"))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body(i));
        if let Some(token) = token {
            request = request.header("authorization", token);
        }
        if let Some(session) = &session {
            request = request.header("mcp-session-id", session);
        }
        let response = request.send().await.unwrap();
        if let Some(id) = response.headers().get("mcp-session-id") {
            session = Some(id.to_str().unwrap().to_owned());
        }
        let success = response.status().is_success();
        *answered = http_served(success, &response.text().await.unwrap());
    }
    answered
}

/// A third-party transport, which says nothing about who is calling.
#[derive(Debug)]
struct Pipe {
    from_client: mpsc::Receiver<TransportMessage>,
    to_client: mpsc::Sender<Value>,
}

#[async_trait]
impl Transport for Pipe {
    async fn send(&mut self, message: TransportMessage) -> pmcp::Result<()> {
        let bytes = StdioTransport::serialize_message(&message)?;
        let value = serde_json::from_slice(&bytes).unwrap();
        let sent = self.to_client.send(value).await;
        sent.map_err(|_| pmcp::Error::internal("closed"))
    }

    async fn receive(&mut self) -> pmcp::Result<TransportMessage> {
        let message = self.from_client.recv().await;
        message.ok_or_else(|| pmcp::Error::internal("closed"))
    }

    async fn close(&mut self) -> pmcp::Result<()> {
        Ok(())
    }
}

fn pipe() -> (Pipe, mpsc::Sender<TransportMessage>, mpsc::Receiver<Value>) {
    let (requests, from_client) = mpsc::channel(32);
    let (to_client, responses) = mpsc::channel(32);
    let pipe = Pipe {
        from_client,
        to_client,
    };
    (pipe, requests, responses)
}

async fn over_pipe(
    requests: mpsc::Sender<TransportMessage>,
    mut responses: mpsc::Receiver<Value>,
) -> [bool; 7] {
    let mut served = NOBODY;
    for (i, served) in served.iter_mut().enumerate() {
        requests.send(message(i)).await.unwrap();
        let response = tokio::time::timeout(PATIENCE, responses.recv());
        let response = response.await.unwrap().unwrap();
        assert_eq!(response["id"], json!(i));
        *served = is_served(&response);
    }
    served
}

// --- who gets in ------------------------------------------------------------

#[tokio::test]
async fn a_stranger_is_served_nothing_on_any_transport() {
    assert_eq!(over_http(None).await, NOBODY, "streamable HTTP");

    let addr = websocket(server(login()), |transport| transport);
    assert_eq!(over_websocket(addr, None).await, NOBODY, "WebSocket");

    let addr = websocket_enhanced(login());
    assert_eq!(over_websocket(addr, None).await, NOBODY, "WebSocket, many");

    let (transport, requests, responses) = pipe();
    tokio::spawn(server(login()).run(transport));
    let served = over_pipe(requests, responses).await;
    assert_eq!(served, NOBODY, "a transport of your own");

    let (transport, requests, responses) = pipe();
    let adapter = GenericTransportAdapter::new(transport);
    tokio::spawn(async move { adapter.serve(core(login())).await });
    let served = over_pipe(requests, responses).await;
    assert_eq!(served, NOBODY, "GenericTransportAdapter");

    let (adapter, handler) = (HttpAdapter::new(), core(login()));
    let batches = Arc::new(server(login()));
    for (i, method) in METHODS.iter().enumerate() {
        let request = serde_json::to_string(&message(i)).unwrap();
        let response = adapter.handle_http_request(handler.clone(), request).await;
        let response: Value = serde_json::from_str(&response.unwrap()).unwrap();
        assert!(
            !is_served(&response["Response"]) && !is_served(&response),
            "HttpAdapter served {method}: {response}"
        );

        let batch = serde_json::from_str(&format!("[{}]", body(i))).unwrap();
        let response = batches.handle_batch_request(batch).await.unwrap();
        let response = serde_json::to_value(response).unwrap();
        assert!(
            !is_served(&response[0]) && !is_served(&response),
            "a batch served {method}: {response}"
        );
    }
}

#[tokio::test]
async fn a_signed_in_user_is_served_everything() {
    assert_eq!(over_http(ALICE).await, EVERYTHING, "streamable HTTP");

    // With and without the provider on the transport: the server asks either way.
    let addr = websocket(server(login()), |transport| transport);
    assert_eq!(over_websocket(addr, ALICE).await, EVERYTHING, "WebSocket");
    let addr = websocket(server(login()), |transport| {
        transport.with_auth_provider(Arc::new(login()))
    });
    assert_eq!(over_websocket(addr, ALICE).await, EVERYTHING, "WebSocket");

    let addr = websocket_enhanced(login());
    let served = over_websocket(addr, ALICE).await;
    assert_eq!(served, EVERYTHING, "WebSocket, many");
}

#[tokio::test]
async fn a_tool_sees_who_called_it_over_websocket() {
    let addr = websocket(server(login()), |transport| transport);
    let mut socket = open(addr, ALICE, &[]).await.unwrap();
    let response = ask(&mut socket, 2).await.unwrap();
    assert!(response.to_string().contains("alice"), "{response}");
}

#[tokio::test]
async fn a_rejected_token_is_not_an_anonymous_caller() {
    let optional = || Login {
        required: false,
        ..login()
    };
    let addr = websocket(server(optional()), |transport| transport);
    assert_eq!(over_websocket(addr, None).await, EVERYTHING);
    assert_turned_away(|| server(optional()), "Bearer x").await;
}

/// A provider of tokens behind optional login: it answers a missing header with
/// an error, as it would any header it can not read.
fn optional_tokens() -> OptionalAuthProvider<Tokens> {
    OptionalAuthProvider::new(Tokens)
}

struct Tokens;

#[async_trait]
impl AuthProvider for Tokens {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        match header {
            Some("Bearer alice") => Ok(Some(AuthContext::new("alice"))),
            _ => Err(pmcp::Error::authentication("unknown token")),
        }
    }
}

/// Everything but the tool call, which asks the provider itself.
const ALL_BUT_CALLS: [bool; 7] = [true, true, false, true, true, true, true];

#[tokio::test]
async fn optional_login_serves_a_caller_without_a_credential() {
    let (transport, requests, responses) = pipe();
    tokio::spawn(server(optional_tokens()).run(transport));
    assert_eq!(over_pipe(requests, responses).await, ALL_BUT_CALLS);

    let addr = websocket(server(optional_tokens()), |transport| transport);
    assert_eq!(over_websocket(addr, None).await, ALL_BUT_CALLS);
}

#[tokio::test]
async fn optional_login_lets_a_caller_without_a_credential_through_the_door() {
    let asks = |transport: WebSocketServerTransport| {
        transport.with_auth_provider(Arc::new(optional_tokens()))
    };
    let addr = websocket(server(optional_tokens()), asks);
    assert_eq!(over_websocket(addr, None).await, ALL_BUT_CALLS);
}

#[tokio::test]
async fn optional_login_lets_a_caller_without_a_credential_stay() {
    let addr = many_clients(Arc::new(optional_tokens()), core(optional_tokens()));
    assert_eq!(over_websocket(addr, None).await, EVERYTHING);
}

#[tokio::test]
async fn optional_login_refuses_a_rejected_credential() {
    let token = "Bearer mallory";
    assert_turned_away(|| server(optional_tokens()), token).await;

    let addr = many_clients(Arc::new(optional_tokens()), core(optional_tokens()));
    let refused = open(addr, Some(token), &[]).await.err();
    assert_eq!(refused, Some(Some(401)));
}

/// Fails the first time it is asked, as when its issuer can not be reached.
#[derive(Clone, Default)]
struct Hiccup(Arc<AtomicBool>);

#[async_trait]
impl AuthProvider for Hiccup {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        if !self.0.swap(true, Ordering::SeqCst) {
            return Err(pmcp::Error::internal("the issuer is away"));
        }
        Ok(header.map(|_| AuthContext::new("alice")))
    }
}

#[tokio::test]
async fn a_passing_fault_of_the_provider_costs_a_user_one_connection() {
    let provider = Hiccup::default();
    let addr = websocket(server(provider.clone()), |transport| transport);
    let mut socket = open(addr, ALICE, &[]).await.unwrap();
    let response = ask(&mut socket, 0).await.unwrap();
    assert_eq!(response["error"]["code"], json!(-32003), "{response}");
    let more = ask(&mut socket, 0).await;
    assert!(more.is_none(), "{more:?}");

    let addr = websocket(server(provider), |transport| transport);
    assert_eq!(over_websocket(addr, ALICE).await, EVERYTHING);
}

/// Knows its user without a credential, as a provider does that has a key of its
/// own. Fails once, after it has answered `answers` times.
struct Keychain {
    asked: AtomicUsize,
    answers: usize,
    /// How many seconds each login lasts, if it ends at all. Such a login takes a
    /// moment to get.
    lasts: Option<u64>,
}

impl Keychain {
    fn new(answers: usize, lasts: Option<u64>) -> Self {
        Self {
            asked: AtomicUsize::new(0),
            answers,
            lasts,
        }
    }
}

#[async_trait]
impl AuthProvider for Keychain {
    async fn validate_request(&self, _: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        if self.lasts.is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if self.asked.fetch_add(1, Ordering::SeqCst) == self.answers {
            return Err(pmcp::Error::internal("the issuer is away"));
        }
        let mut alice = AuthContext::new("alice");
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        alice.expires_at = self.lasts.map(|lasts| now.as_secs() + lasts);
        Ok(Some(alice))
    }
}

#[tokio::test]
async fn a_passing_fault_costs_a_user_without_a_credential_one_request() {
    // The provider is asked when the connection opens and for each request.
    let all_but_the_second = [true, false, true, true, true, true, true];
    for (answers, served) in [(0, EVERYTHING), (2, all_but_the_second)] {
        let provider = || Keychain::new(answers, None);
        let (transport, requests, responses) = pipe();
        tokio::spawn(server(provider()).run(transport));
        assert_eq!(over_pipe(requests, responses).await, served);

        let addr = websocket(server(provider()), |transport| transport);
        assert_eq!(over_websocket(addr, None).await, served);
    }
}

/// Works past the end of the login it was called with, and says so more often
/// than the queue for notifications holds; then asks its client.
struct Overtime;

const SAID: usize = 150;

#[async_trait]
impl ToolHandler for Overtime {
    async fn handle(&self, _args: Value, extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        tokio::time::sleep(Duration::from_millis(2100)).await;
        extra.report_progress(1.0, None, None).await?;
        for _ in 0..SAID {
            extra.log(LoggingLevel::Info, "still at it")?;
            tokio::task::yield_now().await;
        }
        let answer = extra.peer().expect("a peer to ask").list_roots().await?;
        Ok(json!(answer.roots.len()))
    }
}

/// What the client of an [`Overtime`] call hears before the answer, and the answer.
async fn overtime(provider: Keychain) -> (Vec<String>, Value) {
    let server = builder().tool("overtime", Overtime).auth_provider(provider);
    let (transport, to_server, mut from_server) = pipe();
    tokio::spawn(server.build().unwrap().run(transport));
    let send = |message: Value| {
        let message = StdioTransport::parse_message(message.to_string().as_bytes());
        to_server.send(message.unwrap())
    };
    let params = json!({ "name": "overtime", "arguments": {}, "_meta": { "progressToken": "p" } });
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
    send(call).await.unwrap();
    let mut heard = Vec::new();
    loop {
        let said = tokio::time::timeout(PATIENCE, from_server.recv()).await;
        let said = said.expect("the call goes on").unwrap();
        let Some(method) = said["method"].as_str() else {
            return (heard, said);
        };
        heard.push(method.to_string());
        if method == "roots/list" {
            let roots = json!({ "roots": [] });
            let reply = json!({ "jsonrpc": "2.0", "id": said["id"], "result": roots });
            send(reply).await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_call_goes_on_when_its_login_is_renewed() {
    let (heard, answer) = overtime(Keychain::new(usize::MAX, Some(1))).await;
    assert!(is_served(&answer), "{answer}");
    // All of it, in the order it was said.
    let mut said = vec!["notifications/message"; SAID];
    said.insert(0, "notifications/progress");
    said.push("roots/list");
    assert_eq!(heard, said);
}

#[tokio::test]
async fn a_call_does_not_wait_for_a_client_that_is_turned_away() {
    // The provider lets the connection and the call in, and fails when asked next.
    let (heard, answer) = overtime(Keychain::new(2, Some(1))).await;
    assert!(heard.is_empty(), "{heard:?}");
    assert_ne!(
        answer["error"]["code"],
        json!(-32003),
        "the call was refused"
    );
}

/// Never answers.
struct Stuck;

#[async_trait]
impl AuthProvider for Stuck {
    async fn validate_request(&self, _: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn optional_login_does_not_wait_to_hear_who_shows_no_credential() {
    let stuck = || OptionalAuthProvider::new(Stuck);
    let soon = Duration::from_secs(5);
    let (transport, requests, mut responses) = pipe();
    tokio::spawn(server(stuck()).run(transport));
    // All but the tool call, which asks the provider itself.
    for i in [0, 1, 3, 4, 5, 6] {
        requests.send(message(i)).await.unwrap();
        let response = tokio::time::timeout(soon, responses.recv()).await;
        let response = response.expect("no answer yet").unwrap();
        assert!(is_served(&response), "{response}");
    }

    let plain = websocket(server(stuck()), move |transport| {
        transport.with_auth_provider(Arc::new(stuck()))
    });
    let many = many_clients(Arc::new(stuck()), core(stuck()));
    for addr in [plain, many] {
        let served = async {
            let mut socket = open(addr, None, &[]).await.expect("is let in");
            for i in [0, 1] {
                let response = ask(&mut socket, i).await.unwrap();
                assert!(is_served(&response), "{response}");
            }
        };
        let served = tokio::time::timeout(soon, served);
        served.await.expect("no answer yet");
    }
}

#[tokio::test]
async fn a_provider_that_never_answers_does_not_keep_a_server_whose_client_left() {
    let (transport, requests, mut responses) = pipe();
    requests.send(message(0)).await.unwrap();
    drop(requests);
    let ended = tokio::time::timeout(PATIENCE, server(Stuck).run(transport)).await;
    ended.expect("the client is gone").unwrap();
    while let Ok(response) = responses.try_recv() {
        assert!(!is_served(&response), "{response}");
    }
}

#[tokio::test]
async fn a_server_without_a_provider_serves_as_before() {
    let addr = websocket(builder().build().unwrap(), |transport| transport);
    assert_eq!(over_websocket(addr, None).await, EVERYTHING);
}

// --- the handshake ----------------------------------------------------------

#[tokio::test]
async fn a_client_without_a_login_never_gets_a_socket() {
    let asks =
        |transport: WebSocketServerTransport| transport.with_auth_provider(Arc::new(login()));
    let addr = websocket(server(login()), asks);
    assert_eq!(open(addr, None, &[]).await.err(), Some(Some(401)));
    assert_eq!(
        open(addr, Some("Bearer x"), &[]).await.err(),
        Some(Some(401))
    );
    // Being turned away did not end the server.
    assert_eq!(over_websocket(addr, ALICE).await, EVERYTHING);

    let addr = websocket_enhanced(login());
    assert_eq!(open(addr, None, &[]).await.err(), Some(Some(401)));
}

/// A provider that quotes what it was given, as real ones do.
struct Talkative;

#[async_trait]
impl AuthProvider for Talkative {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        let message = format!("cannot read {}", header.unwrap_or("nothing"));
        Err(pmcp::Error::authentication(message))
    }
}

#[tokio::test]
async fn a_rejected_token_is_not_written_to_the_log() {
    capture_log();
    let token = Some("Bearer s3cr3t-token");

    let talkative = || builder().auth_provider(Talkative).build().unwrap();
    let addr = websocket(talkative(), |t| t.with_auth_provider(Arc::new(Talkative)));
    assert_eq!(open(addr, token, &[]).await.err(), Some(Some(401)));
    let addr = websocket(talkative(), |transport| transport);
    assert_eq!(over_websocket(addr, token).await, NOBODY);

    let config = EnhancedWebSocketConfig {
        bind_addr: free_addr(),
        ..Default::default()
    };
    let addr = config.bind_addr;
    let mut many = EnhancedWebSocketServer::new(config).with_auth_provider(Arc::new(Talkative));
    many.start().await.unwrap();
    assert_eq!(open(addr, token, &[]).await.err(), Some(Some(401)));

    // Each server logs its refusal in its own task, so wait for both lines.
    let turned_away = |line: &String| line.contains("turned away");
    let from_many = |line: &String| {
        let serious = line.starts_with("WARN") || line.starts_with("ERROR");
        serious && line.contains("::websocket_enhanced ")
    };
    let both = async {
        loop {
            let lines = logged();
            if lines.iter().any(turned_away) && lines.iter().any(from_many) {
                return lines;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let lines = tokio::time::timeout(PATIENCE, both).await.unwrap();
    for line in lines {
        assert!(!line.contains("s3cr3t"), "logged a credential: {line}");
    }
}

#[tokio::test]
async fn a_page_on_another_site_cannot_open_a_socket() {
    let foreign: [&[&str]; 4] = [
        &["https://evil.example"],
        &["null"],
        &["http://localhost.evil.example"],
        &["http://localhost", "https://evil.example"],
    ];
    // With login or without: a page can reach a server that trusts this machine.
    for server in [server(login()), builder().build().unwrap()] {
        let addr = websocket(server, |transport| transport);
        for origins in foreign {
            let refused = open(addr, ALICE, origins).await.err();
            assert_eq!(refused, Some(Some(403)), "{origins:?}");
        }
        // A page of this server may connect.
        let own = format!("http://localhost:{}", addr.port());
        let mut socket = open(addr, ALICE, &[&own]).await.unwrap();
        assert!(is_served(&ask(&mut socket, 4).await.unwrap()));
    }

    let addr = websocket_enhanced(login());
    let refused = open(addr, ALICE, &["https://evil.example"]).await.err();
    assert_eq!(refused, Some(Some(403)));
}

#[tokio::test]
async fn the_owner_can_name_the_pages_that_may_connect() {
    let addr = websocket(server(login()), |transport| {
        let app = vec!["https://app.example.com".to_string()];
        transport.with_allowed_origins(AllowedOrigins::explicit(app))
    });
    let refused = open(addr, ALICE, &["http://localhost:3000"]).await.err();
    assert_eq!(refused, Some(Some(403)));
    let mut socket = open(addr, ALICE, &["https://app.example.com"])
        .await
        .unwrap();
    assert!(is_served(&ask(&mut socket, 4).await.unwrap()));
}

#[tokio::test]
async fn a_broken_handshake_does_not_end_the_server() {
    let addr = websocket(server(login()), |transport| transport);
    let long = format!("GET / HTTP/1.1\r\nx: {}", "x".repeat(20 * 1024));
    for noise in [
        "GET / HTTP/1.1\r\nhost: x\r\n\r\n",
        "\u{1}\u{2}\r\n\r\n",
        &long,
        "",
    ] {
        let mut stream = dial(addr).await;
        let _ = stream.write_all(noise.as_bytes()).await;
        let _ = stream.shutdown().await;
        let mut answer = Vec::new();
        let _ = tokio::time::timeout(PATIENCE, stream.read_to_end(&mut answer)).await;
        let answer = String::from_utf8_lossy(&answer);
        assert!(!answer.contains(" 101 "), "{answer}");
    }
    assert_eq!(over_websocket(addr, ALICE).await, EVERYTHING);
}

// --- a connection that stays open -------------------------------------------

#[tokio::test]
async fn a_socket_closes_when_its_login_ends() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let short = Login {
        ends: Some(now.as_secs() + 5),
        ..login()
    };
    let addr = websocket(server(short), |transport| transport);
    let mut socket = open(addr, ALICE, &[]).await.unwrap();
    assert!(is_served(&ask(&mut socket, 4).await.unwrap()));
    // The client says nothing more. The server hangs up on its own.
    let closed = async { while let Some(Ok(_)) = socket.next().await {} };
    tokio::time::timeout(PATIENCE, closed).await.unwrap();
}

#[tokio::test]
async fn a_client_that_will_not_leave_is_hung_up_on() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let short = Login {
        ends: Some(now.as_secs() + 5),
        ..login()
    };
    let addr = websocket(server(short), |transport| transport);
    let mut stream = dial(addr).await;
    let request = format!(
        "GET / HTTP/1.1\r\nhost: {addr}\r\nauthorization: Bearer alice\r\n\
         connection: upgrade\r\nupgrade: websocket\r\nsec-websocket-version: 13\r\n\
         sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    // It answers nothing, not even the closing frame, and still hears the end.
    let mut heard = Vec::new();
    let end = stream.read_to_end(&mut heard);
    tokio::time::timeout(PATIENCE, end).await.unwrap().unwrap();
    assert!(heard.starts_with(b"HTTP/1.1 101"));
}

#[tokio::test]
async fn a_revoked_login_stops_at_the_next_request() {
    for (i, method) in METHODS.iter().enumerate() {
        let login = login();
        let addr = websocket(server(login.clone()), |transport| transport);
        let mut socket = open(addr, ALICE, &[]).await.unwrap();
        assert!(is_served(&ask(&mut socket, 4).await.unwrap()));
        login.revoked.store(true, Ordering::SeqCst);
        let response = ask(&mut socket, i).await.unwrap();
        assert_eq!(response["error"]["code"], json!(-32003), "{response}");
        let more = ask(&mut socket, 4).await;
        assert!(more.is_none(), "{method}: {more:?}");
    }
}

#[tokio::test]
async fn the_many_client_server_hangs_up_too() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let addr = websocket_enhanced(Login {
        ends: Some(now.as_secs() + 5),
        ..login()
    });
    let mut socket = open(addr, ALICE, &[]).await.unwrap();
    assert!(is_served(&ask(&mut socket, 0).await.unwrap()));
    // Well before the minute after which this server drops a client it has not heard
    // from.
    let closed = async { while let Some(Ok(_)) = socket.next().await {} };
    let soon = Duration::from_secs(15);
    tokio::time::timeout(soon, closed).await.unwrap();
}

// --- stdio ------------------------------------------------------------------

/// The server half of `stdio_trusts_the_owner_only_when_asked`: this test binary,
/// started again with a pipe for stdin and stdout.
#[tokio::test]
#[ignore = "started by stdio_trusts_the_owner_only_when_asked"]
async fn stdio_child() {
    let Ok(trusting) = std::env::var("STDIO_CHILD_TRUSTS") else {
        return;
    };
    let mut builder = builder().auth_provider(login());
    if trusting == "yes" {
        builder = builder.trust_local();
    }
    let _ = builder.build().unwrap().run_stdio().await;
}

fn over_stdio(trusting: &str) -> ([bool; 7], String) {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        // Two threads: with one the harness leaves its own line open in front of
        // the first answer.
        .args(["--exact", "stdio_child", "--ignored", "--nocapture"])
        .arg("--test-threads=2")
        .env("STDIO_CHILD_TRUSTS", trusting)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    let (heard, answers) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // The test harness prints lines of its own; only JSON is an answer.
        for line in stdout.lines().map_while(Result::ok) {
            let json = line.find('{').map_or("", |start| &line[start..]);
            if let Ok(value) = serde_json::from_str::<Value>(json) {
                let _ = heard.send(value);
            }
        }
    });
    let (mut served, mut whoami) = (NOBODY, String::new());
    for (i, served) in served.iter_mut().enumerate() {
        writeln!(stdin, "{}", body(i)).unwrap();
        let answer = loop {
            let Ok(answer) = answers.recv_timeout(PATIENCE) else {
                let _ = child.kill();
                panic!("the child did not answer request {i}");
            };
            if answer["id"] == json!(i) {
                break answer;
            }
        };
        *served = is_served(&answer);
        if METHODS[i] == "tools/call" {
            whoami = answer.to_string();
        }
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    (served, whoami)
}

#[test]
fn stdio_trusts_the_owner_only_when_asked() {
    assert_eq!(over_stdio("no").0, NOBODY);
    let (served, whoami) = over_stdio("yes");
    assert_eq!(served, EVERYTHING);
    assert!(whoami.contains("local"), "{whoami}");
}

#[tokio::test]
async fn trusting_the_owner_trusts_nobody_else() {
    let trusting = || {
        let builder = builder().auth_provider(login()).trust_local();
        builder.build().unwrap()
    };
    let addr = websocket(trusting(), |transport| transport);
    assert_eq!(over_websocket(addr, None).await, NOBODY);

    let (transport, requests, responses) = pipe();
    tokio::spawn(trusting().run(transport));
    assert_eq!(over_pipe(requests, responses).await, NOBODY);
}

#[test]
fn the_log_capture_reads_every_field() {
    capture_log();
    let span = tracing::info_span!("span", opened = "in-a-span");
    span.record("opened", "added-later");
    tracing::warn!(reason = "in-a-field", "message");
    let lines = logged().join("\n");
    for said in ["in-a-span", "added-later", "in-a-field", "message"] {
        assert!(lines.contains(said), "{said}: {lines}");
    }
}

// --- the log ----------------------------------------------------------------

thread_local! {
    /// What the test on this thread has logged. `#[tokio::test]` runs its tasks
    /// on the test's own thread.
    static LOGGED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What [`capture_log`] has kept.
fn logged() -> Vec<String> {
    LOGGED.with_borrow(Clone::clone)
}

/// Keep every span and event from here on, with all of its fields.
fn capture_log() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| tracing::subscriber::set_global_default(Lines).unwrap());
    LOGGED.with_borrow_mut(Vec::clear);
}

/// A global subscriber, so that no callsite is ever remembered as unwanted.
struct Lines;

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

fn keep(metadata: &tracing::Metadata<'_>, record: impl FnOnce(&mut Fields)) {
    let mut line = Fields(format!("{} {} ", metadata.level(), metadata.target()));
    record(&mut line);
    LOGGED.with_borrow_mut(|lines| lines.push(line.0));
}

impl tracing::Subscriber for Lines {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        keep(span.metadata(), |line| span.record(line));
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        let mut line = Fields(String::new());
        values.record(&mut line);
        LOGGED.with_borrow_mut(|lines| lines.push(line.0));
    }

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        keep(event.metadata(), |line| event.record(line));
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

// --- which pages may connect ------------------------------------------------

/// [`websocket`], bound to `ip` instead. Returns the port.
#[cfg(target_os = "linux")]
fn websocket_on(
    ip: &str,
    configure: impl FnOnce(WebSocketServerTransport) -> WebSocketServerTransport + Send + 'static,
) -> u16 {
    let probe = std::net::TcpListener::bind(format!("{ip}:0")).unwrap();
    let bind_addr = probe.local_addr().unwrap();
    drop(probe);
    let config = WebSocketServerConfig {
        bind_addr,
        ..Default::default()
    };
    tokio::spawn(async move {
        let mut transport = configure(WebSocketServerTransport::new(config));
        transport.bind().await.unwrap();
        transport.accept().await.unwrap();
        let _ = server(login()).run(transport).await;
    });
    bind_addr.port()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_server_on_127_0_0_2_lets_in_its_own_pages() {
    let port = websocket_on("127.0.0.2", |transport| transport);
    let addr = SocketAddr::from(([127, 0, 0, 2], port));
    let own = format!("http://127.0.0.2:{port}");
    let mut socket = open(addr, ALICE, &[&own]).await.unwrap();
    assert!(is_served(&ask(&mut socket, 4).await.unwrap()));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_server_on_every_address_lets_in_no_page() {
    let port = websocket_on("0.0.0.0", |transport| transport);
    let addr = SocketAddr::from(([127, 0, 0, 2], port));
    for host in ["127.0.0.2", "localhost", "127.0.0.1", "app.example.com"] {
        let origin = format!("http://{host}:{port}");
        let refused = open(addr, ALICE, &[&origin]).await.err();
        assert_eq!(refused, Some(Some(403)), "{origin}");
    }
    // A client that is not a web page sends no `Origin`.
    let mut socket = open(addr, ALICE, &[]).await.unwrap();
    assert!(is_served(&ask(&mut socket, 4).await.unwrap()));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_list_of_pages_is_not_added_to() {
    let port = websocket_on("127.0.0.2", |transport| {
        let app = vec!["https://app.example.com".to_string()];
        transport.with_allowed_origins(AllowedOrigins::explicit(app))
    });
    let addr = SocketAddr::from(([127, 0, 0, 2], port));
    // The server's own page, which only the default would let in.
    let own = format!("http://127.0.0.2:{port}");
    let refused = open(addr, ALICE, &[&own]).await.err();
    assert_eq!(refused, Some(Some(403)));
}

/// A streamable HTTP server bound to `bind`, and the port it got.
async fn http_on(bind: &str, config: StreamableHttpServerConfig) -> u16 {
    let server = Arc::new(Mutex::new(server(login())));
    let bind = bind.parse().unwrap();
    let (addr, _task) = StreamableHttpServer::with_config(bind, server, config)
        .start()
        .await
        .unwrap();
    addr.port()
}

/// Whether a page at `origin` is served by `ip:port`, and told so by CORS.
async fn page_is_served(ip: &str, port: u16, origin: &str) -> bool {
    let response = reqwest::Client::new()
        .post(format!("http://{ip}:{port}/"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("authorization", ALICE.unwrap())
        .header("origin", origin)
        .body(body(0))
        .send()
        .await
        .unwrap();
    let named = response
        .headers()
        .contains_key("access-control-allow-origin");
    let status = response.status().as_u16();
    assert_eq!(named, status != 403, "{origin}: {status}");
    status == 200
}

#[tokio::test]
async fn an_http_server_lets_in_pages_from_the_port_it_got() {
    let port = http_on("127.0.0.1:0", StreamableHttpServerConfig::default()).await;
    for host in ["127.0.0.1", "localhost"] {
        let own = format!("http://{host}:{port}");
        assert!(page_is_served("127.0.0.1", port, &own).await, "{own}");
        let other = format!("http://{host}:{}", port ^ 1);
        assert!(!page_is_served("127.0.0.1", port, &other).await, "{other}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_http_server_on_127_0_0_2_lets_in_its_own_pages() {
    let port = http_on("127.0.0.2:0", StreamableHttpServerConfig::default()).await;
    let own = format!("http://127.0.0.2:{port}");
    assert!(page_is_served("127.0.0.2", port, &own).await);
}

#[tokio::test]
async fn an_http_server_on_every_address_lets_in_only_named_pages() {
    let port = http_on("0.0.0.0:0", StreamableHttpServerConfig::default()).await;
    for host in ["127.0.0.1", "localhost"] {
        let page = format!("http://{host}:{port}");
        assert!(!page_is_served("127.0.0.1", port, &page).await, "{page}");
    }
    // A client that is not a web page sends no `Origin`.
    let plain = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("authorization", ALICE.unwrap())
        .body(body(0))
        .send()
        .await
        .unwrap();
    assert_eq!(plain.status().as_u16(), 200);

    let app = "https://app.example.com";
    let config = StreamableHttpServerConfig {
        allowed_origins: Some(AllowedOrigins::explicit(vec![
            app.to_string(),
            format!("http://127.0.0.1:{port}"),
        ])),
        ..Default::default()
    };
    let named = http_on("0.0.0.0:0", config).await;
    assert!(page_is_served("127.0.0.1", named, app).await);
}

// --- who the provider lets in -----------------------------------------------

#[tokio::test]
async fn a_login_the_provider_still_takes_is_served_over_http() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let past = Login {
        ends: Some(now.as_secs() - 120),
        ..login()
    };
    assert_eq!(over_http_with(past, ALICE).await, EVERYTHING);
}

// --- the answer that is owed ------------------------------------------------

/// Signs the caller out.
struct Logout(Arc<AtomicBool>);

#[async_trait]
impl ToolHandler for Logout {
    async fn handle(&self, _args: Value, _extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        self.0.store(true, Ordering::SeqCst);
        Ok(json!("signed out"))
    }
}

/// What a client gets for a call that signs it out and a ping sent with it.
async fn signs_out_and_pings() -> Vec<Value> {
    let login = login();
    let logout = Logout(login.revoked.clone());
    let server = builder()
        .tool("logout", logout)
        .auth_provider(login.clone())
        .build()
        .unwrap();
    let addr = websocket(server, |t| t.with_auth_provider(Arc::new(login)));
    let mut socket = open(addr, ALICE, &[]).await.unwrap();
    for request in [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "logout", "arguments": {} } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    ] {
        let message = Message::Text(request.to_string().into());
        socket.feed(message).await.unwrap();
    }
    socket.flush().await.unwrap();
    let mut got = Vec::new();
    let reading = async {
        while let Some(Ok(message)) = socket.next().await {
            if let Message::Text(text) = message {
                got.push(serde_json::from_str(&text).unwrap());
            }
        }
    };
    tokio::time::timeout(PATIENCE, reading)
        .await
        .expect("not closed");
    got
}

async fn the_served_answer_comes_before_the_refusal() {
    for _ in 0..10 {
        let got = signs_out_and_pings().await;
        let ids: Vec<_> = got.iter().map(|answer| answer["id"].clone()).collect();
        assert_eq!(ids, [1, 2], "{got:?}");
        assert!(is_served(&got[0]) && !is_served(&got[1]), "{got:?}");
    }
}

#[tokio::test]
async fn an_owed_answer_is_sent_on_one_thread() {
    the_served_answer_comes_before_the_refusal().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn an_owed_answer_is_sent_on_many_threads() {
    the_served_answer_comes_before_the_refusal().await;
}

// --- the axum router's default ----------------------------------------------

/// [`router_with_config`] on a listener of its own, and the port it got.
async fn router_on(allowed: impl FnOnce(u16) -> Option<AllowedOrigins>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = RouterConfig {
        allowed_origins: allowed(port),
        ..Default::default()
    };
    let server = Arc::new(Mutex::new(server(login())));
    let app = router_with_config(server, config);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// The page CORS names in its answer to a preflight from `origin`.
async fn preflight_names(port: u16, origin: &str) -> Option<String> {
    let response = reqwest::Client::new()
        .request(
            reqwest::Method::OPTIONS,
            format!("http://127.0.0.1:{port}/"),
        )
        .header("origin", origin)
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    let named = response.headers().get("access-control-allow-origin");
    named.map(|value| value.to_str().unwrap().to_owned())
}

/// The status of a `POST` written out by hand, with `headers` as its first ones.
async fn status_of(port: u16, headers: &[String]) -> u16 {
    let body = body(0);
    let headers = headers.join("\r\n");
    let request = format!(
        "POST / HTTP/1.1\r\n{headers}\r\ncontent-type: application/json\r\n\
         accept: application/json, text/event-stream\r\nauthorization: Bearer alice\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut status = [0; 12];
    tokio::time::timeout(PATIENCE, socket.read_exact(&mut status))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&status[9..]).parse().unwrap()
}

#[tokio::test]
async fn a_router_lets_in_the_page_it_serves_and_no_other_local_one() {
    let port = router_on(|_| None).await;
    for scheme in ["http", "https"] {
        let own = format!("{scheme}://127.0.0.1:{port}");
        assert!(page_is_served("127.0.0.1", port, &own).await, "{own}");
        assert_eq!(preflight_names(port, &own).await, Some(own));
    }
    for other in [
        format!("http://127.0.0.1:{}", port ^ 1),
        format!("http://localhost:{port}"),
        "http://localhost".to_string(),
    ] {
        assert!(!page_is_served("127.0.0.1", port, &other).await, "{other}");
        assert_eq!(preflight_names(port, &other).await, None, "{other}");
    }
    // A client that is not a web page sends no `Origin`.
    assert_eq!(
        status_of(port, &[format!("host: localhost:{port}")]).await,
        200
    );
}

#[tokio::test]
async fn a_router_reads_the_page_against_one_host() {
    let port = router_on(|_| None).await;
    let host = |value: &str| format!("host: {value}");
    let origin = |value: &str| format!("origin: {value}");
    // No port is the default port of the page's scheme.
    for (to, from) in [
        ("127.0.0.1", "http://127.0.0.1"),
        ("127.0.0.1", "http://127.0.0.1:80"),
        ("localhost:443", "https://localhost"),
        ("[::1]:5", "http://[::1]:5"),
    ] {
        let status = status_of(port, &[host(to), origin(from)]).await;
        assert_eq!(status, 200, "{to} {from}");
    }
    let own = format!("127.0.0.1:{port}");
    let page = format!("http://{own}");
    for headers in [
        vec![host("127.0.0.1"), origin(&page)],
        vec![host("app.example.com"), origin("http://app.example.com")],
        vec![origin(&page)],
        vec![host(&own), host(&own), origin(&page)],
        vec![host(&own), origin(&page), origin(&page)],
    ] {
        assert_eq!(status_of(port, &headers).await, 403, "{headers:?}");
    }
}

#[tokio::test]
async fn a_router_s_named_pages_are_read_as_before() {
    let app = "https://app.example.com";
    let listed = router_on(|port| {
        let own = format!("http://127.0.0.1:{port}");
        Some(AllowedOrigins::explicit(vec![app.to_string(), own]))
    })
    .await;
    assert!(page_is_served("127.0.0.1", listed, app).await);
    assert_eq!(preflight_names(listed, app).await, Some(app.to_string()));
    let local = format!("http://localhost:{listed}");
    assert!(!page_is_served("127.0.0.1", listed, &local).await);

    let any = router_on(|_| Some(AllowedOrigins::any())).await;
    assert!(page_is_served("127.0.0.1", any, "https://other.example.com").await);
    assert_eq!(preflight_names(any, app).await, Some("*".to_string()));
}

#[tokio::test]
async fn the_log_names_the_host_that_was_refused() {
    capture_log();
    let port = http_on("127.0.0.1:0", StreamableHttpServerConfig::default()).await;
    let hosts = [
        "host: localhost".to_string(),
        "host: app.example.com".to_string(),
    ];
    assert_eq!(status_of(port, &hosts).await, 403);
    let lines = logged().join("\n");
    assert!(lines.contains("host=app.example.com"), "{lines}");
}
