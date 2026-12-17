//! A server that requires authentication, for load tests.
//!
//! It accepts any `Authorization: Bearer <name>` and has a tool, `vault`, behind
//! an authorizer, a workflow that calls it, and a widget. `PERF_STATELESS=1`
//! turns sessions off.
//! For measurement only: a real provider validates the token, see `s61`.
//!
//! Run with: `make perf`, or
//! `cargo run --release --example s63_perf_server --features full` and
//! `cargo pmcp loadtest run http://127.0.0.1:8099 --config benches/loadtest.toml --api-key alice`

#[path = "support/auth_probe.rs"]
mod auth_probe;

use async_trait::async_trait;
use auth_probe::{NameIsToken, Vault};
use pmcp::server::auth::{AuthContext, ToolAuthorizer};
use pmcp::server::mcp_apps::WidgetDir;
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::server::workflow::{
    SequentialWorkflow, ToolHandle, ToolInfo, WorkflowPromptHandler, WorkflowStep,
};
use pmcp::types::{Content, ListResourcesResult, ReadResourceResult};
use pmcp::{RequestHandlerExtra, ResourceHandler, Server, ToolHandler};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

struct Everyone;

#[async_trait]
impl ToolAuthorizer for Everyone {
    async fn can_access_tool(&self, _auth: &AuthContext, _tool: &str) -> pmcp::Result<bool> {
        Ok(true)
    }

    async fn required_scopes_for_tool(&self, _tool: &str) -> pmcp::Result<Vec<String>> {
        Ok(vec![])
    }
}

struct Widgets(WidgetDir);

#[async_trait]
impl ResourceHandler for Widgets {
    async fn read(&self, uri: &str, _: RequestHandlerExtra) -> pmcp::Result<ReadResourceResult> {
        let name = uri.strip_prefix("ui://app/").unwrap_or(uri);
        let page = self.0.read_widget(name);
        if page.contains("Widget Load Error") {
            return Err(pmcp::Error::not_found(name));
        }
        Ok(ReadResourceResult::new(vec![Content::text(page)]))
    }

    async fn list(
        &self,
        _: Option<String>,
        _: RequestHandlerExtra,
    ) -> pmcp::Result<ListResourcesResult> {
        Ok(ListResourcesResult::new(vec![]))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::var("PERF_ADDR").unwrap_or_else(|_| "127.0.0.1:8099".into());
    let widgets = std::env::temp_dir().join(format!("pmcp-perf-{}", std::process::id()));
    std::fs::create_dir_all(&widgets)?;
    std::fs::write(widgets.join("board.html"), "<p>the board</p>")?;

    let vault: Arc<dyn ToolHandler> = Arc::new(Vault::default());
    let info = ToolInfo {
        name: "vault".into(),
        description: String::new(),
        input_schema: json!({"type": "object"}),
    };
    let workflow = WorkflowPromptHandler::new(
        SequentialWorkflow::new("open", "open the vault")
            .step(WorkflowStep::new("open", ToolHandle::new("vault")).bind("opened")),
        HashMap::from([(Arc::from("vault"), info)]),
        HashMap::from([(Arc::from("vault"), vault.clone())]),
        None,
    );
    let server = Server::builder()
        .name("perf")
        .version("1.0.0")
        .tool_arc("vault", vault)
        .prompt("open", workflow)
        .resources(Widgets(WidgetDir::new(widgets)))
        .auth_provider(NameIsToken { required: true })
        .tool_authorizer(Everyone)
        .build()?;
    let config = match std::env::var_os("PERF_STATELESS") {
        Some(_) => StreamableHttpServerConfig::stateless(),
        None => StreamableHttpServerConfig::default(),
    };
    let (address, task) =
        StreamableHttpServer::with_config(address.parse()?, Arc::new(Mutex::new(server)), config)
            .start()
            .await?;
    println!("listening on http://{address}");
    Ok(task.await?)
}
