//! Enhanced WebSocket server with multi-client support and advanced features.
//!
//! PMCP-4001: Complete WebSocket server implementation with:
//! - Multiple client connections
//! - Connection pooling
//! - Broadcast messaging
//! - Heartbeat/keepalive
//! - Advanced error recovery

use super::handshake::{Admitted, Counted, Doorkeeper, Taken, CLOSE_DEADLINE};
use crate::error::{Error, Result};
use crate::server::allowed_origins::AllowedOrigins;
use crate::server::auth::{ingress, AuthContext, AuthProvider};
use crate::shared::TransportMessage;
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, RwLock, Semaphore};
use tokio::task::coop::unconstrained;
use tokio::time::{interval, timeout};
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::WebSocketStream;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

/// Client connection identifier
pub type ClientId = Uuid;

/// How long a client may take nothing before it is given up on.
const WRITE_DEADLINE: Duration = Duration::from_mins(1);
/// The longest a waiting write goes without looking at the client.
const LOOK: Duration = Duration::from_secs(1);

/// Configuration for enhanced WebSocket server
#[derive(Debug, Clone)]
pub struct EnhancedWebSocketConfig {
    /// Address to bind to
    pub bind_addr: SocketAddr,
    /// Maximum concurrent connections. A client in its handshake takes a place
    /// too; with every place taken, a new connection is dropped without an answer.
    pub max_connections: usize,
    /// How long a client has to complete its handshake: the request itself gets
    /// at most 10 s and the auth provider at most 10 s, and both together no
    /// longer than this. It is also how long the provider has to answer
    /// [`EnhancedWebSocketServer::caller`]. A connection that is open is not
    /// limited by it.
    pub connection_timeout: Duration,
    /// How often silent clients are looked for and disconnected: those that for
    /// more than a minute sent no text message, ping or pong and were not seen
    /// taking a message that waited for them. What the server's own system
    /// accepts of such a message counts as taken. It must not be zero.
    pub heartbeat_interval: Duration,
    /// Maximum frame size
    pub max_frame_size: Option<usize>,
    /// Maximum message size  
    pub max_message_size: Option<usize>,
    /// Enable connection pooling
    pub enable_pooling: bool,
    /// Enable broadcast mode
    pub enable_broadcast: bool,
}

impl Default for EnhancedWebSocketConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:9001".parse().expect("Valid default"),
            max_connections: 100,
            connection_timeout: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(15),
            max_frame_size: Some(64 * 1024 * 1024),
            max_message_size: Some(64 * 1024 * 1024),
            enable_pooling: true,
            enable_broadcast: false,
        }
    }
}

/// Represents a single client connection
///
/// Not `Debug`: it holds the credential.
struct ClientConnection {
    #[allow(dead_code)]
    id: ClientId,
    #[allow(dead_code)]
    addr: SocketAddr,
    /// What the client sent as `Authorization`. A secret: never log it.
    credential: Option<String>,
    tx: mpsc::Sender<TransportMessage>,
    last_seen: std::time::Instant,
    /// Dropped with this entry, which closes the connection.
    _open: oneshot::Sender<()>,
}

/// What every connection of one server is served with.
#[derive(Clone)]
struct Shared {
    doorkeeper: Doorkeeper,
    clients: Arc<RwLock<HashMap<ClientId, ClientConnection>>>,
    incoming_tx: mpsc::Sender<(ClientId, TransportMessage)>,
    handshake_deadline: Duration,
    write_deadline: Duration,
}

/// Enhanced WebSocket server with multi-client support
///
/// It hands out messages; the program that runs it answers them. When that
/// program's server requires login, give this one the same provider with
/// [`Self::with_auth_provider`] and pass [`Self::caller`] on with every request:
/// a request without an identity is refused. Where login is optional, run a
/// request whose `caller` is `None` only while the client is still in
/// [`Self::get_connected_clients`].
///
/// A web page that may not connect is answered `403`; see
/// [`Self::with_allowed_origins`]. A browser can not send `Authorization` when it
/// opens a WebSocket, so pages that sign in use streamable HTTP. Some client
/// libraries send an `Origin` by default, and are treated like the page it names.
///
/// A client is disconnected when it is seen to take nothing for a minute while a
/// message waits for it, when the login it opened with expires, and when
/// [`Self::caller`], [`Self::shutdown`] or the
/// [heartbeat](EnhancedWebSocketConfig::heartbeat_interval) removes it. What is
/// being sent then has five seconds more, and what is still queued is dropped.
///
/// # Examples
///
/// ```rust,no_run
/// # use pmcp::server::{auth::AuthProvider, core::ProtocolHandler};
/// # use std::sync::Arc;
/// # async fn example(login: Arc<dyn AuthProvider>, server: Arc<dyn ProtocolHandler>) -> pmcp::Result<()> {
/// use pmcp::server::transport::{EnhancedWebSocketConfig, EnhancedWebSocketServer};
/// use pmcp::shared::TransportMessage;
///
/// let mut clients = EnhancedWebSocketServer::new(EnhancedWebSocketConfig::default())
///     .with_auth_provider(login);
/// clients.start().await?;
/// while let Ok((client, message)) = clients.receive_from_any().await {
///     if let TransportMessage::Request { id, request } = message {
///         let caller = clients.caller(client).await;
///         // `caller` disconnects a client whose login is no longer good: its
///         // request is not to be run as an anonymous one.
///         if caller.is_none() && !clients.get_connected_clients().await.contains(&client) {
///             continue;
///         }
///         let response = server.handle_request(id, request, caller).await;
///         let response = TransportMessage::Response(response);
///         // A client may have left in the meantime, which ends nothing else.
///         if let Err(e) = clients.send_to_client(client, response).await {
///             eprintln!("{e}");
///         }
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct EnhancedWebSocketServer {
    config: EnhancedWebSocketConfig,
    doorkeeper: Doorkeeper,
    listener: Option<Arc<TcpListener>>,
    clients: Arc<RwLock<HashMap<ClientId, ClientConnection>>>,
    incoming_tx: mpsc::Sender<(ClientId, TransportMessage)>,
    incoming_rx: Arc<RwLock<mpsc::Receiver<(ClientId, TransportMessage)>>>,
    shutdown_tx: Option<mpsc::Sender<()>>,
    /// A place for each of `max_connections`, however often the server is started.
    places: Arc<Semaphore>,
    /// [`WRITE_DEADLINE`], unless a test cannot wait that long.
    write_deadline: Duration,
}

