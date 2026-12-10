//! Shortlist fixture: a small MCP App server for visual scenario testing (Phase 130, D-20).
//!
//! It is ported from spike 019 and is shared, through `#[path]`, by the
//! `visual_shortlist` example and by `tests/visual_fixture.rs`. It lives under
//! `examples/fixtures/`, which holds no `main.rs`, so cargo never builds it as a
//! target of its own.
//!
//! # Input contract (plans 130-07 and 130-08 rely on it)
//!
//! - `show_shortlist` takes no arguments and returns the shortlist of three episodes.
//! - `save_episode` takes `{ "id": "<episode id>" }`, and `id` is its only field. Any
//!   other argument name, such as `episode_id`, fails typed deserialization before
//!   the handler runs and is never recorded.
//! - Valid ids are `ep-1`, `ep-2` and `ep-3`. Any other id is recorded and then
//!   rejected with `unknown episode: {id}`.
//! - [`FailMode`] decides how a save fails on demand.
//! - Both tools link to the widget at [`WIDGET_URI`].
//!
//! The server binds `127.0.0.1` only.

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use pmcp::server::mcp_apps::{McpAppsAdapter, UIAdapter};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::server::typed_tool::TypedToolWithOutput;
use pmcp::server::ServerBuilder;
use pmcp::types::mcp_apps::{ExtendedUIMimeType, HostType};
use pmcp::types::{
    CallToolResult, Content, ListResourcesResult, ReadResourceResult, ResourceInfo, ToolInfo,
};
use pmcp::{RequestHandlerExtra, ResourceHandler, ToolHandler, ToolOutput};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The widget resource both tools link to.
pub const WIDGET_URI: &str = "ui://app/shortlist";

/// The widget HTML, served as the [`WIDGET_URI`] resource.
pub const WIDGET_HTML: &str = include_str!("shortlist.html");

/// Error text for both on-demand save failures.
pub const SAVE_FAILURE_TEXT: &str = "queue service unavailable";

type HandlerFuture<T> = Pin<Box<dyn Future<Output = pmcp::Result<T>> + Send>>;

/// One episode card in the shortlist.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Episode {
    /// Episode id, e.g. `ep-1`.
    pub id: String,
    /// Episode title.
    pub title: String,
    /// The show the episode belongs to.
    pub show: String,
    /// Whether the user has saved it to their queue.
    pub saved: bool,
}

/// Output of `show_shortlist`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Shortlist {
    /// Every episode in catalogue order.
    pub episodes: Vec<Episode>,
}

/// Input of `show_shortlist`: no arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShowInput {}

/// Input of `save_episode`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SaveInput {
    /// Episode id, e.g. `ep-1`.
    pub id: String,
}

/// Output of `save_episode`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SaveResult {
    /// The saved episode's id.
    pub id: String,
    /// The saved episode's title.
    pub title: String,
    /// Always `true`: saving is idempotent.
    pub saved: bool,
    /// The updated shortlist.
    pub episodes: Vec<Episode>,
}

/// One `tools/call` as the server saw it: the ground truth a scenario checks against.
#[derive(Debug, Clone, Serialize)]
pub struct ServerCall {
    /// Tool name.
    pub tool: String,
    /// Arguments after typed deserialization (`{"id": ...}` for `save_episode`).
    pub args: Value,
    /// Milliseconds since the fixture started.
    pub at_ms: u128,
}

/// How `save_episode` behaves.
///
/// In both failure modes the call is recorded and takes the save delay first, and
/// nothing is saved. The two modes carry the same text in different envelopes
/// (gap 7's two paths).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FailMode {
    /// Saves succeed.
    None,
    /// The typed handler returns `Err(pmcp::Error::internal(SAVE_FAILURE_TEXT))`. On the
    /// wire this is a JSON-RPC error with no `result`:
    /// `{"error":{"code":-32603,"message":"Internal error: queue service unavailable"}}`.
    ToolError,
    /// The tool returns `CallToolResult::error` with one text block. On the wire this
    /// is a successful response with no protocol error:
    /// `{"result":{"content":[{"type":"text","text":"queue service unavailable"}],"isError":true}}`.
    IsErrorResult,
}

impl FailMode {
    const fn to_u8(self) -> u8 {
        match self {
            Self::None => 0,
            Self::ToolError => 1,
            Self::IsErrorResult => 2,
        }
    }

    const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ToolError,
            2 => Self::IsErrorResult,
            _ => Self::None,
        }
    }
}

