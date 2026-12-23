//! The WebSocket opening handshake, with the two questions it has to ask first:
//! did a page on another site open this, and who is calling?
//!
//! Browsers let any page open a WebSocket to any address, loopback included, and
//! send no preflight. The `Origin` header is the only sign of it. Both questions
//! are answered before the upgrade, so a refused client never holds a socket.

use crate::error::{Error, Result};
use crate::server::allowed_origins::AllowedOrigins;
use crate::server::auth::{ingress, AuthContext, AuthProvider};
use futures::{Stream, StreamExt};
use std::future::Future;
use std::io::ErrorKind;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::handshake::machine::TryParse;
use tokio_tungstenite::tungstenite::handshake::server::{create_response, write_response, Request};
use tokio_tungstenite::tungstenite::http::{header, Response, StatusCode};
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::WebSocketStream;

/// The longest request head that is accepted.
const MAX_HEAD: usize = 64 * 1024;
/// How long a client has to send its request head.
const HEAD_DEADLINE: Duration = Duration::from_secs(10);
/// How long a client has to take the closing frame.
pub(super) const CLOSE_DEADLINE: Duration = Duration::from_secs(5);
/// A client may not speak before the server has answered. One that is seen to do
/// so is turned away.
const SPOKE_EARLY: &str = "data after the WebSocket request";

/// What a WebSocket server asks before it upgrades a connection.
#[derive(Clone)]
pub(super) struct Doorkeeper {
    pub(super) origins: AllowedOrigins,
    pub(super) provider: Option<Arc<dyn AuthProvider>>,
}

/// The client's socket, counting the bytes it has taken.
pub(super) struct Counted {
    stream: TcpStream,
    count: Arc<AtomicU64>,
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = ready!(Pin::new(&mut self.stream).poll_write(cx, buf))?;
        self.count.fetch_add(written as u64, Ordering::Relaxed);
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// Whether a client is still taking what is written to it. A write limit counts
/// from the last byte taken, so a slow link does not cut a long message.
pub(super) struct Taken {
    count: Arc<AtomicU64>,
    seen: u64,
}

impl Taken {
    /// Whether the client took anything since this was last asked.
    pub(super) fn moved(&mut self) -> bool {
        let now = self.count.load(Ordering::Relaxed);
        std::mem::replace(&mut self.seen, now) != now
    }
}

/// A client that got in.
pub(super) struct Admitted {
    pub(super) stream: WebSocketStream<Counted>,
    /// How far the client has got with what `stream` wrote.
    pub(super) taken: Taken,
    /// The `Authorization` value it sent. A secret: never log it.
    pub(super) credential: Option<String>,
    /// Who the provider says it is, when the doorkeeper has one.
    pub(super) caller: Option<AuthContext>,
}

/// A client that may come in and has not yet been told so.
pub(super) struct Waiting {
    stream: TcpStream,
    /// The upgrade answer, as it goes on the wire.
    answer: Vec<u8>,
    /// A secret: never log it.
    credential: Option<String>,
    caller: Option<AuthContext>,
    /// When the login this client showed is over, if it ends.
    until: Option<Instant>,
}

impl Doorkeeper {
    /// Upgrade `stream`, or say why not.
    pub(super) async fn admit(&self, stream: TcpStream) -> Result<Admitted> {
        let mut waiting = self.check(stream).await?;
        send(&mut waiting.stream, &waiting.answer).await?;
        Ok(admitted(waiting).await)
    }

