//! Who a caller is, and which tools they may reach.
//!
//! `X-PMCP-*` headers name a caller only on a server that opted in, a provider
//! that requires auth is never satisfied by "no identity", and the tool
//! authorizer is asked on every route to a tool.

#![cfg(all(
    feature = "streamable-http",
    feature = "http-client",
    not(target_arch = "wasm32")
))]

use async_trait::async_trait;
use pmcp::server::auth::{AuthContext, AuthProvider, ToolAuthorizer};
use pmcp::server::http_middleware::ServerHttpMiddlewareChain;
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::server::task_store::InMemoryTaskStore;
use pmcp::server::workflow::{SequentialWorkflow, ToolHandle, WorkflowPromptHandler, WorkflowStep};
use pmcp::types::{TaskSupport, ToolExecution, ToolInfo};
use pmcp::{RequestHandlerExtra, Server, ServerBuilder, ToolHandler};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Counts its runs: what matters is whether the tool ran, not how a refusal reads.
#[derive(Clone, Default)]
struct Vault(Arc<AtomicUsize>);

#[async_trait]
impl ToolHandler for Vault {
    async fn handle(&self, _args: Value, extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(json!({ "caller": extra.auth_context().map(|c| c.subject.clone()) }))
    }

    fn metadata(&self) -> Option<ToolInfo> {
        let mut info = ToolInfo::new("vault", None, json!({ "type": "object" }));
        info.execution = Some(ToolExecution::new().with_task_support(TaskSupport::Optional));
        Some(info)
    }
}

impl Vault {
    fn runs(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// `Bearer <name>` is `<name>`; no header is "no identity", not an error.
struct Provider {
    required: bool,
}

#[async_trait]
impl AuthProvider for Provider {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        Ok(header
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(AuthContext::new))
    }

    fn is_required(&self) -> bool {
        self.required
    }
}

struct OnlyAdmin;

#[async_trait]
impl ToolAuthorizer for OnlyAdmin {
    async fn can_access_tool(&self, auth: &AuthContext, _tool: &str) -> pmcp::Result<bool> {
        Ok(auth.subject == "admin")
    }

