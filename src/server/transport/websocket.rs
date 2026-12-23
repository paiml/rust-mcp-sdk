//! WebSocket server transport implementation.

use super::handshake::{next_until, Admitted, Counted, Doorkeeper, Taken, Waiting, CLOSE_DEADLINE};
use crate::error::{Error, Result};
use crate::server::allowed_origins::AllowedOrigins;
use crate::server::auth::{ingress, AuthProvider};
use crate::shared::{Transport, TransportMessage};
use async_trait::async_trait;
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use tokio::net::TcpListener;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::{mpsc, oneshot, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use tokio::task::JoinSet;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::{timeout, timeout_at, Instant};
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::WebSocketStream;
use tracing::{error, info, warn};

/// How many clients may be in their handshake, or waiting to be taken, at once.
const MAX_HANDSHAKES: usize = 64;

/// Configuration for WebSocket server transport.
#[derive(Debug, Clone)]
pub struct WebSocketServerConfig {
    /// Address to bind to
    pub bind_addr: SocketAddr,
    /// Maximum frame size in bytes
    pub max_frame_size: Option<usize>,
    /// Maximum message size in bytes
    pub max_message_size: Option<usize>,
    /// Whether to accept unmasked frames from clients
    pub accept_unmasked_frames: bool,
}

impl Default for WebSocketServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:9001".parse().expect("Valid default address"),
            max_frame_size: Some(64 * 1024 * 1024),   // 64MB
            max_message_size: Some(64 * 1024 * 1024), // 64MB
            accept_unmasked_frames: false,
        }
    }
}

/// WebSocket server transport that accepts incoming connections.
///
/// The opening handshake reads two headers.
///
/// - `Origin`, sent by browsers: a web page that may not connect is answered
///   `403`; see [`Self::with_allowed_origins`]. Some client libraries send one by
///   default, and are treated like the page it names.
/// - `Authorization`: [`Server::run`](crate::Server::run) hands it to the server's
///   auth provider when the connection opens and, once accepted, again for each
///   request. With [`Self::with_auth_provider`] a client it does not let in is
///   answered `401` before it gets a connection, and one that got it is
///   disconnected when the login it opened with expires.
///
/// A browser can not send `Authorization` when it opens a WebSocket, so pages
/// that sign in use streamable HTTP.
///
/// A client that is seen to take nothing for a minute while a message waits for
/// it is disconnected. When its login expires on a transport that has the
/// provider, what is being sent has five seconds more, and what is still queued
/// is dropped. After [`close`](Transport::close), what is queued has at most a
/// minute more; a client may lose the end of it when the server has not read
/// everything that client sent.
///
/// # Examples
///
/// ```rust,no_run
/// # async fn example(login: std::sync::Arc<dyn pmcp::server::auth::AuthProvider>) -> pmcp::Result<()> {
/// use pmcp::server::transport::{AllowedOrigins, WebSocketServerTransport};
///
/// let mut transport = WebSocketServerTransport::default_server()
///     .with_auth_provider(login.clone())
///     .with_allowed_origins(AllowedOrigins::explicit(vec!["https://app.example.com".into()]));
/// transport.bind().await?;
/// transport.accept().await?;
/// pmcp::Server::builder()
///     .name("notes")
///     .version("1.0.0")
///     .auth_provider_arc(login)
///     .build()?
///     .run(transport)
///     .await
/// # }
/// ```
pub struct WebSocketServerTransport {
    config: WebSocketServerConfig,
    doorkeeper: Doorkeeper,
    /// What the connected client sent as `Authorization`.
    credential: Option<String>,
    listener: Option<TcpListener>,
    /// Clients asking to be let in. Kept here, so that one is not lost when
    /// [`Self::accept`] returns another or is dropped.
    handshakes: JoinSet<(Result<Waiting>, SocketAddr)>,
    /// [`WRITE_DEADLINE`], unless a test cannot wait that long.
    write_deadline: Duration,
    // Channels for communicating with the active connection
    incoming_rx: Arc<Mutex<Option<mpsc::Receiver<TransportMessage>>>>,
    outgoing_tx: Arc<Mutex<Option<mpsc::Sender<TransportMessage>>>>,
}

