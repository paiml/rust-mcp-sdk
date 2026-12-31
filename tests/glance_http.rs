//! Glances over HTTP, as a phone and pmcp.run ask for them.
//!
//! Spike 029 showed these properties with a hand-written resource handler;
//! here the SDK's builder provides them.

#![cfg(all(
    feature = "glance",
    feature = "streamable-http",
    feature = "http-client",
    feature = "v1-compat",
    not(target_arch = "wasm32")
))]

use async_trait::async_trait;
use pmcp::server::auth::{AuthContext, AuthProvider};
use pmcp::server::glance::{
    check_text, Glance, GlanceDescriptor, GlanceRow, GlanceSize, Headline, GLANCE_META_KEY,
    GLANCE_MIME_TYPE,
};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::types::protocol::{
    ProtocolVersion, LATEST_PROTOCOL_VERSION, PROTOCOL_VERSION_2026_07_28,
};
use pmcp::types::{Content, ListResourcesResult, ReadResourceResult, ResourceInfo};
use pmcp::{RequestHandlerExtra, ResourceHandler, Server};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::Mutex;

const V2: &str = PROTOCOL_VERSION_2026_07_28;
const METADATA: &str = "https://glance.example/.well-known/oauth-protected-resource";

/// `Bearer <name>` is `<name>`.
struct NameIsToken {
    metadata: Option<String>,
}

#[async_trait]
impl AuthProvider for NameIsToken {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        let token = header.and_then(|h| h.strip_prefix("Bearer "));
        let name = token.ok_or_else(|| pmcp::Error::authentication("no token"))?;
        Ok(Some(AuthContext::new(name)))
    }

    fn resource_metadata_url(&self) -> Option<String> {
        self.metadata.clone()
    }
}

/// A server's own resources: two pages, with nothing said about caching.
struct Docs;