    async fn required_scopes_for_tool(&self, _tool: &str) -> pmcp::Result<Vec<String>> {
        Ok(vec![])
    }
}

fn builder(vault: &Vault) -> ServerBuilder {
    Server::builder()
        .name("tool-access")
        .version("1.0.0")
        .tool("vault", vault.clone())
}

struct Http {
    url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Http {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Http {
    async fn serve(server: Server, middleware: bool) -> Self {
        let mut config = StreamableHttpServerConfig::stateless();
        config.http_middleware = middleware.then(|| Arc::new(ServerHttpMiddlewareChain::new()));
        let (addr, task) = StreamableHttpServer::with_config(
            "127.0.0.1:0".parse().unwrap(),
            Arc::new(Mutex::new(server)),
            config,
        )
        .start()
        .await
        .unwrap();
        Self {
            url: format!("http://{addr}/"),
            task,
        }
    }

    async fn send(&self, headers: &[(&str, &str)], method: &str, params: Value) -> (u16, String) {
        let mut request = reqwest::Client::new()
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let response = request.body(body.to_string()).send().await.unwrap();
        (response.status().as_u16(), response.text().await.unwrap())
    }

    async fn call_vault(&self, headers: &[(&str, &str)]) -> (u16, String) {
        self.send(
            headers,
            "tools/call",
            json!({"name": "vault", "arguments": {}}),
        )
        .await
    }
}

const FORGED: (&str, &str) = ("x-pmcp-user-id", "admin");

#[tokio::test]
async fn proxy_identity_headers_are_ignored_unless_trusted() {
    for middleware in [false, true] {
        let vault = Vault::default();
        let plain = Http::serve(builder(&vault).build().unwrap(), middleware).await;
        let (status, body) = plain.call_vault(&[FORGED]).await;
        assert_eq!(status, 200);
        assert!(!body.contains("admin"), "middleware={middleware}: {body}");
        assert_eq!(vault.runs(), 1);

        let by_builder = builder(&vault)
            .trust_proxy_identity_headers()
            .build()
            .unwrap();
        let by_value = builder(&vault)
            .build()
            .unwrap()
            .with_trusted_proxy_identity_headers();
        for server in [by_builder, by_value] {
            let trusting = Http::serve(server, middleware).await;
            let (_, body) = trusting.call_vault(&[FORGED]).await;
            assert!(body.contains("admin"), "middleware={middleware}: {body}");
        }
    }
}

#[tokio::test]
async fn an_auth_provider_outranks_trusted_proxy_headers() {
    let vault = Vault::default();
    let server = builder(&vault)
        .auth_provider(Provider { required: true })
        .trust_proxy_identity_headers()
        .build()
        .unwrap();
    let http = Http::serve(server, false).await;
    assert_eq!(http.call_vault(&[FORGED]).await.0, 401);
    let (_, body) = http
        .call_vault(&[FORGED, ("authorization", "Bearer bob")])
        .await;
    assert!(body.contains("bob") && !body.contains("admin"), "{body}");
}

#[tokio::test]
async fn a_required_provider_returning_no_identity_is_a_401() {
    for middleware in [false, true] {
        let vault = Vault::default();
        let strict = builder(&vault)
            .auth_provider(Provider { required: true })
            .build()
            .unwrap();
        let http = Http::serve(strict, middleware).await;
        assert_eq!(http.call_vault(&[]).await.0, 401);
        assert_eq!(vault.runs(), 0);
        assert_eq!(
            http.call_vault(&[("authorization", "Bearer bob")]).await.0,
            200
        );

        let optional = builder(&vault)
            .auth_provider(Provider { required: false })
            .build()
            .unwrap();
        let http = Http::serve(optional, middleware).await;
        assert_eq!(http.call_vault(&[]).await.0, 200);
        assert_eq!(vault.runs(), 2);
    }
}

/// Every route to the tool, for every caller.
#[tokio::test]
async fn the_authorizer_guards_direct_task_and_workflow_calls() {
    let vault = Vault::default();
    let workflow = SequentialWorkflow::new("open", "open the vault")
        .step(WorkflowStep::new("open", ToolHandle::new("vault")).bind("out"));
    // The same workflow, built by hand and registered as a plain prompt.
    let by_hand = WorkflowPromptHandler::new(
        workflow.clone(),
        HashMap::from([(
            Arc::from("vault"),
            pmcp::server::workflow::ToolInfo {
                name: "vault".into(),
                description: String::new(),
                input_schema: json!({"type": "object"}),
            },
        )]),
        HashMap::from([(
            Arc::from("vault"),
            Arc::new(vault.clone()) as Arc<dyn ToolHandler>,
        )]),
        None,
    );
    // The workflow is registered BEFORE the authorizer: order must not matter.
    let server = builder(&vault)
        .prompt_workflow(workflow)
        .unwrap()
        .prompt("by-hand", by_hand)
        .auth_provider(Provider { required: false })
        .tool_authorizer(OnlyAdmin)
        .task_store(Arc::new(InMemoryTaskStore::new()))
        .build()
        .unwrap();
    let http = Http::serve(server, false).await;

    let routes = [
        ("tools/call", json!({"name": "vault", "arguments": {}})),
        (
            "tools/call",
            json!({"name": "vault", "arguments": {}, "task": {"ttl": 60000}}),
        ),
        ("prompts/get", json!({"name": "open", "arguments": {}})),
        ("prompts/get", json!({"name": "by-hand", "arguments": {}})),
    ];
    for (method, params) in routes {
        let before = vault.runs();
        for headers in [&[][..], &[("authorization", "Bearer bob")][..]] {
            let (_, body) = http.send(headers, method, params.clone()).await;
            assert_eq!(vault.runs(), before, "{method} {params}: {body}");
        }
        let admin = [("authorization", "Bearer admin")];
        let (_, body) = http.send(&admin, method, params.clone()).await;
        assert_eq!(vault.runs(), before + 1, "{method} {params}: {body}");
    }
}