impl WebSocketServerTransport {
    /// Create a new WebSocket server transport with the given configuration.
    pub fn new(config: WebSocketServerConfig) -> Self {
        Self {
            doorkeeper: Doorkeeper {
                origins: AllowedOrigins::from_bind_addr(config.bind_addr),
                provider: None,
            },
            credential: None,
            config,
            listener: None,
            handshakes: JoinSet::new(),
            write_deadline: WRITE_DEADLINE,
            incoming_rx: Arc::new(Mutex::new(None)),
            outgoing_tx: Arc::new(Mutex::new(None)),
        }
    }

    /// Create a new WebSocket server transport with default configuration.
    pub fn default_server() -> Self {
        Self::new(WebSocketServerConfig::default())
    }

    /// Say which web pages may connect. The default is
    /// [`AllowedOrigins::from_bind_addr`] of the address in the configuration.
    ///
    /// Call it before [`Self::bind`], which puts the port it got into a list that
    /// was made for port 0.
    #[must_use]
    pub fn with_allowed_origins(mut self, origins: AllowedOrigins) -> Self {
        self.doorkeeper.origins = origins;
        self
    }

    /// Answer `401` to a client this provider does not let in, before it gets a
    /// connection.
    ///
    /// Pass the provider the server has. The server does its own checks either way.
    #[must_use]
    pub fn with_auth_provider(mut self, provider: Arc<dyn AuthProvider>) -> Self {
        self.doorkeeper.provider = Some(provider);
        self
    }

    /// Bind and start listening for connections.
    pub async fn bind(&mut self) -> Result<()> {
        let listener = TcpListener::bind(&self.config.bind_addr)
            .await
            .map_err(|e| {
                Error::internal(format!(
                    "Failed to bind to {}: {}",
                    self.config.bind_addr, e
                ))
            })?;
        self.doorkeeper.origins.set_real_port(listener.local_addr());
        info!("WebSocket server listening on {}", self.config.bind_addr);
        self.listener = Some(listener);
        Ok(())
    }

    /// Wait for a client that is let in.
    ///
    /// Each client is asked in a task of its own, so a slow one delays nobody.
    /// None is upgraded before it is taken here, so one that nobody takes does
    /// not look connected.
    async fn next_client(&mut self) -> Result<(Admitted, SocketAddr)> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| Error::internal("Server not bound"))?;
        loop {
            tokio::select! {
                accepted = listener.accept(), if self.handshakes.len() < MAX_HANDSHAKES => {
                    let (tcp_stream, peer_addr) = accepted.map_err(|e| {
                        Error::internal(format!("Failed to accept connection: {}", e))
                    })?;
                    info!("Accepting WebSocket connection from {}", peer_addr);
                    let doorkeeper = self.doorkeeper.clone();
                    self.handshakes
                        .spawn(async move { (doorkeeper.check(tcp_stream).await, peer_addr) });
                },
                Some(done) = self.handshakes.join_next() => match done {
                    Ok((Ok(waiting), peer_addr)) => {
                        if let Some(admitted) = self.doorkeeper.take(waiting).await {
                            return Ok((admitted, peer_addr));
                        }
                        warn!(
                            "WebSocket client {} was not taken: it left or spoke early, or its \
                             login ended",
                            peer_addr
                        );
                    },
                    // One bad client must not end a server that waits for a good one.
                    Ok((Err(e), peer_addr)) => {
                        warn!("WebSocket client {} was turned away: {}", peer_addr, e);
                    },
                    Err(e) => warn!("A WebSocket handshake did not finish: {}", e),
                },
            }
        }
    }

    /// Accept the next incoming connection and start handling it.
    ///
    /// This will wait for a client to connect, establish the WebSocket handshake,
    /// and spawn background tasks to handle the message flow. A client that is
    /// refused, or whose handshake fails, does not end the wait.
    pub async fn accept(&mut self) -> Result<()> {
        // Taken first: once a client is upgraded, nothing here may wait.
        let mut incoming = self.incoming_rx.clone().lock_owned().await;
        let mut outgoing = self.outgoing_tx.clone().lock_owned().await;
        let (admitted, peer_addr) = self.next_client().await?;
        let ws_stream = admitted.stream;
        self.credential = admitted.credential;

        info!("WebSocket connection established with {}", peer_addr);

        // Create channels for message passing
        let (outgoing_tx, outgoing_rx) = mpsc::channel::<TransportMessage>(100);
        let (incoming_tx, incoming_rx) = mpsc::channel::<TransportMessage>(100);

        // Store the channels
        *incoming = Some(incoming_rx);
        *outgoing = Some(outgoing_tx);

        // Create channel for ping/pong messages
        let (pong_tx, pong_rx) = mpsc::channel::<Vec<u8>>(10);

        let (ws_sink, ws_stream) = ws_stream.split();

        // Dropped when the outgoing task ends, which ends the incoming one: a
        // transport that was closed must not leave the client's socket open.
        let (writer_lives, writer_ended) = oneshot::channel::<()>();

        // Spawn task to handle outgoing messages and pongs
        let pace = Pace {
            taken: admitted.taken,
            limit: self.write_deadline,
            end: None,
        };
        // The login is watched here too: the server that runs this transport
        // may have no provider of its own to watch it.
        let ends = admitted.caller.and_then(|caller| caller.expires_at);
        tokio::spawn(write_outgoing(
            ws_sink,
            outgoing_rx,
            pong_rx,
            pace,
            ends,
            writer_lives,
        ));

        // Spawn task to handle incoming messages
        tokio::spawn(read_incoming(ws_stream, incoming_tx, pong_tx, writer_ended));

        Ok(())
    }
}

