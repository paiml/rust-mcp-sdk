//! Authentication, end to end: Chrome, driven by probar, attacks live servers.
//!
//! The attacker is a script in a real page, so each answer is what a browser
//! user gets: the server's own headers and CORS decide what the script can see.
//! The examples `s59`..`s62` probe the same rules with a plain HTTP client.
//!
//! Each test leaves a renacer trace, `target/renacer-reports/<test>.json`, for
//! `chrome://tracing`: a span per browser call, holding the decisions the server
//! made for it. A call the server refuses must have the refusal in its span.

#[path = "../../../examples/support/auth_probe.rs"]
mod auth_probe;
#[path = "support/auth_trace.rs"]
mod auth_trace;
#[path = "../../../examples/support/jwt_issuer.rs"]
mod jwt_issuer;
#[path = "../support/targets.rs"]
mod targets;

use async_trait::async_trait;
use auth_probe::{NameIsToken, Vault};
use auth_trace::Decisions;
use jugar_probar::renacer_integration::TracingConfig;
use jugar_probar::{Browser, BrowserConfig, Page};
use jwt_issuer::Issuer;
use pmcp::axum::{concurrent_router_with_config, RouterConfig};
use pmcp::server::auth::config::JwtValidatorConfig;
use pmcp::server::auth::{AuthContext, AuthProvider, JwtValidator, TokenValidator, ToolAuthorizer};
use pmcp::server::streamable_http_server::{
    EventStore, InMemoryEventStore, StreamableHttpServerConfig,
};
use pmcp::server::workflow::{
    SequentialWorkflow, ToolHandle, ToolInfo, WorkflowPromptHandler, WorkflowStep,
};
use pmcp::shared::TransportMessage;
use pmcp::types::JSONRPCResponse;
use pmcp::{Server, ServerBuilder, ToolHandler};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type Outcome = Result<(), Box<dyn std::error::Error>>;

/// A web app's page, with the calls an MCP client in it would make.
const APP: &str = r#"<!doctype html><title>app</title><script>
// What the script can see of the answer. A stream stays open, so reading stops
// once it has been quiet for half a second.
async function call(url, method, headers, body) {
  const abort = new AbortController();
  let response;
  try {
    response = await fetch(url, {method, body, signal: abort.signal, headers: {
      accept: method === "GET" ? "text/event-stream" : "application/json, text/event-stream",
      ...(body ? {"content-type": "application/json"} : {}), ...headers}});
  } catch (error) {
    return {status: 0, session: null, body: String(error)};
  }
  const reader = response.body?.getReader(), decoder = new TextDecoder();
  const quiet = () => new Promise(done => setTimeout(() => done({done: true}), 500));
  let text = "", chunk;
  while (reader && !(chunk = await Promise.race([reader.read(), quiet()])).done)
    text += decoder.decode(chunk.value, {stream: true});
  abort.abort();
  return {status: response.status, session: response.headers.get("mcp-session-id"), body: text};
}
</script>"#;

/// The server under attack, with the app's page served beside it at `/app`.
async fn serve(server: ServerBuilder, config: StreamableHttpServerConfig) -> pmcp::Result<String> {
    let server = server.name("e2e-auth").version("1.0.0").build()?;
    serve_built(server, config).await
}