impl std::fmt::Debug for EnhancedWebSocketServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnhancedWebSocketServer")
            .field("config", &self.config)
            .field("has_listener", &self.listener.is_some())
            .field("shutdown_tx", &self.shutdown_tx.is_some())
            .finish()
    }
}

impl EnhancedWebSocketServer {
    /// Create new enhanced WebSocket server
    pub fn new(config: EnhancedWebSocketConfig) -> Self {
        let (incoming_tx, incoming_rx) = mpsc::channel(1000);
        let places = config.max_connections.min(Semaphore::MAX_PERMITS);

        Self {
            doorkeeper: Doorkeeper {
                origins: AllowedOrigins::from_bind_addr(config.bind_addr),
                provider: None,
            },
            config,
            listener: None,
            clients: Arc::new(RwLock::new(HashMap::new())),
            incoming_tx,
            incoming_rx: Arc::new(RwLock::new(incoming_rx)),
            shutdown_tx: None,
            places: Arc::new(Semaphore::new(places)),
            write_deadline: WRITE_DEADLINE,
        }
    }

    /// Say which web pages may connect. The default is
    /// [`AllowedOrigins::from_bind_addr`] of the address in the configuration.
    ///
    /// Call it before [`Self::start`]: a started server keeps what it had then.
    #[must_use]
    pub fn with_allowed_origins(mut self, origins: AllowedOrigins) -> Self {
        self.doorkeeper.origins = origins;
        self
    }

    /// Answer `401` to a client this provider does not let in, and remember who
    /// the others are; see [`Self::caller`], which also disconnects a client
    /// whose login is no longer good.
    ///
    /// Call it before [`Self::start`]: a started server answers its clients with
    /// what it had then.
    #[must_use]
    pub fn with_auth_provider(mut self, provider: Arc<dyn AuthProvider>) -> Self {
        self.doorkeeper.provider = Some(provider);
        self
    }

