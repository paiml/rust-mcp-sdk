//! A tool authorizer, asked on every route to a tool.
//!
//! A direct call, a task-augmented call and a workflow step all reach the same
//! tool. Until pmcp 2.27 the last two, and any caller without an identity,
//! skipped the authorizer.
//!
//! Run with: `cargo run --example s62_auth_tool_authorizer --features full`

#[path = "support/auth_probe.rs"]
mod auth_probe;

use async_trait::async_trait;
use auth_probe::{Http, NameIsToken, Report, Vault};
use pmcp::server::auth::{AuthContext, ToolAuthorizer};
use pmcp::server::streamable_http_server::StreamableHttpServerConfig;
use pmcp::server::task_store::InMemoryTaskStore;
use pmcp::server::workflow::{
    SequentialWorkflow, ToolHandle, ToolInfo, WorkflowPromptHandler, WorkflowStep,
};
use pmcp::{Server, ToolHandler};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut report = Report::new("s62_auth_tool_authorizer");
    let vault = Vault::default();
    let workflow = SequentialWorkflow::new("open", "open the vault")
        .step(WorkflowStep::new("open", ToolHandle::new("vault")).bind("opened"));
    // The same workflow, built by hand and registered as a plain prompt.
    let info = ToolInfo {
        name: "vault".into(),
        description: String::new(),
        input_schema: json!({"type": "object"}),
    };
    let tool: Arc<dyn ToolHandler> = Arc::new(vault.clone());
    let by_hand = WorkflowPromptHandler::new(
        workflow.clone(),
        HashMap::from([(Arc::from("vault"), info)]),
        HashMap::from([(Arc::from("vault"), tool)]),
        None,
    );
    let server = Server::builder()
        .name("auth-tool-authorizer")
        .version("1.0.0")
        .tool("vault", vault.clone())
        .prompt_workflow(workflow)?
        .prompt("by-hand", by_hand)
        .auth_provider(NameIsToken { required: false })
        .tool_authorizer(OnlyAdmin)
        .task_store(Arc::new(InMemoryTaskStore::new()))
        .build()?;
    let http = Http::serve(server, StreamableHttpServerConfig::stateless()).await?;

    let direct = json!({"name": "vault", "arguments": {}});
    let task = json!({"name": "vault", "arguments": {}, "task": {"ttl": 60000}});
    let prompt = json!({"name": "open", "arguments": {}});
    let prompt_by_hand = json!({"name": "by-hand", "arguments": {}});
    let routes = [
        ("tool-direct", "tools/call", direct),
        ("tool-task", "tools/call", task),
        ("tool-workflow", "prompts/get", prompt),
        ("tool-workflow-by-hand", "prompts/get", prompt_by_hand),
    ];
    for (surface, method, params) in routes {
        for (attempt, headers) in [
            ("nobody opens the vault", vec![]),
            ("bob opens the vault", vec![("authorization", "Bearer bob")]),
        ] {
            let before = vault.runs();
            http.send(&headers, method, params.clone()).await?;
            // A task runs after its reply; give a wrongly admitted one time to.
            tokio::time::sleep(Duration::from_millis(200)).await;
            report.must_refuse(surface, attempt, vault.runs() > before);
        }
        let before = vault.runs();
        let admin = [("authorization", "Bearer admin")];
        http.send(&admin, method, params).await?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        report.must_grant(surface, "admin opens the vault", vault.runs() > before);
    }

    Ok(report.finish()?)
}