async fn serve_built(server: Server, config: StreamableHttpServerConfig) -> pmcp::Result<String> {
    let config = RouterConfig {
        server_config: config,
        ..Default::default()
    };
    let app = concurrent_router_with_config(Arc::new(server), config).route(
        "/app",
        axum::routing::get(|| async { axum::response::Html(APP) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(url)
}

#[derive(Debug, serde::Deserialize)]
struct Answer {
    /// 0 when the browser did not let the script see an answer.
    status: u16,
    session: Option<String>,
    body: String,
}

/// A tab with the app of one server open in it.
struct Tab {
    page: Page,
    server: String,
    decisions: Decisions,
}

impl Tab {
    async fn open(
        browser: &Browser,
        server: &str,
        decisions: &Decisions,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut page = browser.new_page().await?;
        page.goto(&format!("{server}/app")).await?;
        Ok(Self {
            page,
            server: server.to_string(),
            decisions: decisions.clone(),
        })
    }

    async fn call(
        &mut self,
        method: &str,
        headers: &Value,
        body: Option<Value>,
    ) -> Result<Answer, Box<dyn std::error::Error>> {
        let url = json!(format!("{}/", self.server));
        let body_method = body
            .as_ref()
            .and_then(|b| b["method"].as_str().map(str::to_string));
        let body = body.map_or(Value::Null, |body| json!(body.to_string()));
        let script = format!("call({url}, {}, {headers}, {body})", json!(method));
        let name = match &body_method {
            Some(rpc) => format!("{method} {rpc}"),
            None => method.to_string(),
        };
        let mut span = self
            .page
            .start_span(name, "browser")
            .ok_or("tracing is off")?;
        self.decisions.take();
        let answer: Answer = self.page.evaluate(&script).await?.into_value()?;
        span.end();
        span.add_attribute("status", answer.status.to_string());
        let decisions = self.decisions.take();
        let refused = decisions.iter().any(|d| d.refused());
        for decision in decisions {
            span.add_child(decision.into_span(&span.context));
        }
        self.page.record_span(span);
        if matches!(answer.status, 401 | 404) && !refused {
            return Err(format!("{method}: {} left no refusal in the trace", answer.status).into());
        }
        Ok(answer)
    }

    async fn rpc(
        &mut self,
        headers: &Value,
        method: &str,
        params: Value,
    ) -> Result<Answer, Box<dyn std::error::Error>> {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        self.call("POST", headers, Some(request)).await
    }

    async fn sign_in(&mut self, headers: &Value) -> Result<Answer, Box<dyn std::error::Error>> {
        let params = json!({
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "page", "version": "1"}
        });
        self.rpc(headers, "initialize", params).await
    }

    async fn open_vault(&mut self, headers: &Value) -> Result<Answer, Box<dyn std::error::Error>> {
        let params = json!({"name": "vault", "arguments": {}});
        self.rpc(headers, "tools/call", params).await
    }

    /// Save this tab's trace, which must not hold any of `secrets`.
    fn save_trace(
        &self,
        name: &str,
        secrets: &[&str],
    ) -> Result<String, Box<dyn std::error::Error>> {
        let trace = self.page.export_trace_json()?.ok_or("tracing is off")?;
        auth_trace::save(name, &trace, secrets)?;
        Ok(trace)
    }
}

async fn chrome() -> Result<Browser, Box<dyn std::error::Error>> {
    let chromium = mcp_e2e_tests::chromium_path().await?;
    let config = BrowserConfig::default()
        .with_tracing(TracingConfig::new("pmcp-auth"))
        .with_chromium_path(chromium.display().to_string())
        .with_no_sandbox();
    Ok(Browser::launch(config).await?)
}

#[tokio::test]
async fn a_session_serves_only_the_user_who_opened_it() -> Outcome {
    let (decisions, _recording) = Decisions::record();
    let events = Arc::new(InMemoryEventStore::default());
    let server = Server::builder()
        .tool("vault", Vault::default())
        .auth_provider(NameIsToken { required: true });
    let config = StreamableHttpServerConfig {
        event_store: Some(events.clone()),
        ..Default::default()
    };
    let browser = chrome().await?;
    let mut tab = Tab::open(&browser, &serve(server, config).await?, &decisions).await?;

    let refused = tab.sign_in(&json!({})).await?;
    assert_eq!((refused.status, refused.session), (401, None));
    let alice = tab
        .sign_in(&json!({"authorization": "Bearer alice"}))
        .await?;
    let alice = alice.session.ok_or("alice got no session")?;
    let bob = tab.sign_in(&json!({"authorization": "Bearer bob"})).await?;
    let bob = bob.session.ok_or("bob got no session")?;

    // Two events on alice's stream: where she stopped reading, and what she missed.
    for (event, text) in [("alice-1", "seen"), ("alice-2", "alice-secret")] {
        let message =
            TransportMessage::Response(JSONRPCResponse::success(1i64.into(), json!(text)));
        events.store_event(&alice, event, &message).await?;
    }

    for (who, status, headers) in [
        ("nobody", 401, json!({})),
        (
            "nobody, a made-up event",
            401,
            json!({"last-event-id": "bogus"}),
        ),
        (
            "nobody, alice's session",
            401,
            json!({"mcp-session-id": alice}),
        ),
        (
            "bob, alice's session",
            404,
            json!({"authorization": "Bearer bob", "mcp-session-id": alice, "last-event-id": "alice-1"}),
        ),
        (
            "bob, alice's event",
            200,
            json!({"authorization": "Bearer bob", "mcp-session-id": bob, "last-event-id": "alice-1"}),
        ),
    ] {
        let stream = tab.call("GET", &headers, None).await?;
        assert_eq!(stream.status, status, "{who}: {stream:?}");
        assert!(!stream.body.contains("alice-secret"), "{who}: {stream:?}");
    }
    for (who, status, headers) in [
        ("nobody", 401, json!({"mcp-session-id": alice})),
        (
            "bob",
            404,
            json!({"authorization": "Bearer bob", "mcp-session-id": alice}),
        ),
    ] {
        assert_eq!(
            tab.open_vault(&headers).await?.status,
            status,
            "{who} calls"
        );
        let deleted = tab.call("DELETE", &headers, None).await?;
        assert_eq!(deleted.status, status, "{who} deletes");
    }

    // After all of that, alice still has her session, and everything in it.
    let signed_in = json!({"authorization": "Bearer alice", "mcp-session-id": alice});
    // She calls before she resumes: with a stream open, answers arrive on it.
    let answer = tab.open_vault(&signed_in).await?;
    assert!(answer.body.contains("alice"), "{answer:?}");
    let mut resume = signed_in.clone();
    resume["last-event-id"] = json!("alice-1");
    let stream = tab.call("GET", &resume, None).await?;
    assert_eq!(stream.status, 200);
    assert!(stream.body.contains("alice-secret"), "{stream:?}");
    assert_eq!(tab.call("DELETE", &signed_in, None).await?.status, 200);
    // A server without sessions opens no stream for an id, whoever sends it.
    let server = Server::builder()
        .tool("vault", Vault::default())
        .auth_provider(NameIsToken { required: true });
    let url = serve(server, StreamableHttpServerConfig::stateless()).await?;
    let mut stateless = Tab::open(&browser, &url, &decisions).await?;
    let with_alices = json!({"authorization": "Bearer bob", "mcp-session-id": alice});
    assert_eq!(stateless.call("GET", &with_alices, None).await?.status, 405);
    assert_eq!(stateless.open_vault(&with_alices).await?.status, 200);
    stateless.save_trace("stateless", &["Bearer", "alice", "bob"])?;

    tab.save_trace("sessions", &["Bearer", "alice", &alice, &bob])?;
    Ok(browser.close().await?)
}

#[tokio::test]
async fn a_page_cannot_choose_its_identity() -> Outcome {
    let (decisions, _recording) = Decisions::record();
    let says_admin = json!({"x-pmcp-user-id": "admin"});
    let vault = || Server::builder().tool("vault", Vault::default());
    let stateless = StreamableHttpServerConfig::stateless;
    let browser = chrome().await?;

    let mut open = Tab::open(&browser, &serve(vault(), stateless()).await?, &decisions).await?;
    let answer = open.open_vault(&says_admin).await?;
    assert_eq!(answer.status, 200);
    assert!(!answer.body.contains("admin"), "{answer:?}");

    // The control: the same header does name the caller once the server opts in.
    let trusting = vault().trust_proxy_identity_headers();
    let mut trusting =
        Tab::open(&browser, &serve(trusting, stateless()).await?, &decisions).await?;
    let answer = trusting.open_vault(&says_admin).await?;
    assert!(answer.body.contains("admin"), "{answer:?}");

    // A page of another site cannot even ask: the browser refuses to send it.
    let mut elsewhere = Tab {
        page: open.page,
        server: trusting.server.clone(),
        decisions: decisions.clone(),
    };
    let answer = elsewhere.open_vault(&says_admin).await?;
    assert_eq!(answer.status, 0, "{answer:?}");
    trusting.save_trace("proxy-identity", &["admin"])?;
    Ok(browser.close().await?)
}

/// Accepts the tokens its validator accepts.
struct Jwt(JwtValidator);

#[async_trait]
impl AuthProvider for Jwt {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        match header.and_then(|h| h.strip_prefix("Bearer ")) {
            Some(token) => self.0.validate(token).await.map(Some),
            None => Ok(None),
        }
    }
}

struct OnlyAlice;

#[async_trait]
impl ToolAuthorizer for OnlyAlice {
    async fn can_access_tool(&self, auth: &AuthContext, _tool: &str) -> pmcp::Result<bool> {
        Ok(auth.subject == "alice")
    }

    async fn required_scopes_for_tool(&self, _tool: &str) -> pmcp::Result<Vec<String>> {
        Ok(vec![])
    }
}

#[tokio::test]
async fn only_a_token_for_this_app_opens_the_vault() -> Outcome {
    let (decisions, _recording) = Decisions::record();
    let issuer = Issuer::start().await?;
    let iss = issuer.url.as_str();
    let mut config = JwtValidatorConfig::cognito("local", "pool", "this-app");
    config.issuer = issuer.url.clone();
    config.jwks_uri = Some(issuer.jwks_uri.clone());
    let vault = Vault::default();
    let server = Server::builder()
        .tool("vault", vault.clone())
        .auth_provider(Jwt(JwtValidator::new(config).await?));
    let browser = chrome().await?;
    let url = serve(server, StreamableHttpServerConfig::stateless()).await?;
    let mut tab = Tab::open(&browser, &url, &decisions).await?;

    assert_eq!(tab.open_vault(&json!({})).await?.status, 401, "no token");
    for (attempt, claims) in [
        ("no audience", json!({"iss": iss})),
        ("another app", json!({"iss": iss, "aud": "other"})),
        ("no issuer", json!({"aud": "this-app"})),
        (
            "another issuer",
            json!({"iss": "https://other.example", "aud": "this-app"}),
        ),
    ] {
        let token = format!("Bearer {}", issuer.sign(claims)?);
        let answer = tab.open_vault(&json!({"authorization": token})).await?;
        assert_eq!(answer.status, 401, "{attempt}: {answer:?}");
    }
    assert_eq!(vault.runs(), 0, "a refused token still ran the tool");

    let token = issuer.sign(json!({"iss": iss, "aud": "this-app"}))?;
    let token = json!({"authorization": format!("Bearer {token}")});
    let answer = tab.open_vault(&token).await?;
    assert!(answer.body.contains("alice"), "{answer:?}");
    assert_eq!(vault.runs(), 1);
    tab.save_trace("jwt", &["Bearer", "eyJ", "alice", &issuer.url])?;
    Ok(browser.close().await?)
}

#[tokio::test]
async fn the_authorizer_decides_who_opens_the_vault() -> Outcome {
    let (decisions, _recording) = Decisions::record();
    let vault = Vault::default();
    let tool: Arc<dyn ToolHandler> = Arc::new(vault.clone());
    let info = ToolInfo {
        name: "vault".into(),
        description: String::new(),
        input_schema: json!({"type": "object"}),
    };
    let by_hand = WorkflowPromptHandler::new(
        SequentialWorkflow::new("open", "open the vault")
            .step(WorkflowStep::new("open", ToolHandle::new("vault")).bind("opened")),
        HashMap::from([(Arc::from("vault"), info)]),
        HashMap::from([(Arc::from("vault"), tool)]),
        None,
    );
    let server = Server::builder()
        .tool("vault", vault.clone())
        .prompt("by-hand", by_hand)
        .auth_provider(NameIsToken { required: false })
        .tool_authorizer(OnlyAlice);
    let browser = chrome().await?;
    let url = serve(server, StreamableHttpServerConfig::stateless()).await?;
    let mut tab = Tab::open(&browser, &url, &decisions).await?;

    tab.open_vault(&json!({})).await?;
    tab.open_vault(&json!({"authorization": "Bearer bob"}))
        .await?;
    let by_hand = json!({"name": "by-hand", "arguments": {}});
    tab.rpc(&json!({}), "prompts/get", by_hand.clone()).await?;
    assert_eq!(vault.runs(), 0, "a refused caller still ran the tool");
    let answer = tab
        .open_vault(&json!({"authorization": "Bearer alice"}))
        .await?;
    assert!(answer.body.contains("alice"), "{answer:?}");
    assert_eq!(vault.runs(), 1);
    tab.rpc(
        &json!({"authorization": "Bearer alice"}),
        "prompts/get",
        by_hand,
    )
    .await?;
    assert_eq!(vault.runs(), 2);
    let trace = tab.save_trace("tool-authorizer", &["Bearer", "alice", "bob"])?;
    assert_eq!(trace.matches("\"tool refused\"").count(), 3, "{trace}");
    assert_eq!(trace.matches("\"tool granted\"").count(), 2, "{trace}");
    Ok(browser.close().await?)
}

#[tokio::test]
async fn openapi_callers_are_told_apart_by_their_token() -> Outcome {
    let (decisions, _recording) = Decisions::record();
    let browser = chrome().await?;
    let server = targets::openapi_server().await?;
    let url = serve_built(server, StreamableHttpServerConfig::default()).await?;
    let mut tab = Tab::open(&browser, &url, &decisions).await?;

    let alice = json!({"authorization": "Bearer alice-token"});
    let session = tab.sign_in(&alice).await?.session.ok_or("no session")?;
    for headers in [
        json!({"authorization": "Bearer bob-token", "mcp-session-id": session}),
        json!({"mcp-session-id": session}),
    ] {
        let answer = tab.rpc(&headers, "tools/list", json!({})).await?;
        assert_eq!(answer.status, 404, "{answer:?}");
        assert_eq!(tab.call("GET", &headers, None).await?.status, 404);
        assert_eq!(tab.call("DELETE", &headers, None).await?.status, 404);
    }
    let alice = json!({"authorization": "Bearer alice-token", "mcp-session-id": session});
    let answer = tab.rpc(&alice, "tools/list", json!({})).await?;
    assert!(answer.body.contains("get_line"), "{answer:?}");
    tab.save_trace("openapi-callers", &["Bearer", "alice-token", "bob-token"])?;
    Ok(browser.close().await?)
}