    /// Start the server and bind to configured address
    pub async fn start(&mut self) -> Result<()> {
        let listener = TcpListener::bind(&self.config.bind_addr)
            .await
            .map_err(|e| {
                Error::internal(format!(
                    "Failed to bind to {}: {}",
                    self.config.bind_addr, e
                ))
            })?;

        self.doorkeeper.origins.set_real_port(listener.local_addr());
        info!(
            "Enhanced WebSocket server listening on {}",
            self.config.bind_addr
        );

        let listener = Arc::new(listener);
        self.listener = Some(listener.clone());

        // Start heartbeat task
        let (shutdown_tx, mut shutdown_rx) = mpsc::channel(1);
        self.shutdown_tx = Some(shutdown_tx);

        let clients = self.clients.clone();
        let heartbeat_interval = self.config.heartbeat_interval;

        tokio::spawn(async move {
            let mut ticker = interval(heartbeat_interval);

            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        Self::check_heartbeats(clients.clone()).await;
                    }
                    _ = shutdown_rx.recv() => {
                        info!("Heartbeat task shutting down");
                        break;
                    }
                }
            }
        });

        // Start accept loop
        let shared = self.shared();
        tokio::spawn(Self::accept_clients(listener, shared, self.places.clone()));

        Ok(())
    }

    /// What the connections accepted from now on are served with.
    fn shared(&self) -> Shared {
        Shared {
            doorkeeper: self.doorkeeper.clone(),
            clients: self.clients.clone(),
            incoming_tx: self.incoming_tx.clone(),
            handshake_deadline: self.config.connection_timeout,
            write_deadline: self.write_deadline,
        }
    }

    /// Accept connections, no more at a time than there are `places`.
    async fn accept_clients(listener: Arc<TcpListener>, shared: Shared, places: Arc<Semaphore>) {
        loop {
            match listener.accept().await {
                Ok((stream, addr)) => {
                    // Taken on arrival, so a handshake counts too.
                    let Ok(place) = places.clone().try_acquire_owned() else {
                        warn!("Max connections reached, rejecting {}", addr);
                        continue;
                    };
                    info!("New connection from {}", addr);
                    let shared = shared.clone();
                    tokio::spawn(async move {
                        Self::handle_connection(stream, addr, shared).await;
                        drop(place);
                    });
                },
                Err(e) => {
                    error!("Failed to accept connection: {}", e);
                },
            }
        }
    }

    /// Handle individual client connection, from its handshake to its last frame
    async fn handle_connection(stream: TcpStream, addr: SocketAddr, shared: Shared) {
        let handshake = shared.doorkeeper.admit(stream);
        match timeout(shared.handshake_deadline, handshake).await {
            Ok(Ok(admitted)) => {
                Self::serve_client(admitted, addr, &shared).await;
                info!("Connection from {} closed normally", addr);
            },
            Ok(Err(e)) => error!("Connection from {} error: {}", addr, e),
            Err(_) => warn!("Connection from {} timed out", addr),
        }
    }

    /// Serve a client that was let in, until anything ends its connection.
    async fn serve_client(admitted: Admitted, addr: SocketAddr, shared: &Shared) {
        let ends = admitted.caller.and_then(|caller| caller.expires_at);
        let client_id = Uuid::new_v4();
        info!("Client {} connected from {}", client_id, addr);

        let (mut client_rx, removed) =
            Self::setup_client(client_id, addr, admitted.credential, &shared.clients).await;
        let taken = admitted.taken;
        let (mut ws_sink, mut ws_stream) = admitted.stream.split();

        // Neither direction goes first, so a busy client cannot starve its own writes.
        let traffic = async {
            tokio::select! {
                () = Self::read_messages(client_id, &mut ws_stream, shared) => {},
                () = Self::write_messages(client_id, &mut client_rx, &mut ws_sink, taken, shared) => {},
            }
        };
        // The end of the login and a removal come first. Either one also stops a
        // write that waits for the client.
        tokio::select! {
            biased;
            () = ingress::login_over(ends) => {},
            _ = removed => {},
            () = traffic => {},
        }

        shared.clients.write().await.remove(&client_id);
        // Senders waiting for room are let go before the goodbye, which may wait.
        drop(client_rx);
        let _ = timeout(CLOSE_DEADLINE, ws_sink.close()).await;
        info!("Client {} disconnected", client_id);
    }

    /// Setup client connection after handshake
    async fn setup_client(
        client_id: ClientId,
        addr: SocketAddr,
        credential: Option<String>,
        clients: &Arc<RwLock<HashMap<ClientId, ClientConnection>>>,
    ) -> (mpsc::Receiver<TransportMessage>, oneshot::Receiver<()>) {
        let (client_tx, client_rx) = mpsc::channel(100);
        let (open, removed) = oneshot::channel();

        // Register client
        clients.write().await.insert(
            client_id,
            ClientConnection {
                id: client_id,
                addr,
                credential,
                tx: client_tx,
                last_seen: std::time::Instant::now(),
                _open: open,
            },
        );

        (client_rx, removed)
    }

    /// Handle outgoing messages for a client, until one cannot be written
    async fn write_messages(
        client_id: ClientId,
        client_rx: &mut mpsc::Receiver<TransportMessage>,
        ws_sink: &mut SplitSink<WebSocketStream<Counted>, Message>,
        mut taken: Taken,
        shared: &Shared,
    ) {
        while let Some(msg) = client_rx.recv().await {
            let json_bytes = match crate::shared::stdio::StdioTransport::serialize_message(&msg) {
                Ok(bytes) => bytes,
                Err(e) => {
                    error!("Failed to serialize message: {}", e);
                    continue;
                },
            };

            let json = match String::from_utf8(json_bytes) {
                Ok(json) => json,
                Err(e) => {
                    error!("Failed to convert to UTF-8: {}", e);
                    continue;
                },
            };

            let sent = ws_sink.send(Message::Text(json.into()));
            if !Self::keep_writing(client_id, sent, &mut taken, shared).await {
                break;
            }
        }
    }

    /// Drive one write for as long as the client keeps taking bytes. `false`
    /// ends the connection.
    async fn keep_writing(
        client_id: ClientId,
        write: impl Future<Output = std::result::Result<(), WsError>>,
        taken: &mut Taken,
        shared: &Shared,
    ) -> bool {
        // What the client took before this write says nothing about this one.
        let _ = taken.moved();
        tokio::pin!(write);
        // Most writes are done at once. Those read no clock: on some machines that
        // takes longer than anything else here. Unconstrained, a write that is not
        // done waits for the client, and never for the next turn of this task.
        if let Poll::Ready(written) = futures::poll!(unconstrained(&mut write)) {
            return Self::is_written(client_id, &written);
        }
        let look = (shared.write_deadline / 4).min(LOOK);
        let mut last_byte = std::time::Instant::now();
        loop {
            // Only a write that had to wait and goes on counts as hearing from the
            // client: one that is downloading may send nothing for a long time.
            match timeout(look, &mut write).await {
                Ok(written) => {
                    Self::mark_seen(&shared.clients, client_id).await;
                    return Self::is_written(client_id, &written);
                },
                Err(_) if taken.moved() => {
                    last_byte = std::time::Instant::now();
                    Self::mark_seen(&shared.clients, client_id).await;
                },
                Err(_) if last_byte.elapsed() >= shared.write_deadline => {
                    warn!("Client {} is not reading", client_id);
                    return false;
                },
                Err(_) => {},
            }
        }
    }

    /// Whether a message went out. The reason is logged when it did not.
    fn is_written(client_id: ClientId, written: &std::result::Result<(), WsError>) -> bool {
        if let Err(e) = written {
            error!("Failed to send to client {}: {}", client_id, e);
        }
        written.is_ok()
    }

    /// Note that a client was heard from just now.
    async fn mark_seen(
        clients: &Arc<RwLock<HashMap<ClientId, ClientConnection>>>,
        client_id: ClientId,
    ) {
        let mut clients_guard = clients.write().await;
        if let Some(client) = clients_guard.get_mut(&client_id) {
            client.last_seen = std::time::Instant::now();
        }
    }

    /// Queue one text message. `false` when nobody is left to take it.
    async fn queue_text(
        client_id: ClientId,
        text: &[u8],
        incoming_tx: &mpsc::Sender<(ClientId, TransportMessage)>,
    ) -> bool {
        match crate::shared::stdio::StdioTransport::parse_message(text) {
            Ok(msg) => {
                if let Err(e) = incoming_tx.send((client_id, msg)).await {
                    error!("Failed to queue message from {}: {}", client_id, e);
                    return false;
                }
            },
            Err(e) => {
                error!("Failed to parse message from {}: {}", client_id, e);
            },
        }
        true
    }

    /// Handle incoming messages from a client, until it leaves
    async fn read_messages(
        client_id: ClientId,
        ws_stream: &mut SplitStream<WebSocketStream<Counted>>,
        shared: &Shared,
    ) {
        while let Some(result) = ws_stream.next().await {
            match result {
                Ok(Message::Text(text)) => {
                    // Update last seen
                    Self::mark_seen(&shared.clients, client_id).await;
                    if !Self::queue_text(client_id, text.as_bytes(), &shared.incoming_tx).await {
                        break;
                    }
                },
                Ok(Message::Close(_)) => {
                    info!("Client {} closed connection", client_id);
                    break;
                },
                Ok(Message::Ping(_) | Message::Pong(_)) => {
                    // Update last seen on ping and pong
                    Self::mark_seen(&shared.clients, client_id).await;
                    // WebSocket library handles pong automatically
                },
                Ok(_) => {
                    // Ignore other message types
                },
                Err(e) => {
                    error!("WebSocket error for {}: {}", client_id, e);
                    break;
                },
            }
        }
    }

    /// Check client heartbeats and remove stale connections
    async fn check_heartbeats(clients: Arc<RwLock<HashMap<ClientId, ClientConnection>>>) {
        let mut clients_guard = clients.write().await;
        let now = std::time::Instant::now();
        let timeout = Duration::from_mins(1);

        let stale_clients: Vec<ClientId> = clients_guard
            .iter()
            .filter(|(_, client)| now.duration_since(client.last_seen) > timeout)
            .map(|(id, _)| *id)
            .collect();

        for client_id in stale_clients {
            warn!("Removing stale client {}", client_id);
            clients_guard.remove(&client_id);
        }
    }

    /// Broadcast message to all connected clients
    pub async fn broadcast(&self, message: TransportMessage) -> Result<()> {
        if !self.config.enable_broadcast {
            return Err(Error::internal("Broadcast mode not enabled"));
        }

        // The lock is let go before anything waits, and nobody waits in line.
        let sends: Vec<_> = self
            .clients
            .read()
            .await
            .iter()
            .map(|(id, client)| {
                let (client_id, tx, message) = (*id, client.tx.clone(), message.clone());
                async move {
                    let sent = tx.send(message).await;
                    if let Err(e) = &sent {
                        warn!("Failed to send to client {}: {}", client_id, e);
                    }
                    sent.is_ok()
                }
            })
            .collect();
        let sent = futures::future::join_all(sends).await;
        let send_count = sent.into_iter().filter(|sent| *sent).count();
        debug!("Broadcast sent to {} clients", send_count);
        Ok(())
    }

    /// Who a connected client is, to pass on with its requests.
    ///
    /// The auth provider is asked each time, with what the client sent when it
    /// connected, so ask once for every request. Where login is optional it is not
    /// asked about a client that sent no credential. A client whose login is no
    /// longer good, because the provider now refuses it or does not answer for it
    /// within [`connection_timeout`](EnhancedWebSocketConfig::connection_timeout),
    /// is disconnected, and gets no answer to that request.
    ///
    /// `None` without [`Self::with_auth_provider`], for an anonymous client that
    /// the provider lets in, and for a client that has left or was just
    /// disconnected. A client also leaves when its login ends. So where a request
    /// may run without an identity, go on after `None` only when the client is
    /// still in [`Self::get_connected_clients`].
    pub async fn caller(&self, client_id: ClientId) -> Option<AuthContext> {
        let provider = self.doorkeeper.provider.as_ref()?;
        let credential = self
            .clients
            .read()
            .await
            .get(&client_id)?
            .credential
            .clone();
        // No lock is held here: the provider may take its time.
        let (shown, limit) = (credential.as_deref(), self.config.connection_timeout);
        let answer = ingress::ask_in_time(provider.as_ref(), shown, limit).await;
        let Ok(caller) = answer else {
            self.clients.write().await.remove(&client_id);
            return None;
        };
        // The client may have left while the provider was asked.
        let here = self.clients.read().await.contains_key(&client_id);
        caller.filter(|_| here)
    }

    /// Send message to specific client
    pub async fn send_to_client(
        &self,
        client_id: ClientId,
        message: TransportMessage,
    ) -> Result<()> {
        // The lock is let go first: a client that is slow to read holds up only
        // those who send to it.
        let tx = self
            .clients
            .read()
            .await
            .get(&client_id)
            .map(|client| client.tx.clone())
            .ok_or_else(|| Error::internal(format!("Client {} not found", client_id)))?;

        tx.send(message)
            .await
            .map_err(|_| Error::internal("Failed to send to client"))?;

        Ok(())
    }

    /// Get list of connected client IDs
    pub async fn get_connected_clients(&self) -> Vec<ClientId> {
        self.clients.read().await.keys().copied().collect()
    }

    /// Get number of connected clients
    pub async fn client_count(&self) -> usize {
        self.clients.read().await.len()
    }

    /// Receive next message from any client
    pub async fn receive_from_any(&self) -> Result<(ClientId, TransportMessage)> {
        let mut rx = self.incoming_rx.write().await;

        rx.recv()
            .await
            .ok_or_else(|| Error::internal("No messages available"))
    }

    /// Shutdown the server
    pub async fn shutdown(&mut self) -> Result<()> {
        // Send shutdown signal
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(()).await;
        }

        // Clear all clients
        self.clients.write().await.clear();

        info!("Enhanced WebSocket server shut down");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_server_creation() {
        let config = EnhancedWebSocketConfig::default();
        let server = EnhancedWebSocketServer::new(config);

        assert_eq!(server.client_count().await, 0);
        assert_eq!(server.get_connected_clients().await, [] as [uuid::Uuid; 0]);
    }

    #[tokio::test]
    async fn test_broadcast_disabled() {
        let config = EnhancedWebSocketConfig {
            enable_broadcast: false,
            ..Default::default()
        };

        let server = EnhancedWebSocketServer::new(config);
        let result = server
            .broadcast(TransportMessage::Notification(
                crate::types::Notification::Cancelled(crate::types::CancelledNotification::new(
                    crate::types::RequestId::Number(1),
                )),
            ))
            .await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn pages_must_use_the_port_picked_at_bind() {
        let mut server = EnhancedWebSocketServer::new(EnhancedWebSocketConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        });
        server.start().await.unwrap();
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
    }

    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

    const PATIENCE: Duration = Duration::from_secs(20);
    type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

    /// Lets in `Bearer alice` until told otherwise.
    #[derive(Default)]
    struct Login {
        revoked: AtomicBool,
        hangs: AtomicBool,
        asked: AtomicUsize,
        ends: Option<u64>,
    }

    #[async_trait]
    impl AuthProvider for Login {
        async fn validate_request(&self, header: Option<&str>) -> Result<Option<AuthContext>> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.hangs.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            if self.revoked.load(Ordering::SeqCst) || header != Some("Bearer alice") {
                return Err(Error::authentication("no"));
            }
            let mut caller = AuthContext::new("alice");
            caller.expires_at = self.ends;
            Ok(Some(caller))
        }
    }

    async fn started(
        config: EnhancedWebSocketConfig,
        login: &Arc<Login>,
    ) -> (EnhancedWebSocketServer, SocketAddr) {
        let config = EnhancedWebSocketConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..config
        };
        let mut server = EnhancedWebSocketServer::new(config).with_auth_provider(login.clone());
        server.start().await.unwrap();
        // The server's own heartbeat ends here, the tests call it when they want it.
        server.shutdown_tx = None;
        let addr = server.listener.as_ref().unwrap().local_addr().unwrap();
        (server, addr)
    }

    async fn connect(addr: SocketAddr) -> Result<Socket> {
        let mut request = format!("ws://{addr}").into_client_request().unwrap();
        let token = "Bearer alice".parse().unwrap();
        request.headers_mut().insert("authorization", token);
        let (socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| Error::internal(e.to_string()))?;
        Ok(socket)
    }

    /// A client that is let in and then never reads.
    async fn deaf_client(addr: SocketAddr) -> TcpStream {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "GET / HTTP/1.1\r\nhost: {addr}\r\nauthorization: Bearer alice\r\n\
             connection: upgrade\r\nupgrade: websocket\r\nsec-websocket-version: 13\r\n\
             sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        assert!(head.starts_with(b"HTTP/1.1 101"));
        stream
    }

    /// The only client, once the server has registered it.
    async fn only_client(server: &EnhancedWebSocketServer) -> ClientId {
        let registered = async {
            loop {
                if let Some(id) = server.get_connected_clients().await.first() {
                    break *id;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(PATIENCE, registered).await.unwrap()
    }

    /// Whether the server hangs up on a client that is reading.
    async fn hung_up(socket: &mut Socket, patience: Duration) -> bool {
        let closed = async { while let Some(Ok(_)) = socket.next().await {} };
        timeout(patience, closed).await.is_ok()
    }

    /// Whether the server has let go of a socket nobody reads: writing to it fails.
    async fn let_go(stream: &mut TcpStream) -> bool {
        for _ in 0..10 {
            if stream.write_all(b"x").await.is_err() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    /// A message large enough that a few dozen fill every buffer on the way.
    fn bulk() -> TransportMessage {
        let id = crate::types::RequestId::String("x".repeat(256 * 1024));
        TransportMessage::Notification(crate::types::Notification::Cancelled(
            crate::types::CancelledNotification::new(id),
        ))
    }

    /// Send to a client until there is no more room for it.
    async fn fill(server: &EnhancedWebSocketServer, client: ClientId) {
        let room = Duration::from_millis(300);
        while timeout(room, server.send_to_client(client, bulk()))
            .await
            .is_ok_and(|sent| sent.is_ok())
        {}
    }

    #[tokio::test]
    async fn the_connection_timeout_is_for_the_handshake_only() {
        let config = EnhancedWebSocketConfig {
            connection_timeout: Duration::from_secs(5),
            ..Default::default()
        };
        let (server, addr) = started(config, &Arc::default()).await;
        let mut socket = connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_secs(6)).await;
        let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        socket.send(Message::Text(ping.into())).await.unwrap();
        let heard = timeout(Duration::from_secs(5), server.receive_from_any()).await;
        assert!(heard.is_ok(), "the client was dropped");
    }

    #[tokio::test]
    async fn a_client_removed_for_silence_is_hung_up_on() {
        let (server, addr) = started(EnhancedWebSocketConfig::default(), &Arc::default()).await;
        let mut socket = connect(addr).await.unwrap();
        let client = only_client(&server).await;
        let long_ago = std::time::Instant::now()
            .checked_sub(Duration::from_mins(2))
            .unwrap();
        server
            .clients
            .write()
            .await
            .get_mut(&client)
            .unwrap()
            .last_seen = long_ago;
        EnhancedWebSocketServer::check_heartbeats(server.clients.clone()).await;
        assert!(hung_up(&mut socket, Duration::from_secs(5)).await);
    }

    #[tokio::test]
    async fn a_revoked_login_removes_the_client() {
        let login = Arc::new(Login::default());
        let (server, addr) = started(EnhancedWebSocketConfig::default(), &login).await;
        let mut socket = connect(addr).await.unwrap();
        let client = only_client(&server).await;
        assert_eq!(server.caller(client).await.unwrap().subject, "alice");
        assert_eq!(login.asked.load(Ordering::SeqCst), 2);

        login.revoked.store(true, Ordering::SeqCst);
        assert!(server.caller(client).await.is_none());
        assert_eq!(server.client_count().await, 0);
        assert!(hung_up(&mut socket, Duration::from_secs(5)).await);
    }

    #[tokio::test]
    async fn a_slow_provider_holds_no_lock_and_is_not_waited_for_forever() {
        let login = Arc::new(Login::default());
        let config = EnhancedWebSocketConfig {
            connection_timeout: Duration::from_secs(5),
            ..Default::default()
        };
        let (server, addr) = started(config, &login).await;
        let _socket = connect(addr).await.unwrap();
        let client = only_client(&server).await;
        login.hangs.store(true, Ordering::SeqCst);

        let asking = server.caller(client);
        tokio::pin!(asking);
        let early = timeout(Duration::from_millis(100), &mut asking).await;
        assert!(early.is_err(), "the provider was not asked");
        assert!(server.clients.try_write().is_ok(), "a lock is held");
        let answer = timeout(PATIENCE, asking).await;
        assert!(answer.expect("still waiting").is_none());
        assert_eq!(server.client_count().await, 0);
    }

    #[tokio::test]
    async fn a_handshake_takes_one_of_the_connections() {
        let config = EnhancedWebSocketConfig {
            max_connections: 1,
            ..Default::default()
        };
        let (_server, addr) = started(config, &Arc::default()).await;
        let silent = TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(connect(addr).await.is_err(), "one more than the most");

        drop(silent);
        let freed = async {
            while connect(addr).await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(PATIENCE, freed).await.unwrap();
    }

    #[tokio::test]
    async fn the_limit_and_the_pages_are_right_after_a_second_start() {
        let config = EnhancedWebSocketConfig {
            max_connections: 1,
            ..Default::default()
        };
        let (mut server, first) = started(config, &Arc::default()).await;
        let one = connect(first).await.unwrap();
        only_client(&server).await;
        // The first address goes on being served.
        server.start().await.unwrap();
        let second = server.listener.as_ref().unwrap().local_addr().unwrap();
        for addr in [first, second] {
            assert!(connect(addr).await.is_err(), "one more than the most");
        }
        let lets_in = |addr: SocketAddr| {
            let page = format!("http://{addr}").parse().unwrap();
            server.doorkeeper.origins.is_allowed_origin(&page)
        };
        assert!(lets_in(second));
        assert!(!lets_in(first), "the port of the first time");

        drop(one);
        for addr in [first, second] {
            // Its socket is dropped at once, so the place is free again.
            let freed = async {
                while connect(addr).await.is_err() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            timeout(PATIENCE, freed).await.unwrap();
        }
    }

    /// Whether `write` counts as hearing from a client that has been silent for
    /// long, and whether the connection stays.
    async fn after_a_write(
        write: impl Future<Output = std::result::Result<(), WsError>>,
        mut taken: Taken,
    ) -> (bool, bool) {
        let (mut server, addr) = started(EnhancedWebSocketConfig::default(), &Arc::default()).await;
        let _socket = connect(addr).await.unwrap();
        let client = only_client(&server).await;
        silent_for_long(&server, client).await;
        server.write_deadline = Duration::from_millis(400);
        let shared = server.shared();
        let going_on = EnhancedWebSocketServer::keep_writing(client, write, &mut taken, &shared);
        let stays = timeout(PATIENCE, going_on).await.expect("given up on");
        let silence = server.clients.read().await[&client].last_seen.elapsed();
        (silence < Duration::from_mins(1), stays)
    }

    #[tokio::test]
    async fn bytes_taken_before_a_write_do_not_count_for_it() {
        // It took five bytes some time ago, and takes nothing now.
        let (taken, _) = Taken::before(5);
        let after = after_a_write(std::future::pending(), taken).await;
        assert_eq!(after, (false, false));
    }

    #[tokio::test]
    async fn bytes_taken_at_the_start_of_a_write_are_a_sign_of_life() {
        // The socket takes a part of it at once, and the rest waits.
        let (taken, count) = Taken::before(0);
        let write = async {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::future::pending().await
        };
        assert_eq!(after_a_write(write, taken).await, (true, false));
    }

    #[tokio::test]
    async fn a_write_that_waited_and_went_out_is_a_sign_of_life() {
        let waits_a_little = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok(())
        };
        let after = after_a_write(waits_a_little, Taken::before(0).0).await;
        assert_eq!(after, (true, true));
    }

    #[tokio::test]
    async fn a_write_that_only_waited_for_its_turn_is_no_sign_of_life() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        // Nothing here waits: tokio makes a task that did this much in one go pause.
        let did_much = async {
            for _ in 0..1000 {
                tx.send(()).unwrap();
                rx.recv().await.unwrap();
            }
            Ok(())
        };
        let after = after_a_write(did_much, Taken::before(0).0).await;
        assert_eq!(after, (false, true));
    }

    #[tokio::test]
    async fn a_send_that_waits_holds_no_lock() {
        let (server, addr) = started(EnhancedWebSocketConfig::default(), &Arc::default()).await;
        let _deaf = deaf_client(addr).await;
        let client = only_client(&server).await;
        fill(&server, client).await;

        let waiting = server.send_to_client(client, bulk());
        tokio::pin!(waiting);
        let early = timeout(Duration::from_millis(200), &mut waiting).await;
        assert!(early.is_err(), "there was room");
        let lock = timeout(Duration::from_secs(2), server.clients.write()).await;
        assert!(lock.is_ok(), "the clients lock is held");
    }

    #[tokio::test]
    async fn a_broadcast_does_not_wait_on_one_client_before_the_next() {
        let config = EnhancedWebSocketConfig {
            enable_broadcast: true,
            ..Default::default()
        };
        let (server, addr) = started(config, &Arc::default()).await;
        let _deaf = deaf_client(addr).await;
        let client = only_client(&server).await;
        fill(&server, client).await;
        let mut others = Vec::new();
        for _ in 0..4 {
            others.push(connect(addr).await.unwrap());
        }
        let all = async {
            while server.client_count().await < 5 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(PATIENCE, all).await.unwrap();

        let broadcast = server.broadcast(bulk());
        let heard = async {
            for other in &mut others {
                assert!(matches!(other.next().await, Some(Ok(Message::Text(_)))));
            }
            assert!(server.clients.try_write().is_ok(), "a lock is held");
        };
        tokio::pin!(broadcast, heard);
        let all_heard = timeout(Duration::from_secs(5), async {
            tokio::select! {
                _ = &mut broadcast => heard.await,
                () = &mut heard => {},
            }
        });
        assert!(all_heard.await.is_ok(), "somebody is still waiting");
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_is_given_up_on() {
        let config = EnhancedWebSocketConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let mut server =
            EnhancedWebSocketServer::new(config).with_auth_provider(Arc::<Login>::default());
        server.write_deadline = Duration::from_secs(2);
        server.start().await.unwrap();
        let addr = server.listener.as_ref().unwrap().local_addr().unwrap();
        let mut deaf = deaf_client(addr).await;
        let client = only_client(&server).await;
        fill(&server, client).await;

        // Its login does not end and nothing removes it: only the write can.
        let gone = async {
            while server.client_count().await > 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        assert!(timeout(PATIENCE, gone).await.is_ok(), "still a client");
        tokio::time::sleep(CLOSE_DEADLINE + Duration::from_secs(1)).await;
        assert!(let_go(&mut deaf).await, "the socket is still open");
    }

    #[tokio::test]
    async fn a_client_that_does_not_read_is_let_go_when_removed() {
        let (mut server, addr) = started(EnhancedWebSocketConfig::default(), &Arc::default()).await;
        let mut deaf = deaf_client(addr).await;
        let client = only_client(&server).await;
        fill(&server, client).await;

        server.shutdown().await.unwrap();
        tokio::time::sleep(CLOSE_DEADLINE + Duration::from_secs(1)).await;
        assert!(let_go(&mut deaf).await, "the socket is still open");
    }

    #[tokio::test]
    async fn a_client_that_does_not_read_is_let_go_when_its_login_ends() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let login = Arc::new(Login {
            ends: Some(now.as_secs() + 8),
            ..Default::default()
        });
        let (server, addr) = started(EnhancedWebSocketConfig::default(), &login).await;
        let mut deaf = deaf_client(addr).await;
        let client = only_client(&server).await;
        fill(&server, client).await;

        tokio::time::sleep(Duration::from_secs(9) + CLOSE_DEADLINE).await;
        assert_eq!(server.client_count().await, 0);
        assert!(let_go(&mut deaf).await, "the socket is still open");
    }

    use super::super::handshake::slow;

    /// A server with a slow client on it.
    async fn with_slow_client(
        write_deadline: Duration,
    ) -> (EnhancedWebSocketServer, TcpStream, ClientId) {
        let config = EnhancedWebSocketConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let mut server =
            EnhancedWebSocketServer::new(config).with_auth_provider(Arc::<Login>::default());
        server.write_deadline = write_deadline;
        server.start().await.unwrap();
        // The server's own heartbeat ends here, the tests call it when they want it.
        server.shutdown_tx = None;
        let addr = server.listener.as_ref().unwrap().local_addr().unwrap();
        let stream = slow::client(addr).await;
        let client = only_client(&server).await;
        (server, stream, client)
    }

    /// Make the server think it last heard from `client` two minutes ago.
    async fn silent_for_long(server: &EnhancedWebSocketServer, client: ClientId) {
        let long_ago = std::time::Instant::now()
            .checked_sub(Duration::from_mins(2))
            .unwrap();
        let mut clients = server.clients.write().await;
        clients.get_mut(&client).unwrap().last_seen = long_ago;
    }

    #[tokio::test]
    async fn a_slow_reader_gets_the_whole_of_a_long_message() {
        let (server, mut stream, client) = with_slow_client(Duration::from_secs(5)).await;
        let (message, wire) = slow::large(48);
        server.send_to_client(client, message).await.unwrap();
        let length = slow::length(&mut stream).await;
        assert_eq!(length, wire.len());
        let got = slow::read(&mut stream, length).await;
        assert_eq!(got.len(), length, "cut off");
        assert!(got == wire, "not the bytes that were sent");
    }

    #[tokio::test]
    async fn a_client_that_stops_part_way_is_given_up_on() {
        let (server, mut stream, client) = with_slow_client(Duration::from_secs(2)).await;
        server
            .send_to_client(client, slow::large(32).0)
            .await
            .unwrap();
        let length = slow::length(&mut stream).await;
        assert_eq!(slow::read(&mut stream, 1 << 20).await.len(), 1 << 20);
        tokio::time::sleep(Duration::from_secs(9)).await;
        assert_eq!(server.client_count().await, 0, "still a client");
        let rest = slow::read(&mut stream, length).await;
        assert!((1 << 20) + rest.len() < length, "still being written");
    }

    #[tokio::test]
    async fn the_heartbeat_keeps_a_client_in_the_middle_of_a_long_download() {
        let (server, mut stream, client) = with_slow_client(WRITE_DEADLINE).await;
        let (message, wire) = slow::large(48);
        server.send_to_client(client, message).await.unwrap();
        let download = tokio::spawn(async move {
            let length = slow::length(&mut stream).await;
            slow::read(&mut stream, length).await
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        silent_for_long(&server, client).await;
        // Until it is marked again, or the download is over and nothing can.
        let marked = async {
            let silent = || async {
                let clients = server.clients.read().await;
                clients[&client].last_seen.elapsed() > Duration::from_mins(1)
            };
            while !download.is_finished() && silent().await {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        timeout(PATIENCE, marked).await.unwrap();
        EnhancedWebSocketServer::check_heartbeats(server.clients.clone()).await;
        assert_eq!(server.client_count().await, 1, "removed while downloading");
        let got = download.await.unwrap();
        assert!(got == wire, "cut off");
    }

    #[tokio::test]
    async fn a_short_write_does_not_count_as_hearing_from_a_client() {
        let (server, addr) = started(EnhancedWebSocketConfig::default(), &Arc::default()).await;
        let mut socket = connect(addr).await.unwrap();
        let client = only_client(&server).await;
        silent_for_long(&server, client).await;
        server.send_to_client(client, bulk()).await.unwrap();
        let got = timeout(Duration::from_secs(5), socket.next()).await;
        assert!(got.unwrap().unwrap().unwrap().is_text());
        EnhancedWebSocketServer::check_heartbeats(server.clients.clone()).await;
        assert_eq!(server.client_count().await, 0);
    }

    #[tokio::test]
    async fn a_pong_counts_as_hearing_from_a_client() {
        let (server, addr) = started(EnhancedWebSocketConfig::default(), &Arc::default()).await;
        let mut socket = connect(addr).await.unwrap();
        let client = only_client(&server).await;
        silent_for_long(&server, client).await;
        socket.send(Message::Pong(Vec::new().into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        EnhancedWebSocketServer::check_heartbeats(server.clients.clone()).await;
        assert_eq!(server.client_count().await, 1);
    }

    /// Lets in callers without a credential, and `Bearer alice` until told
    /// otherwise.
    #[derive(Default)]
    struct Optional(Login);

    #[async_trait]
    impl AuthProvider for Optional {
        async fn validate_request(&self, header: Option<&str>) -> Result<Option<AuthContext>> {
            match header {
                None => Ok(None),
                header => self.0.validate_request(header).await,
            }
        }

        fn is_required(&self) -> bool {
            false
        }
    }

    /// Whether the program of the server's example runs a request from `client`.
    async fn the_example_runs_it(server: &EnhancedWebSocketServer, client: ClientId) -> bool {
        let caller = server.caller(client).await;
        // The condition of the example, turned round.
        caller.is_some() || server.get_connected_clients().await.contains(&client)
    }

    #[tokio::test]
    async fn with_optional_login_a_revoked_client_has_nothing_run() {
        let login = Arc::new(Optional::default());
        let config = EnhancedWebSocketConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let mut server = EnhancedWebSocketServer::new(config).with_auth_provider(login.clone());
        server.start().await.unwrap();
        let addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let url = format!("ws://{addr}");
        let (_anonymous, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let anonymous = only_client(&server).await;
        assert!(the_example_runs_it(&server, anonymous).await);

        let _signed_in = connect(addr).await.unwrap();
        let both = async {
            while server.client_count().await < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(PATIENCE, both).await.unwrap();
        let mut clients = server.get_connected_clients().await;
        clients.retain(|client| *client != anonymous);
        assert!(the_example_runs_it(&server, clients[0]).await);
        login.0.revoked.store(true, Ordering::SeqCst);
        assert!(!the_example_runs_it(&server, clients[0]).await);
    }
}