/// How long a client may take nothing, and how long after a close it may still
/// take what is queued.
const WRITE_DEADLINE: Duration = Duration::from_secs(60);
/// How often a waiting write looks at the client and for a close.
const LOOK: Duration = Duration::from_millis(100);

/// How long writing to one client may go on.
struct Pace {
    taken: Taken,
    /// [`WRITE_DEADLINE`], unless a test cannot wait that long.
    limit: Duration,
    /// Once the transport is closed or dropped, when it ends in any case.
    end: Option<Instant>,
}

/// Drive one write for as long as the client keeps taking bytes. `false` ends
/// the connection: the write failed, or the client took too long.
async fn keep_writing(
    write: impl Future<Output = std::result::Result<(), WsError>>,
    outgoing_rx: &mpsc::Receiver<TransportMessage>,
    pace: &mut Pace,
) -> bool {
    tokio::pin!(write);
    // Most writes are done at once. Those read no clock: on some machines that
    // takes longer than anything else here.
    if let Poll::Ready(written) = futures::poll!(&mut write) {
        return is_written(&written);
    }
    let mut last_byte = Instant::now();
    loop {
        let now = Instant::now();
        if pace.taken.moved() {
            last_byte = now;
        }
        if pace.end.is_none() && outgoing_rx.is_closed() {
            pace.end = Some(now + pace.limit);
        }
        let idle = last_byte + pace.limit;
        let until = pace.end.map_or(idle, |end| end.min(idle));
        if now >= until {
            warn!("The WebSocket client is not reading; dropping the connection");
            return false;
        }
        if let Ok(written) = timeout_at(until.min(now + LOOK), &mut write).await {
            return is_written(&written);
        }
    }
}

/// Whether a frame went out. The reason is logged when it did not.
fn is_written(written: &std::result::Result<(), WsError>) -> bool {
    if let Err(e) = written {
        error!("Failed to send WebSocket frame: {}", e);
    }
    written.is_ok()
}

/// A message as the text frame that carries it.
fn text_frame(msg: &TransportMessage) -> Option<Message> {
    let json_bytes = match crate::shared::stdio::StdioTransport::serialize_message(msg) {
        Ok(bytes) => bytes,
        Err(e) => {
            error!("Failed to serialize message: {}", e);
            return None;
        },
    };
    match String::from_utf8(json_bytes) {
        Ok(json) => Some(Message::Text(json.into())),
        Err(e) => {
            error!("Failed to convert to UTF-8: {}", e);
            None
        },
    }
}