/// Shared fixture state: the saved set, the call recorder and the fail mode.
pub struct FixtureState {
    started: Instant,
    saved: Mutex<Vec<String>>,
    calls: Mutex<Vec<ServerCall>>,
    save_delay_ms: u64,
    fail_mode: AtomicU8,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned lock only means another handler panicked; the data is still usable.
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl FixtureState {
    fn new(save_delay_ms: u64) -> Self {
        Self {
            started: Instant::now(),
            saved: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
            save_delay_ms,
            fail_mode: AtomicU8::new(FailMode::None.to_u8()),
        }
    }

    /// Set how every later `save_episode` call behaves.
    pub fn set_fail_mode(&self, mode: FailMode) {
        self.fail_mode.store(mode.to_u8(), Ordering::SeqCst);
    }

    /// The current fail mode.
    pub fn fail_mode(&self) -> FailMode {
        FailMode::from_u8(self.fail_mode.load(Ordering::SeqCst))
    }

    fn catalog() -> [(&'static str, &'static str, &'static str); 3] {
        [
            (
                "ep-1",
                "The Lighthouse Keeper's Ledger",
                "Tidewater Stories",
            ),
            ("ep-2", "Why Bridges Sing", "Material World"),
            ("ep-3", "A Short History of Queues", "Waiting Room"),
        ]
    }

    /// The shortlist as it stands now.
    pub fn episodes(&self) -> Vec<Episode> {
        let saved = lock(&self.saved);
        Self::catalog()
            .into_iter()
            .map(|(id, title, show)| Episode {
                id: id.into(),
                title: title.into(),
                show: show.into(),
                saved: saved.iter().any(|s| s == id),
            })
            .collect()
    }

    /// Every recorded call, in arrival order.
    pub fn calls(&self) -> Vec<ServerCall> {
        lock(&self.calls).clone()
    }

    /// Recorded calls to one tool.
    pub fn calls_to(&self, tool: &str) -> Vec<ServerCall> {
        self.calls()
            .into_iter()
            .filter(|c| c.tool == tool)
            .collect()
    }

    fn record(&self, tool: &str, args: Value) {
        lock(&self.calls).push(ServerCall {
            tool: tool.into(),
            args,
            at_ms: self.started.elapsed().as_millis(),
        });
    }

    fn mark_saved(&self, id: &str) {
        let mut saved = lock(&self.saved);
        if !saved.iter().any(|s| s == id) {
            saved.push(id.to_string());
        }
    }

    /// The part every save shares: record the typed call, then take the save delay.
    async fn begin_save(&self, input: &SaveInput) {
        self.record("save_episode", json!({ "id": input.id }));
        tokio::time::sleep(Duration::from_millis(self.save_delay_ms)).await;
    }

    /// The typed save handler. In [`FailMode::ToolError`] it fails with an error,
    /// which the server sends as a JSON-RPC error (gap 7, path A).
    async fn save(&self, input: SaveInput) -> pmcp::Result<SaveResult> {
        self.begin_save(&input).await;
        if self.fail_mode() == FailMode::ToolError {
            return Err(pmcp::Error::internal(SAVE_FAILURE_TEXT));
        }
        let Some(ep) = self.episodes().into_iter().find(|e| e.id == input.id) else {
            return Err(pmcp::Error::validation(format!(
                "unknown episode: {}",
                input.id
            )));
        };
        self.mark_saved(&ep.id);
        Ok(SaveResult {
            id: ep.id,
            title: ep.title,
            saved: true,
            episodes: self.episodes(),
        })
    }
}

struct ShortlistResources {
    adapter: McpAppsAdapter,
}

#[async_trait]
impl ResourceHandler for ShortlistResources {
    async fn read(
        &self,
        uri: &str,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<ReadResourceResult> {
        if uri != WIDGET_URI {
            return Err(pmcp::Error::protocol(
                pmcp::ErrorCode::METHOD_NOT_FOUND,
                format!("Resource not found: {uri}"),
            ));
        }
        let transformed = self.adapter.transform(uri, "shortlist", WIDGET_HTML);
        Ok(ReadResourceResult::new(vec![Content::resource_with_text(
            uri,
            transformed.content,
            ExtendedUIMimeType::HtmlMcpApp.to_string(),
        )]))
    }

    async fn list(
        &self,
        _cursor: Option<String>,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<ListResourcesResult> {
        Ok(ListResourcesResult::new(vec![ResourceInfo::new(
            WIDGET_URI,
            "shortlist",
        )
        .with_description("Shortlist of episodes with a save toggle")
        .with_mime_type(ExtendedUIMimeType::HtmlMcpApp.to_string())]))
    }
}

/// `save_episode`: the typed tool, plus the [`FailMode::IsErrorResult`] path.
///
/// A typed handler can only return its output type or an error, and an error goes
/// on the wire as a JSON-RPC error. Gap 7's second path needs a SUCCESSFUL response
/// whose result has `isError: true`, so this wrapper owns the envelope in that
/// mode and delegates to the typed tool otherwise. `metadata()` is the typed
/// tool's, so the widget link and schemas are unchanged.
pub struct SaveEpisodeTool<F>
where
    F: Fn(SaveInput, RequestHandlerExtra) -> HandlerFuture<SaveResult> + Send + Sync,
{
    inner: TypedToolWithOutput<SaveInput, SaveResult, F>,
    state: Arc<FixtureState>,
}

#[async_trait]
impl<F> ToolHandler for SaveEpisodeTool<F>
where
    F: Fn(SaveInput, RequestHandlerExtra) -> HandlerFuture<SaveResult> + Send + Sync,
{
    async fn handle(&self, args: Value, extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        self.inner.handle(args, extra).await
    }

    fn metadata(&self) -> Option<ToolInfo> {
        self.inner.metadata()
    }

    async fn handle_output(
        &self,
        args: Value,
        extra: RequestHandlerExtra,
    ) -> pmcp::Result<ToolOutput> {
        if self.state.fail_mode() == FailMode::IsErrorResult {
            // Arguments that fail typed deserialization fall through to the typed
            // tool, which rejects them without recording, exactly as in other modes.
            if let Ok(input) = serde_json::from_value::<SaveInput>(args.clone()) {
                self.state.begin_save(&input).await;
                return Ok(ToolOutput::Result(CallToolResult::error(vec![
                    Content::text(SAVE_FAILURE_TEXT),
                ])));
            }
        }
        self.inner.handle_output(args, extra).await
    }
}

/// A running fixture.
pub struct Fixture {
    /// Base URL, always `http://127.0.0.1:{port}`.
    pub url: String,
    /// Shared state, for setting the fail mode and reading the recorder.
    pub state: Arc<FixtureState>,
}

/// Start the fixture on `127.0.0.1:{port}` (`0` picks a free port).
///
/// `save_delay_ms` is how long `save_episode` takes, so the widget's `saving` state
/// lasts long enough to observe. The server runs on a spawned task until the
/// runtime shuts down.
pub async fn start_fixture(port: u16, save_delay_ms: u64) -> Result<Fixture> {
    let state = Arc::new(FixtureState::new(save_delay_ms));

    let s1 = Arc::clone(&state);
    let show = move |_input: ShowInput, _extra: RequestHandlerExtra| -> HandlerFuture<Shortlist> {
        let s = Arc::clone(&s1);
        Box::pin(async move {
            s.record("show_shortlist", json!({}));
            Ok(Shortlist {
                episodes: s.episodes(),
            })
        })
    };

    let s2 = Arc::clone(&state);
    let save = move |input: SaveInput, _extra: RequestHandlerExtra| -> HandlerFuture<SaveResult> {
        let s = Arc::clone(&s2);
        Box::pin(async move { s.save(input).await })
    };

    let server = ServerBuilder::new()
        .name("shortlist-fixture")
        .version("0.1.0")
        .tool(
            "show_shortlist",
            TypedToolWithOutput::new("show_shortlist", show)
                .with_description("Show the user's shortlist of episodes as cards.")
                .with_ui(WIDGET_URI),
        )
        .tool(
            "save_episode",
            SaveEpisodeTool {
                inner: TypedToolWithOutput::new("save_episode", save)
                    .with_description(
                        "Save an episode to the user's queue. Returns the updated shortlist.",
                    )
                    .with_ui(WIDGET_URI),
                state: Arc::clone(&state),
            },
        )
        .resources(ShortlistResources {
            adapter: McpAppsAdapter::new(),
        })
        .with_host_layer(HostType::ChatGpt)
        .build()
        .map_err(|e| anyhow!("build fixture server: {e}"))?;

    let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
    let config = StreamableHttpServerConfig {
        session_id_generator: None,
        enable_json_response: true,
        ..Default::default()
    };
    // Concurrent, as a real deployment is: a slow save must not hold back
    // another request (130-08 reloads the widget while a save is in flight).
    let http = StreamableHttpServer::with_config_concurrent(addr, Arc::new(server), config);
    let (bound, handle) = http
        .start()
        .await
        .map_err(|e| anyhow!("start fixture: {e}"))?;
    tokio::spawn(handle);
    Ok(Fixture {
        url: format!("http://{bound}"),
        state,
    })
}