#[async_trait]
impl ResourceHandler for Docs {
    async fn list(
        &self,
        cursor: Option<String>,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<ListResourcesResult> {
        Ok(match cursor.as_deref() {
            None => ListResourcesResult::new(vec![ResourceInfo::new("docs://one", "one")])
                .with_next_cursor("page-2"),
            Some(_) => ListResourcesResult::new(vec![ResourceInfo::new("docs://two", "two")]),
        })
    }

    async fn read(
        &self,
        uri: &str,
        _extra: RequestHandlerExtra,
    ) -> pmcp::Result<ReadResourceResult> {
        if uri == "docs://missing" {
            return Err(pmcp::Error::protocol(
                pmcp::ErrorCode::other(-32002),
                "Resource not found",
            ));
        }
        Ok(ReadResourceResult::new(vec![Content::resource_with_text(
            uri,
            "# docs",
            "text/markdown",
        )]))
    }
}

fn queue() -> Glance {
    Glance::new("queue", "Listening queue", |extra| async move {
        let user = extra.auth_context().map(|auth| auth.subject.clone());
        let user = user.unwrap_or_default();
        let saved = if user == "alice" { "3" } else { "7" };
        Ok(GlanceDescriptor::new("Listening queue")
            .as_of_now()
            .ttl_seconds(600)
            .headline(
                Headline::new(saved)
                    .unit("eps")
                    .label(format!("in {user}'s queue")),
            )
            .row(GlanceRow::new("Learning Rust, ep. 41").subtitle("next up"))
            .prompt("What should I listen to next from my queue?"))
    })
    .description("What is next in your queue")
    .sizes([GlanceSize::Small, GlanceSize::Medium, GlanceSize::Large])
}

fn health() -> Glance {
    Glance::new("health", "Environment health", |_extra| async {
        Ok(GlanceDescriptor::new("Environment health").headline(Headline::new("2")))
    })
}

fn broken() -> Glance {
    Glance::new("broken", "Broken", |_extra| async {
        Ok(GlanceDescriptor::new("Broken")
            .headline(Headline::new("1"))
            .open("http://not-https.example/"))
    })
}

struct Harness {
    url: String,
    http: reqwest::Client,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Harness {
    async fn start(with_docs: bool, metadata: Option<&str>) -> Self {
        let mut builder = Server::builder()
            .name("glances")
            .version("1.0.0")
            .with_supported_protocol_versions([
                ProtocolVersion(LATEST_PROTOCOL_VERSION.to_string()),
                ProtocolVersion(V2.to_string()),
            ])
            .auth_provider(NameIsToken {
                metadata: metadata.map(str::to_string),
            })
            .glance(queue())
            .glance(health())
            .glance(broken());
        if with_docs {
            builder = builder.resources(Docs);
        }
        let (addr, task) = StreamableHttpServer::with_config(
            "127.0.0.1:0".parse().unwrap(),
            Arc::new(Mutex::new(builder.build().unwrap())),
            StreamableHttpServerConfig::default(),
        )
        .start()
        .await
        .unwrap();
        Self {
            url: format!("http://{addr}/"),
            http: reqwest::Client::new(),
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

    /// One 2026-07-28 request with no `initialize`: what a widget sends.
    async fn one_shot(
        &self,
        token: Option<&str>,
        method: &str,
        mut params: Value,
    ) -> reqwest::Response {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": V2,
            "io.modelcontextprotocol/clientInfo": {"name": "pmcp-glance", "version": "0"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let bearer = token.map(|token| format!("Bearer {token}"));
        let name = params["uri"].as_str().map(str::to_string);
        let mut headers = vec![("mcp-protocol-version", V2), ("mcp-method", method)];
        if let Some(bearer) = &bearer {
            headers.push(("authorization", bearer));
        }
        if let Some(name) = &name {
            headers.push(("mcp-name", name));
        }
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        self.post(&headers, body).await
    }

    async fn read(&self, token: &str, uri: &str) -> Value {
        let (status, reply) = self.read_with_status(token, uri).await;
        assert_eq!(status, 200, "{reply}");
        reply
    }

    async fn read_with_status(&self, token: &str, uri: &str) -> (u16, Value) {
        let response = self
            .one_shot(Some(token), "resources/read", json!({"uri": uri}))
            .await;
        (response.status().as_u16(), response.json().await.unwrap())
    }

    async fn list(&self, token: &str, cursor: Option<&str>) -> Value {
        let params = cursor.map_or_else(|| json!({}), |cursor| json!({"cursor": cursor}));
        let response = self.one_shot(Some(token), "resources/list", params).await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }
}

/// A reply's JSON, whether it came as plain JSON or as one event of a stream
/// (the older protocol answers in a stream once a session is open).
async fn json_or_event(response: reqwest::Response) -> Value {
    let text = response.text().await.unwrap();
    let data = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .next_back();
    serde_json::from_str(data.map_or(text.as_str(), str::trim)).unwrap_or_else(|_| panic!("{text}"))
}

fn uris(list: &Value) -> Vec<&str> {
    let resources = list["result"]["resources"].as_array().unwrap();
    resources
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn one_post_reads_a_valid_glance_for_the_caller() {
    let h = Harness::start(false, None).await;
    let alice = h.read("alice", "glance://queue").await;
    let contents = alice["result"]["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 1, "{alice}");
    assert_eq!(contents[0]["uri"], "glance://queue");
    assert_eq!(contents[0]["mimeType"], GLANCE_MIME_TYPE);
    let text = contents[0]["text"].as_str().unwrap();
    let report = check_text(text);
    assert!(report.is_ok(), "{:?}", report.errors);
    assert_eq!(alice["result"]["cacheScope"], "private");
    assert_eq!(alice["result"]["ttlMs"], 600_000);

    let bob = h.read("bob", "glance://queue").await;
    let value = |reply: &Value| -> Value {
        let text = reply["result"]["contents"][0]["text"].as_str().unwrap();
        serde_json::from_str::<Value>(text).unwrap()["headline"]["value"].clone()
    };
    assert_eq!((value(&alice), value(&bob)), (json!("3"), json!("7")));

    // No `ttlSeconds` in the descriptor: the default lifetime.
    let health = h.read("alice", "glance://health").await;
    assert_eq!(health["result"]["ttlMs"], 900_000);
}

#[tokio::test]
async fn the_list_is_shared_public_and_carries_the_entry() {
    let h = Harness::start(false, None).await;
    let (user, platform) = (h.list("alice", None).await, h.list("platform", None).await);
    assert_eq!(user["result"], platform["result"]);
    assert_eq!(
        uris(&user),
        ["glance://queue", "glance://health", "glance://broken"]
    );
    assert_eq!(user["result"]["cacheScope"], "public");
    assert_eq!(user["result"]["ttlMs"], 300_000);
    let entry = &user["result"]["resources"][0];
    assert_eq!(entry["mimeType"], GLANCE_MIME_TYPE);
    assert_eq!(entry["title"], "Listening queue");
    assert_eq!(
        entry["_meta"][GLANCE_META_KEY],
        json!({"v": 1, "title": "Listening queue", "description": "What is next in your queue",
               "sizes": ["small", "medium", "large"]})
    );
    // Not set: all six sizes.
    let sizes = &user["result"]["resources"][1]["_meta"][GLANCE_META_KEY]["sizes"];
    assert_eq!(sizes.as_array().unwrap().len(), 6);
}

#[tokio::test]
async fn glances_come_first_and_only_on_the_first_page() {
    let h = Harness::start(true, None).await;
    let first = h.list("alice", None).await;
    assert_eq!(
        uris(&first),
        [
            "glance://queue",
            "glance://health",
            "glance://broken",
            "docs://one"
        ]
    );
    assert_eq!(first["result"]["nextCursor"], "page-2");
    // The server's own handler said nothing about caching, so nothing is claimed for it.
    assert_ne!(first["result"]["cacheScope"], "public");
    let second = h.list("alice", Some("page-2")).await;
    assert_eq!(uris(&second), ["docs://two"]);
    assert!(second["result"]
        .get("nextCursor")
        .is_none_or(Value::is_null));

    // The server's own resources are still read through its own handler.
    let docs = h.read("alice", "docs://one").await;
    assert_eq!(docs["result"]["contents"][0]["mimeType"], "text/markdown");
    let glance = h.read("alice", "glance://health").await;
    assert_eq!(
        glance["result"]["contents"][0]["mimeType"],
        GLANCE_MIME_TYPE
    );
}

#[tokio::test]
async fn a_removed_glance_and_a_broken_one_are_told_apart() {
    let h = Harness::start(true, None).await;
    // 2026-07-28 answers "invalid params" with HTTP 400; the reason is in the body.
    let (status, gone) = h.read_with_status("alice", "glance://gone").await;
    assert_eq!(status, 400);
    assert_eq!(gone["error"]["code"], -32602, "{gone}");
    assert_eq!(gone["error"]["data"]["uri"], "glance://gone");
    assert!(gone.get("result").is_none());

    // A descriptor that breaks the contract is not sent, and its reasons stay in the log.
    // A handler written for the older protocol may answer -32002, which 2026-07-28 must not send.
    let (_, old) = h.read_with_status("alice", "docs://missing").await;
    assert_eq!(old["error"]["code"], -32602, "{old}");

    let (status, broken) = h.read_with_status("alice", "glance://broken").await;
    assert_eq!(status, 200);
    assert_eq!(broken["error"]["code"], -32603, "{broken}");
    let message = broken["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("invalid glance") && !message.contains("https"),
        "{message}"
    );
    assert!(broken.get("result").is_none());
}

#[tokio::test]
async fn no_token_gets_a_challenge_that_names_the_metadata() {
    let h = Harness::start(false, Some(METADATA)).await;
    let refused = h
        .one_shot(None, "resources/read", json!({"uri": "glance://queue"}))
        .await;
    assert_eq!(refused.status(), 401);
    let challenge = refused
        .headers()
        .get("www-authenticate")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        challenge,
        format!("Bearer resource_metadata=\"{METADATA}\"")
    );

    // A provider with no metadata still names its scheme.
    let plain = Harness::start(false, None).await;
    let refused = plain.one_shot(None, "resources/list", json!({})).await;
    assert_eq!(refused.status(), 401);
    assert_eq!(refused.headers().get("www-authenticate").unwrap(), "Bearer");

    // A URL that cannot be quoted is left out, not sent broken.
    let odd = Harness::start(false, Some("https://a.example/\"x")).await;
    let refused = odd.one_shot(None, "resources/list", json!({})).await;
    assert_eq!(refused.headers().get("www-authenticate").unwrap(), "Bearer");
}

#[tokio::test]
async fn the_older_protocol_reads_the_same_glance_after_initialize() {
    let h = Harness::start(false, None).await;
    let auth = ("authorization", "Bearer alice");
    let init = h
        .post(
            &[auth],
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": LATEST_PROTOCOL_VERSION, "capabilities": {},
                "clientInfo": {"name": "old", "version": "0"}
            }}),
        )
        .await;
    assert_eq!(init.status(), 200);
    let session = init
        .headers()
        .get("mcp-session-id")
        .map(|v| v.to_str().unwrap().to_string());
    let init: Value = init.json().await.unwrap();
    assert!(
        init["result"]["capabilities"]["resources"].is_object(),
        "{init}"
    );
    let mut headers = vec![auth, ("mcp-protocol-version", LATEST_PROTOCOL_VERSION)];
    if let Some(session) = &session {
        headers.push(("mcp-session-id", session));
    }
    h.post(
        &headers,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    let read = h
        .post(
            &headers,
            json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": {"uri": "glance://queue"}}),
        )
        .await;
    let read = json_or_event(read).await;
    let text = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(check_text(text).is_ok(), "{read}");
    // The cache hints belong to 2026-07-28 only.
    assert!(read["result"].get("cacheScope").is_none(), "{read}");
    let list = h
        .post(
            &headers,
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list", "params": {}}),
        )
        .await;
    let list = json_or_event(list).await;
    assert!(
        list["result"]["resources"][0]["_meta"][GLANCE_META_KEY].is_object(),
        "{list}"
    );
}

#[tokio::test]
async fn a_bad_registration_fails_the_build() {
    let twice = Server::builder()
        .name("x")
        .version("1")
        .glance(health())
        .glance(health())
        .build();
    assert!(twice
        .err()
        .unwrap()
        .to_string()
        .contains("registered twice"));
    let core = pmcp::server::builder::ServerCoreBuilder::new()
        .name("x")
        .version("1")
        .glance(Glance::new("Not A Name", "t", |_| async { unreachable!() }))
        .build();
    assert!(core.err().unwrap().to_string().contains("the name must be"));
}