    /// Everything [`Self::admit`] does short of the upgrade: a client that may come
    /// in is told nothing yet.
    pub(super) async fn check(&self, mut stream: TcpStream) -> Result<Waiting> {
        let request = tokio::time::timeout(HEAD_DEADLINE, read_head(&mut stream))
            .await
            .map_err(|_| Error::internal("no WebSocket request in time"))??;
        let upgrade = match create_response(&request) {
            Ok(upgrade) => upgrade,
            Err(e) => {
                refuse(&mut stream, StatusCode::BAD_REQUEST, None).await;
                return Err(Error::internal(format!("WebSocket handshake failed: {e}")));
            },
        };
        // Every `Origin` must be allowed: a second one is not a way round the first.
        let mut origins = request.headers().get_all(header::ORIGIN).iter();
        if !origins.all(|origin| self.origins.is_allowed_origin(origin)) {
            refuse(&mut stream, StatusCode::FORBIDDEN, None).await;
            return Err(Error::authentication(
                "a page on another site opened this connection",
            ));
        }
        let Ok((credential, caller)) = self.who(&request).await else {
            // The reason may be the provider's own text, which may quote the
            // credential. This error is logged, so it does not carry it.
            refuse(&mut stream, StatusCode::UNAUTHORIZED, self.scheme()).await;
            return Err(Error::authentication("the client has no valid login"));
        };
        let until = caller
            .as_ref()
            .and_then(|caller| caller.expires_at)
            .and_then(|ends| {
                Instant::now().checked_add(ingress::time_left(ends, SystemTime::now()))
            });
        stream.writable().await?;
        if stream.try_read(&mut [0]).is_ok_and(|read| read > 0) {
            return Err(Error::internal(SPOKE_EARLY));
        }
        Ok(Waiting {
            stream,
            answer: render(&upgrade)?,
            credential,
            caller,
            until,
        })
    }

    /// Upgrade a client that has been waiting, without waiting on it: a caller
    /// that is dropped loses no client. `None` when it left or spoke early, when
    /// its login has ended meanwhile, or when the answer can not go out at once.
    pub(super) async fn take(&self, mut waiting: Waiting) -> Option<Admitted> {
        if waiting.until.is_some_and(|until| Instant::now() >= until) {
            ingress::refused("the login ended before the client was taken");
            let scheme = self.scheme().map(str::to_owned);
            tokio::spawn(async move {
                let scheme = scheme.as_deref();
                refuse(&mut waiting.stream, StatusCode::UNAUTHORIZED, scheme).await;
            });
            return None;
        }
        // It has nothing to say before it is answered, so if there is anything to
        // read, it left or spoke early.
        let unread = waiting.stream.try_read(&mut [0]);
        if !unread.is_err_and(|e| e.kind() == ErrorKind::WouldBlock) {
            return None;
        }
        let written = waiting.stream.try_write(&waiting.answer);
        if !written.is_ok_and(|written| written == waiting.answer.len()) {
            return None;
        }
        // Ready at once: wrapping the socket reads and writes nothing.
        Some(admitted(waiting).await)
    }

    fn scheme(&self) -> Option<&str> {
        self.provider.as_ref().map(|p| p.auth_scheme())
    }

