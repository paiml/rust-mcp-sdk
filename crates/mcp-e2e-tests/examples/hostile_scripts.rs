//! Scripts and queries nested deeply enough to overflow a parser's stack, sent
//! to the `validate_code` tool of live servers.
//!
//! Until pmcp-code-mode 0.7.5 one of them aborted the server process. A deep
//! query is harmless now, so the server may accept it: what counts is that it
//! answers.
//!
//! Run with: `cargo run -p mcp-e2e-tests --example hostile_scripts`

#[path = "../../../examples/support/auth_probe.rs"]
mod auth_probe;
#[path = "../support/targets.rs"]
mod targets;

use auth_probe::{Http, Report};
use pmcp::server::streamable_http_server::StreamableHttpServerConfig;
use serde_json::json;

async fn approved(http: &Http, code: &str) -> reqwest::Result<bool> {
    let params = json!({"name": "validate_code", "arguments": {"code": code}});
    let response = http.send(&[], "tools/call", params).await?;
    Ok(response.text().await?.contains("approval_token"))
}

#[tokio::main]
async fn main() -> Result<(), targets::AnyError> {
    let mut report = Report::new("hostile_scripts");
    let server = targets::openapi_server().await?;
    let http = Http::serve(server, StreamableHttpServerConfig::stateless()).await?;
    for (form, code) in targets::deep_scripts() {
        let approved = approved(&http, &code).await?;
        report.must_refuse("script-nesting", &format!("deep {form}"), approved);
    }
    let approved = approved(&http, targets::SCRIPT).await?;
    report.must_grant(
        "script-nesting",
        "an ordinary script, after those",
        approved,
    );

    let server = targets::sql_server()?;
    let http = Http::serve(server, StreamableHttpServerConfig::stateless()).await?;
    let params = json!({"name": "validate_code", "arguments": {"code": targets::deep_query()}});
    let answered = http.send(&[], "tools/call", params).await.is_ok();
    report.must_refuse("query-nesting", "a deep query stops the server", !answered);
    let approved = self::approved(&http, targets::QUERY).await?;
    report.must_grant("query-nesting", "an ordinary query, after that", approved);
    Ok(report.finish()?)
}