/// Send what is queued until the transport is closed or a write fails.
async fn write_queued(
    ws_sink: &mut SplitSink<WebSocketStream<Counted>, Message>,
    outgoing_rx: &mut mpsc::Receiver<TransportMessage>,
    mut pong_rx: mpsc::Receiver<Vec<u8>>,
    mut pace: Pace,
) {
    loop {
        let frame = tokio::select! {
            outgoing = outgoing_rx.recv() => {
                let Some(msg) = outgoing else {
                    // The transport was closed or dropped: say goodbye.
                    keep_writing(ws_sink.close(), outgoing_rx, &mut pace).await;
                    break;
                };
                let Some(frame) = text_frame(&msg) else { continue };
                frame
            }
            Some(data) = pong_rx.recv() => Message::Pong(data.into()),
        };
        if !keep_writing(ws_sink.send(frame), outgoing_rx, &mut pace).await {
            break;
        }
    }
}

/// Send the server's messages and pongs until the transport or the client is
/// gone, or the client's login ends.
async fn write_outgoing(
    mut ws_sink: SplitSink<WebSocketStream<Counted>, Message>,
    mut outgoing_rx: mpsc::Receiver<TransportMessage>,
    pong_rx: mpsc::Receiver<Vec<u8>>,
    pace: Pace,
    ends: Option<u64>,
    writer_lives: oneshot::Sender<()>,
) {
    let login_ended = tokio::select! {
        biased;
        () = ingress::login_over(ends) => true,
        () = write_queued(&mut ws_sink, &mut outgoing_rx, pong_rx, pace) => false,
    };
    if login_ended {
        // Nothing more is taken from the client or for it, then goodbye.
        drop((writer_lives, outgoing_rx));
        let _ = timeout(CLOSE_DEADLINE, ws_sink.close()).await;
    }
}

/// Queue one text message. `false` when nobody is left to take it.
async fn queue_text(text: &[u8], incoming_tx: &mpsc::Sender<TransportMessage>) -> bool {
    match crate::shared::stdio::StdioTransport::parse_message(text) {
        Ok(msg) => {
            if let Err(e) = incoming_tx.send(msg).await {
                error!("Failed to queue incoming message: {}", e);
                return false;
            }
        },
        Err(e) => {
            error!("Failed to parse message: {}", e);
        },
    }
    true
}

/// Queue the client's messages until it leaves or the writing side has ended.
async fn read_incoming(
    mut ws_stream: SplitStream<WebSocketStream<Counted>>,
    incoming_tx: mpsc::Sender<TransportMessage>,
    pong_tx: mpsc::Sender<Vec<u8>>,
    mut writer_ended: oneshot::Receiver<()>,
) {
    while let Some(result) = next_until(&mut ws_stream, &mut writer_ended).await {
        match result {
            Ok(Message::Text(text)) => {
                // Waiting for room, it still has to see that the writer ended.
                let queued = tokio::select! {
                    biased;
                    _ = &mut writer_ended => false,
                    queued = queue_text(text.as_bytes(), &incoming_tx) => queued,
                };
                if !queued {
                    break;
                }
            },
            Ok(Message::Binary(_)) => {
                warn!("Received binary message, ignoring");
            },
            Ok(Message::Close(_)) => {
                info!("WebSocket closed by peer");
                break;
            },
            Ok(Message::Ping(data)) => {
                // Queue pong response
                if let Err(e) = pong_tx.send(data.to_vec()).await {
                    error!("Failed to queue pong: {}", e);
                    break;
                }
            },
            Ok(_) => {
                // All message types, ignore (including Pong)
            },
            Err(e) => {
                error!("WebSocket error: {}", e);
                break;
            },
        }
    }

    // Connection closed, cleanup
    info!("WebSocket connection closed");
}

#[async_trait]
impl Transport for WebSocketServerTransport {
    async fn send(&mut self, message: TransportMessage) -> Result<()> {
        let tx_guard = self.outgoing_tx.lock().await;
        let tx = tx_guard
            .as_ref()
            .ok_or_else(|| Error::internal("No active connection"))?;

        let result = tx
            .send(message)
            .await
            .map_err(|_| Error::internal("Failed to send message"));
        drop(tx_guard);
        result?;

        Ok(())
    }

    async fn receive(&mut self) -> Result<TransportMessage> {
        let mut rx_guard = self.incoming_rx.lock().await;
        let rx = rx_guard
            .as_mut()
            .ok_or_else(|| Error::internal("No active connection"))?;

        let result = rx
            .recv()
            .await
            .ok_or_else(|| Error::internal("Connection closed"));
        drop(rx_guard);
        result
    }