    /// The credential a request carries and, with a provider, whose it is.
    async fn who(
        &self,
        request: &Request,
    ) -> std::result::Result<(Option<String>, Option<AuthContext>), String> {
        let values = request.headers().get_all(header::AUTHORIZATION).iter();
        let credential = ingress::only_value(values.map(|value| value.to_str()))?;
        let caller = match &self.provider {
            Some(provider) => {
                let limit = ingress::PROVIDER_DEADLINE;
                ingress::ask_in_time(provider.as_ref(), credential, limit).await?
            },
            None => None,
        };
        Ok((credential.map(str::to_owned), caller))
    }
}

/// The client's next message; `None` once it has left or `over` has resolved.
pub(super) async fn next_until<S, F>(messages: &mut S, over: &mut F) -> Option<S::Item>
where
    S: Stream + Unpin,
    F: Future + Unpin,
{
    tokio::select! {
        // The end is looked at first: nothing is taken after it.
        biased;
        _ = over => None,
        message = messages.next() => message,
    }
}

/// Read one request head. Data that comes with it, behind its end, is refused.
async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Request> {
    let mut head = Vec::with_capacity(1024);
    // One byte more than the limit is enough to know the head is over it.
    let mut stream = stream.take(MAX_HEAD as u64 + 1);
    // Where the request starts: the parser skips blank lines before it.
    let mut begun = None;
    loop {
        let seen = head.len();
        if stream.read_buf(&mut head).await? == 0 {
            return Err(Error::internal("the client left before asking"));
        }
        if head.len() > MAX_HEAD {
            return Err(Error::internal("the WebSocket request is too long"));
        }
        begun = begun.or_else(|| {
            let first = head[seen..].iter().position(|b| !b"\r\n".contains(b));
            first.map(|at| seen + at)
        });
        // Parsed once, when it is whole: after every read would cost the square.
        // A new blank line reaches at most three bytes back.
        let from = |begun: usize| begun.max(seen.saturating_sub(3));
        if begun.is_some_and(|begun| has_blank_line(&head[from(begun)..])) {
            return parse_head(&head);
        }
    }
}

/// Whether a line in `bytes` is followed by an empty one.
fn has_blank_line(bytes: &[u8]) -> bool {
    bytes.windows(2).any(|pair| pair == b"\n\n") || bytes.windows(3).any(|three| three == b"\n\r\n")
}

/// The request in a head that has ended.
fn parse_head(head: &[u8]) -> Result<Request> {
    let parsed = Request::try_parse(head)
        .map_err(|e| Error::internal(format!("WebSocket handshake failed: {e}")))?;
    match parsed {
        Some((size, request)) if size == head.len() => Ok(request),
        Some(_) => Err(Error::internal(SPOKE_EARLY)),
        None => Err(Error::internal("not a whole WebSocket request")),
    }
}

/// The upgraded connection, its answer sent.
async fn admitted(waiting: Waiting) -> Admitted {
    let count = Arc::new(AtomicU64::new(0));
    let stream = Counted {
        stream: waiting.stream,
        count: count.clone(),
    };
    Admitted {
        stream: WebSocketStream::from_raw_socket(stream, Role::Server, None).await,
        taken: Taken { count, seen: 0 },
        credential: waiting.credential,
        caller: waiting.caller,
    }
}

/// `response` as it goes on the wire.
fn render(response: &Response<()>) -> Result<Vec<u8>> {
    let mut head = Vec::with_capacity(256);
    write_response(&mut head, response)
        .map_err(|e| Error::internal(format!("WebSocket handshake failed: {e}")))?;
    Ok(head)
}

async fn send(stream: &mut TcpStream, head: &[u8]) -> Result<()> {
    tokio::time::timeout(CLOSE_DEADLINE, stream.write_all(head))
        .await
        .map_err(|_| Error::internal("the client took no answer in time"))??;
    Ok(())
}

/// Answer without upgrading. The client is leaving, so a failed write is nothing.
async fn refuse(stream: &mut TcpStream, status: StatusCode, scheme: Option<&str>) {
    let mut response = Response::builder()
        .status(status)
        .header(header::CONNECTION, "close")
        .header(header::CONTENT_LENGTH, "0");
    if let Some(scheme) = scheme {
        response = response.header(header::WWW_AUTHENTICATE, scheme);
    }
    if let Ok(Ok(head)) = response.body(()).map(|response| render(&response)) {
        let _ = send(stream, &head).await;
    }
    let _ = stream.shutdown().await;
}

/// A client of either server that reads as slowly as a test says.
#[cfg(test)]
pub(super) mod slow {
    use crate::shared::stdio::StdioTransport;
    use crate::shared::TransportMessage;
    use std::net::SocketAddr;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpSocket, TcpStream};
    use tokio::time::{sleep, timeout};

    const STEP: usize = 256 * 1024;
    const PAUSE: Duration = Duration::from_millis(50);