    async fn close(&mut self) -> Result<()> {
        // Clear the channels to signal closure
        *self.incoming_rx.lock().await = None;
        *self.outgoing_tx.lock().await = None;
        self.credential = None;

        info!("WebSocket server transport closed");
        Ok(())
    }

    fn is_connected(&self) -> bool {
        // Check if we have active channels
        futures::executor::block_on(async { self.outgoing_tx.lock().await.is_some() })
    }

    fn transport_type(&self) -> &'static str {
        "websocket-server"
    }

    fn credential(&self) -> Option<String> {
        self.credential.clone()
    }
}

impl std::fmt::Debug for WebSocketServerTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSocketServerTransport")
            .field("config", &self.config)
            .field("listener", &self.listener.is_some())
            .field("has_active_connection", &self.is_connected())
            .finish()
    }
}

/// Builder for WebSocket server transport.
#[derive(Debug)]
pub struct WebSocketServerBuilder {
    config: WebSocketServerConfig,
}

impl WebSocketServerBuilder {
    /// Create a new builder with default configuration.
    pub fn new() -> Self {
        Self {
            config: WebSocketServerConfig::default(),
        }
    }

    /// Set the bind address.
    pub fn bind_addr(mut self, addr: SocketAddr) -> Self {
        self.config.bind_addr = addr;
        self
    }

    /// Set the maximum frame size.
    pub fn max_frame_size(mut self, size: usize) -> Self {
        self.config.max_frame_size = Some(size);
        self
    }

    /// Set the maximum message size.
    pub fn max_message_size(mut self, size: usize) -> Self {
        self.config.max_message_size = Some(size);
        self
    }

    /// Set whether to accept unmasked frames.
    pub fn accept_unmasked_frames(mut self, accept: bool) -> Self {
        self.config.accept_unmasked_frames = accept;
        self
    }

    /// Build the transport.
    pub fn build(self) -> WebSocketServerTransport {
        WebSocketServerTransport::new(self.config)
    }
}