    /// Upgraded by hand, with little room on this side, so that reading sets the
    /// pace of the server's writing.
    pub(in crate::server::transport) async fn client(addr: SocketAddr) -> TcpStream {
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(128 * 1024).unwrap();
        let mut stream = socket.connect(addr).await.unwrap();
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

    /// A message of a little over `mebibytes` and what it is on the wire.
    pub(in crate::server::transport) fn large(mebibytes: usize) -> (TransportMessage, Vec<u8>) {
        let id = crate::types::RequestId::String("x".repeat(mebibytes << 20));
        let message = TransportMessage::Notification(crate::types::Notification::Cancelled(
            crate::types::CancelledNotification::new(id),
        ));
        let wire = StdioTransport::serialize_message(&message).unwrap();
        (message, wire)
    }

    /// The length of the large text frame that starts here.
    pub(in crate::server::transport) async fn length(stream: &mut TcpStream) -> usize {
        let mut head = [0; 10];
        let read = timeout(Duration::from_secs(10), stream.read_exact(&mut head));
        read.await.expect("nothing to read").unwrap();
        assert_eq!(head[..2], [0x81, 127], "one large text frame");
        usize::try_from(u64::from_be_bytes(head[2..].try_into().unwrap())).unwrap()
    }

    /// Up to `wanted` bytes, at no more than five mebibytes a second. Fewer when
    /// the server hangs up first.
    pub(in crate::server::transport) async fn read(
        stream: &mut TcpStream,
        wanted: usize,
    ) -> Vec<u8> {
        let mut got = vec![0; wanted];
        let mut filled = 0;
        while filled < wanted {
            let end = wanted.min(filled + STEP);
            let step = timeout(Duration::from_secs(10), async {
                let mut at = filled;
                while at < end {
                    match stream.read(&mut got[at..end]).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => at += read,
                    }
                }
                at
            });
            let reached = step.await.expect("neither bytes nor an end");
            let short = reached < end;
            filled = reached;
            if short {
                break;
            }
            sleep(PAUSE).await;
        }
        got.truncate(filled);
        got
    }
}