impl Default for WebSocketServerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_default() {
        let config = WebSocketServerConfig::default();
        assert_eq!(config.bind_addr.to_string(), "127.0.0.1:9001");
        assert_eq!(config.max_frame_size, Some(64 * 1024 * 1024));
        assert!(!config.accept_unmasked_frames);
    }

    #[test]
    fn test_builder() {
        let transport = WebSocketServerBuilder::new()
            .bind_addr("127.0.0.1:9002".parse().unwrap())
            .max_frame_size(1024 * 1024)
            .max_message_size(2 * 1024 * 1024)
            .accept_unmasked_frames(true)
            .build();

        assert_eq!(transport.config.bind_addr.to_string(), "127.0.0.1:9002");
        assert_eq!(transport.config.max_frame_size, Some(1024 * 1024));
        assert_eq!(transport.config.max_message_size, Some(2 * 1024 * 1024));
        assert!(transport.config.accept_unmasked_frames);
    }

    #[tokio::test]
    async fn pages_must_use_the_port_picked_at_bind() {
        let mut server = WebSocketServerTransport::new(WebSocketServerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        });
        server.bind().await.unwrap();
        let port = server
            .listener
            .as_ref()
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let lets_in = |port: u16| {
            let page = format!("http://127.0.0.1:{port}").parse().unwrap();
            server.doorkeeper.origins.is_allowed_origin(&page)
        };
        assert!(lets_in(port));
        assert!(!lets_in(port ^ 1));

        // Bound once more, to another port: the first is still taken.
        let first = server.listener.take();
        server.bind().await.unwrap();
        let next = server.listener.as_ref().unwrap().local_addr().unwrap();
        let lets_in = |port: u16| {
            let page = format!("http://127.0.0.1:{port}").parse().unwrap();
            server.doorkeeper.origins.is_allowed_origin(&page)
        };
        assert!(lets_in(next.port()));
        assert!(!lets_in(port), "the port of the first time");
        drop(first);
    }

    use super::super::handshake::slow;
    use crate::server::auth::AuthContext;
    use crate::{RequestHandlerExtra, Server, ToolHandler};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;
    use tokio::time::timeout;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    /// Lets in anyone; a login ends at the given second.
    struct Ending(Option<u64>);

    #[async_trait]
    impl AuthProvider for Ending {
        async fn validate_request(&self, _: Option<&str>) -> Result<Option<AuthContext>> {
            let mut caller = AuthContext::new("alice");
            caller.expires_at = self.0;
            Ok(Some(caller))
        }
    }

    /// Answers with a quarter of a mebibyte.
    struct Big;

    #[async_trait]
    impl ToolHandler for Big {
        async fn handle(
            &self,
            _: serde_json::Value,
            _: RequestHandlerExtra,
        ) -> Result<serde_json::Value> {
            Ok(serde_json::Value::String("x".repeat(256 * 1024)))
        }
    }

    /// A server with no provider of its own.
    fn open_server() -> Server {
        Server::builder()
            .name("writes")
            .version("1.0.0")
            .tool("big", Big)
            .build()
            .unwrap()
    }

    async fn bound(write_deadline: Duration) -> (WebSocketServerTransport, SocketAddr) {
        let mut transport = WebSocketServerTransport::new(WebSocketServerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        });
        transport.write_deadline = write_deadline;
        transport.bind().await.unwrap();
        let addr = transport.listener.as_ref().unwrap().local_addr().unwrap();
        (transport, addr)
    }

    /// A transport with a slow client on it.
    async fn with_slow_client(write_deadline: Duration) -> (WebSocketServerTransport, TcpStream) {
        let (mut transport, addr) = bound(write_deadline).await;
        let (accepted, client) = tokio::join!(transport.accept(), slow::client(addr));
        accepted.unwrap();
        (transport, client)
    }

    #[tokio::test]
    async fn a_slow_reader_gets_the_whole_of_a_long_message() {
        let (mut transport, mut client) = with_slow_client(Duration::from_secs(5)).await;
        let (message, wire) = slow::large(32);
        transport.send(message).await.unwrap();
        let length = slow::length(&mut client).await;
        assert_eq!(length, wire.len());
        let got = slow::read(&mut client, length).await;
        assert_eq!(got.len(), length, "cut off");
        assert!(got == wire, "not the bytes that were sent");
    }

    #[tokio::test]
    async fn a_client_that_stops_part_way_is_given_up_on() {
        let (mut transport, mut client) = with_slow_client(Duration::from_secs(2)).await;
        transport.send(slow::large(32).0).await.unwrap();
        let length = slow::length(&mut client).await;
        assert_eq!(slow::read(&mut client, 1 << 20).await.len(), 1 << 20);
        tokio::time::sleep(Duration::from_secs(6)).await;
        let rest = slow::read(&mut client, length).await;
        assert!((1 << 20) + rest.len() < length, "still being written");
    }

    #[tokio::test]
    async fn what_is_queued_at_close_reaches_a_slow_reader() {
        let (mut transport, mut client) = with_slow_client(WRITE_DEADLINE).await;
        let (message, wire) = slow::large(48);
        transport.send(message).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        transport.close().await.unwrap();
        let length = slow::length(&mut client).await;
        let got = slow::read(&mut client, length).await;
        assert_eq!(got.len(), length, "cut off");
        assert!(got == wire, "not the bytes that were sent");
    }

    #[tokio::test]
    async fn a_close_ends_a_slow_download_in_the_end() {
        let (mut transport, mut client) = with_slow_client(Duration::from_secs(3)).await;
        transport.send(slow::large(48).0).await.unwrap();
        transport.close().await.unwrap();
        let length = slow::length(&mut client).await;
        let got = slow::read(&mut client, length).await;
        assert!(got.len() < length, "written past the limit");
    }

    #[tokio::test]
    async fn close_lets_go_of_a_client_that_stopped_reading() {
        let (transport, addr) = bound(Duration::from_secs(2)).await;
        let mut transport = transport.with_auth_provider(Arc::new(Ending(None)));
        let mut client = signed_in(&mut transport, addr).await;
        assert_eq!(transport.credential().as_deref(), Some(TOKEN));
        for _ in 0..8 {
            transport.send(slow::large(4).0).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        transport.close().await.unwrap();
        assert_eq!(transport.credential(), None, "close forgets the credential");

        tokio::time::sleep(Duration::from_secs(6)).await;
        let mut read = 0;
        while let Ok(Some(Ok(message))) = timeout(Duration::from_secs(10), client.next()).await {
            read += u32::from(message.is_text());
        }
        assert!(read < 8, "the rest was still being written: {read}");
    }

    const TOKEN: &str = "Bearer alice";

    type Client = WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

    /// A client that sends its token, let in by `transport`.
    async fn signed_in(transport: &mut WebSocketServerTransport, addr: SocketAddr) -> Client {
        let mut upgrade = format!("ws://{addr}/").into_client_request().unwrap();
        let token = TOKEN.parse().unwrap();
        upgrade.headers_mut().insert("authorization", token);
        let (accepted, client) = tokio::join!(
            transport.accept(),
            tokio_tungstenite::connect_async(upgrade)
        );
        accepted.unwrap();
        client.unwrap().0
    }

    /// Such a client on a transport that is being run.
    async fn run_for(
        mut transport: WebSocketServerTransport,
        addr: SocketAddr,
    ) -> (tokio::task::JoinHandle<Result<()>>, Client) {
        let client = signed_in(&mut transport, addr).await;
        (tokio::spawn(open_server().run(transport)), client)
    }

    fn call(id: u32) -> Message {
        let call = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"big","arguments":{{}}}}}}"#
        );
        Message::Text(call.into())
    }

    #[tokio::test]
    async fn a_client_that_stopped_reading_does_not_stall_the_server() {
        let (transport, addr) = bound(Duration::from_secs(2)).await;
        let (run, mut client) = run_for(transport, addr).await;
        for id in 0..200 {
            client.send(call(id)).await.unwrap();
        }
        let ran = timeout(Duration::from_secs(25), run).await;
        ran.expect("run returns once a write waited too long")
            .unwrap()
            .unwrap();
        let mut answers = 0;
        while let Some(Ok(message)) = timeout(Duration::from_secs(10), client.next())
            .await
            .expect("the socket must be closed")
        {
            answers += u32::from(message.is_text());
        }
        assert!(answers < 100, "the writer went on");
    }

    #[tokio::test]
    async fn a_login_that_ends_closes_the_connection_of_a_server_without_a_provider() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let ends = Some(now.as_secs() + 5);
        let (transport, addr) = bound(WRITE_DEADLINE).await;
        let transport = transport.with_auth_provider(Arc::new(Ending(ends)));
        let (run, mut client) = run_for(transport, addr).await;
        client.send(call(1)).await.unwrap();
        let answer = timeout(Duration::from_secs(5), client.next()).await;
        assert!(answer.expect("served").unwrap().unwrap().is_text());

        let closed = async { while let Some(Ok(_)) = client.next().await {} };
        let closed = timeout(Duration::from_secs(20), closed).await;
        assert!(closed.is_ok(), "the connection outlives the login");
        let ran = timeout(Duration::from_secs(10), run).await;
        ran.expect("run returns").unwrap().unwrap();
        let mut byte = [0; 1];
        let tokio_tungstenite::MaybeTlsStream::Plain(socket) = client.get_mut() else {
            panic!("a plain socket");
        };
        let end = timeout(Duration::from_secs(10), socket.read(&mut byte)).await;
        assert!(matches!(end, Ok(Ok(0) | Err(_))), "the socket is open");
    }

    #[tokio::test]
    async fn a_login_s_end_is_not_missed_while_messages_wait_for_room() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let ends = Some(now.as_secs() + 5);
        let (transport, addr) = bound(WRITE_DEADLINE).await;
        let mut transport = transport.with_auth_provider(Arc::new(Ending(ends)));
        let (accepted, client) = tokio::join!(
            transport.accept(),
            tokio_tungstenite::connect_async(format!("ws://{addr}/"))
        );
        accepted.unwrap();
        let mut client = client.unwrap().0;
        // The program reads none of them: the queue has room for a hundred.
        for id in 0..150 {
            client.send(call(id)).await.unwrap();
        }
        let closed = async { while let Some(Ok(_)) = client.next().await {} };
        let closed = timeout(Duration::from_secs(20), closed).await;
        assert!(closed.is_ok(), "the connection outlives the login");
        let mut queued = 0;
        while transport.receive().await.is_ok() {
            queued += 1;
        }
        assert_eq!(queued, 100, "one was taken after the login's end");
    }
}