#[cfg(test)]
impl Taken {
    /// A client that took `bytes` before anybody looked, and the count they are in.
    pub(super) fn before(bytes: u64) -> (Self, Arc<AtomicU64>) {
        let count = Arc::new(AtomicU64::new(bytes));
        let taken = Self {
            count: count.clone(),
            seen: 0,
        };
        (taken, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::transport::websocket::{WebSocketServerConfig, WebSocketServerTransport};
    use crate::shared::Transport;
    use std::net::SocketAddr;
    use tokio::net::TcpListener;

    /// A doorkeeper's verdict on a client that sends `says` and then waits.
    async fn verdict(says: &[u8], patience: Duration) -> Option<Result<Admitted>> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let doorkeeper = Doorkeeper {
            origins: AllowedOrigins::localhost(),
            provider: None,
        };
        client.write_all(says).await.unwrap();
        let verdict = tokio::time::timeout(patience, doorkeeper.admit(stream)).await;
        drop(client);
        verdict.ok()
    }

    #[tokio::test]
    async fn a_silent_client_is_not_waited_for_forever() {
        // One byte short of a request, which is what makes it silent.
        let patience = HEAD_DEADLINE + Duration::from_secs(5);
        let verdict = verdict(b"GET / HTTP/1.1\r\nhost: x\r\n", patience).await;
        assert!(verdict.expect("still waiting").is_err());
    }

    #[tokio::test]
    async fn an_endless_request_is_cut_off() {
        let endless = format!("GET / HTTP/1.1\r\nx: {}", "x".repeat(2 * MAX_HEAD));
        let verdict = verdict(endless.as_bytes(), HEAD_DEADLINE / 2).await;
        assert!(verdict.expect("still reading").is_err());
    }

    #[tokio::test]
    async fn a_client_may_not_speak_before_it_is_let_in() {
        let request = "GET / HTTP/1.1\r\nhost: x\r\nconnection: upgrade\r\nupgrade: websocket\r\n\
                       sec-websocket-version: 13\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
        let patience = HEAD_DEADLINE / 2;
        let polite = verdict(request.as_bytes(), patience).await;
        assert!(polite.expect("no answer").is_ok());
        // With the last of the request, and behind a request that fills a read.
        let long = "x".repeat(1024 - request.len() - "x: \r\n".len());
        let long = request.replacen("host", &format!("x: {long}\r\nhost"), 1);
        assert_eq!(long.len(), 1024);
        for request in [request, long.as_str()] {
            let eager = verdict(format!("{request}early").as_bytes(), patience).await;
            assert!(eager.expect("no answer").is_err());
        }
    }

    fn request(extra: &[u8]) -> Vec<u8> {
        let mut request = b"GET / HTTP/1.1\r\nhost: x\r\nconnection: upgrade\r\n\
            upgrade: websocket\r\nsec-websocket-version: 13\r\n\
            sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
            .to_vec();
        request.extend_from_slice(extra);
        request.extend_from_slice(b"\r\n");
        request
    }

    /// The first line of the server's answer.
    async fn status(client: &mut TcpStream) -> String {
        let mut answer = [0; 12];
        let read = client.read_exact(&mut answer);
        let read = tokio::time::timeout(HEAD_DEADLINE, read).await;
        read.expect("no answer").unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    async fn serving() -> (WebSocketServerTransport, SocketAddr) {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let mut transport = WebSocketServerTransport::new(WebSocketServerConfig {
            bind_addr: addr,
            ..WebSocketServerConfig::default()
        });
        transport.bind().await.unwrap();
        (transport, addr)
    }

    async fn says(addr: SocketAddr, bytes: &[u8]) -> TcpStream {
        let mut client = TcpStream::connect(addr).await.unwrap();
        client.write_all(bytes).await.unwrap();
        client
    }

    /// Accept one client, well before a silent one would be given up on.
    async fn accept_soon(transport: &mut WebSocketServerTransport) -> Option<String> {
        let accepted = tokio::time::timeout(HEAD_DEADLINE / 2, transport.accept()).await;
        accepted.expect("made to wait").unwrap();
        transport.credential()
    }

    #[tokio::test]
    async fn a_silent_client_does_not_delay_the_next_one() {
        let (mut transport, addr) = serving().await;
        let _silent = says(addr, b"").await;
        let _ready = says(addr, &request(b"authorization: Bearer b\r\n")).await;
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer b")
        );
    }

    #[tokio::test]
    async fn a_client_still_asking_is_let_in_by_the_next_accept() {
        let (mut transport, addr) = serving().await;
        let slow_request = request(b"authorization: Bearer a\r\n");
        let (first, rest) = slow_request.split_at(20);
        let mut slow = says(addr, first).await;
        let _ready = says(addr, &request(b"authorization: Bearer b\r\n")).await;
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer b")
        );
        slow.write_all(rest).await.unwrap();
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer a")
        );
    }

    #[tokio::test]
    async fn giving_up_on_accept_loses_no_client() {
        let (mut transport, addr) = serving().await;
        let slow_request = request(b"authorization: Bearer a\r\n");
        let (first, rest) = slow_request.split_at(20);
        let mut slow = says(addr, first).await;
        let given_up = tokio::time::timeout(Duration::from_millis(200), transport.accept()).await;
        assert!(given_up.is_err());
        slow.write_all(rest).await.unwrap();
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer a")
        );
    }

    /// Whether the server has said anything to `client` after a moment.
    async fn is_answered(client: &TcpStream) -> bool {
        let mut byte = [0; 1];
        let moment = Duration::from_millis(500);
        tokio::time::timeout(moment, client.peek(&mut byte))
            .await
            .is_ok()
    }

    /// A client that has sent part of its request, and the rest of it.
    async fn begins(addr: SocketAddr, token: &str) -> (TcpStream, Vec<u8>) {
        let request = request(format!("authorization: {token}\r\n").as_bytes());
        let (first, rest) = request.split_at(20);
        (says(addr, first).await, rest.to_vec())
    }

    #[tokio::test]
    async fn a_client_is_upgraded_only_when_it_is_taken() {
        let (mut transport, addr) = serving().await;
        let (mut second, rest) = begins(addr, "Bearer b").await;
        let _first = says(addr, &request(b"authorization: Bearer a\r\n")).await;
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer a")
        );
        second.write_all(&rest).await.unwrap();
        assert!(!is_answered(&second).await);
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer b")
        );
        assert_eq!(status(&mut second).await, "HTTP/1.1 101");
    }

    /// Lets in anyone; the login `Bearer brief` ends at the given second.
    struct Brief(u64);

    #[async_trait::async_trait]
    impl AuthProvider for Brief {
        async fn validate_request(&self, header: Option<&str>) -> Result<Option<AuthContext>> {
            let mut caller = AuthContext::new("alice");
            caller.expires_at = (header == Some("Bearer brief")).then_some(self.0);
            Ok(Some(caller))
        }
    }

    #[tokio::test]
    async fn a_login_that_ends_while_its_client_waits_is_refused() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let ends = now.unwrap().as_secs() + 5;
        let (transport, addr) = serving().await;
        let mut transport = transport.with_auth_provider(Arc::new(Brief(ends)));
        let (mut waiting, rest) = begins(addr, "Bearer brief").await;
        let _first = says(addr, &request(b"authorization: Bearer a\r\n")).await;
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer a")
        );
        waiting.write_all(&rest).await.unwrap();
        tokio::time::sleep(Duration::from_secs(6)).await;
        let next = tokio::time::timeout(Duration::from_millis(500), transport.accept()).await;
        assert!(next.is_err(), "an ended login was let in");
        assert_eq!(status(&mut waiting).await, "HTTP/1.1 401");
    }

    #[tokio::test]
    async fn a_client_that_left_while_waiting_is_passed_over() {
        let (mut transport, addr) = serving().await;
        let (mut leaver, rest) = begins(addr, "Bearer gone").await;
        let _first = says(addr, &request(b"authorization: Bearer a\r\n")).await;
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer a")
        );
        leaver.write_all(&rest).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(leaver);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _stayer = says(addr, &request(b"authorization: Bearer b\r\n")).await;
        assert_eq!(
            accept_soon(&mut transport).await.as_deref(),
            Some("Bearer b")
        );
    }

    /// Never answers.
    struct Stuck;

    #[async_trait::async_trait]
    impl AuthProvider for Stuck {
        async fn validate_request(&self, _: Option<&str>) -> Result<Option<AuthContext>> {
            std::future::pending().await
        }
    }

    /// Lets in anyone, with or without a name.
    struct Open;

    #[async_trait::async_trait]
    impl AuthProvider for Open {
        async fn validate_request(&self, _: Option<&str>) -> Result<Option<AuthContext>> {
            Ok(None)
        }

        fn is_required(&self) -> bool {
            false
        }
    }

    /// The answer to a request with `extra` headers, and the doorkeeper's verdict.
    async fn answer(
        provider: Option<Arc<dyn AuthProvider>>,
        extra: &[u8],
    ) -> (String, Result<Admitted>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = says(listener.local_addr().unwrap(), &request(extra)).await;
        let (stream, _) = listener.accept().await.unwrap();
        let doorkeeper = Doorkeeper {
            origins: AllowedOrigins::localhost(),
            provider,
        };
        let patience = HEAD_DEADLINE + Duration::from_secs(5);
        let verdict = tokio::time::timeout(patience, doorkeeper.admit(stream)).await;
        let verdict = verdict.expect("still waiting");
        (status(&mut client).await, verdict)
    }

    #[tokio::test]
    async fn a_provider_that_does_not_answer_is_a_refusal() {
        let (status, verdict) = answer(Some(Arc::new(Stuck)), b"").await;
        assert_eq!(status, "HTTP/1.1 401");
        assert!(verdict.is_err());
    }

    #[tokio::test]
    async fn a_client_that_takes_no_answer_is_not_waited_for() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _deaf = says(listener.local_addr().unwrap(), b"").await;
        let (mut stream, _) = listener.accept().await.unwrap();
        // Fill the way out until it stays full.
        let filler = vec![0; 64 * 1024];
        loop {
            while stream.try_write(&filler).is_ok() {}
            tokio::time::sleep(Duration::from_millis(200)).await;
            if stream.try_write(&filler).is_err() {
                break;
            }
        }
        let refusal = refuse(&mut stream, StatusCode::FORBIDDEN, None);
        let patience = CLOSE_DEADLINE + Duration::from_secs(3);
        assert!(tokio::time::timeout(patience, refusal).await.is_ok());
    }

    #[tokio::test]
    async fn an_authorization_must_be_one_readable_value() {
        let twice = b"authorization: Bearer a\r\nauthorization: Bearer b\r\n";
        let unreadable = b"authorization: Bearer \xff\r\n";
        for extra in [&twice[..], &unreadable[..]] {
            let provider: Arc<dyn AuthProvider> = Arc::new(Open);
            for provider in [Some(provider), None] {
                let (status, verdict) = answer(provider, extra).await;
                assert_eq!(status, "HTTP/1.1 401");
                assert!(verdict.is_err());
            }
        }
    }

    #[tokio::test]
    async fn an_end_is_seen_before_a_waiting_message() {
        for _ in 0..100 {
            let mut messages = futures::stream::iter([1]);
            let mut over = std::future::ready(());
            assert_eq!(next_until(&mut messages, &mut over).await, None);
        }
    }

    /// A request head of exactly `length` bytes.
    fn head_of(length: usize) -> Vec<u8> {
        let around = request(b"x: \r\n").len();
        let filler = "x".repeat(length - around);
        request(format!("x: {filler}\r\n").as_bytes())
    }

    /// The head of a request with a large token and large cookies.
    fn large_head() -> Vec<u8> {
        let token = "t".repeat(40 * 1024);
        let cookie = "c".repeat(20 * 1024);
        request(format!("authorization: Bearer {token}\r\ncookie: {cookie}\r\n").as_bytes())
    }

    #[tokio::test]
    async fn a_large_head_with_a_login_is_let_in() {
        let verdict = verdict(&large_head(), HEAD_DEADLINE / 2).await;
        let admitted = verdict.expect("still reading").expect("let in");
        assert_eq!(admitted.credential.unwrap().len(), 40 * 1024 + 7);
    }

    /// What `read_head` makes of `head` when it arrives a byte at a time.
    async fn byte_by_byte(head: Vec<u8>) -> Result<Request> {
        let (mut near, mut far) = tokio::io::duplex(1);
        let read = async move { read_head(&mut near).await };
        let both = async { tokio::join!(read, far.write_all(&head)).0 };
        let verdict = tokio::time::timeout(HEAD_DEADLINE, both).await;
        verdict.expect("still reading")
    }

    #[tokio::test]
    async fn a_head_sent_a_byte_at_a_time_is_read_in_time() {
        let request = byte_by_byte(large_head()).await.expect("a request");
        assert!(request.headers().contains_key("cookie"));
    }

    /// Lines may end in a bare line feed, and blank lines may come first, as the
    /// parser has always had it.
    #[tokio::test]
    async fn bare_line_feeds_and_leading_blank_lines_are_read() {
        let plain = String::from_utf8(request(b"x: y\r\n")).unwrap();
        for head in [
            plain.replace('\r', ""),
            format!("\r\n\n\r\n{plain}"),
            format!("\n\n{}", plain.replace('\r', "")),
        ] {
            let request = byte_by_byte(head.clone().into_bytes()).await;
            assert_eq!(request.expect(&head).headers()["x"], "y");
            let whole = verdict(head.as_bytes(), HEAD_DEADLINE / 2).await;
            assert!(whole.expect("still reading").is_ok(), "{head:?}");
        }
    }

    #[tokio::test]
    async fn the_head_limit_is_exact() {
        for (length, fits) in [(MAX_HEAD, true), (MAX_HEAD + 1, false)] {
            let head = head_of(length);
            assert_eq!(head.len(), length);
            let verdict = verdict(&head, HEAD_DEADLINE / 2).await;
            assert_eq!(verdict.expect("still reading").is_ok(), fits, "{length}");
        }
    }
}
