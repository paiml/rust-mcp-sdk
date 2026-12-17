//! Who a session of an OpenAPI server belongs to.
//!
//! The server forwards each caller's token to its backend and never verifies
//! it, so the token is all that tells two callers apart. Until
//! pmcp-openapi-server 0.4.3 they all had the same name.
//!
//! Run with: `cargo run -p mcp-e2e-tests --example openapi_callers`

#[path = "../../../examples/support/auth_probe.rs"]
mod auth_probe;
#[path = "../support/targets.rs"]
mod targets;

use auth_probe::{Http, Report};
use pmcp::server::streamable_http_server::StreamableHttpServerConfig;
use serde_json::json;

const ALICE: (&str, &str) = ("authorization", "Bearer alice-token");
const BOB: (&str, &str) = ("authorization", "Bearer bob-token");

#[tokio::main]
async fn main() -> Result<(), targets::AnyError> {
    let mut report = Report::new("openapi_callers");
    let server = targets::openapi_server().await?;
    let http = Http::serve(server, StreamableHttpServerConfig::default()).await?;
    let alice = http.initialize(&[ALICE]).await?.ok_or("no session")?;
    let in_alices = ("mcp-session-id", alice.as_str());

    for (who, headers) in [("bob", vec![BOB, in_alices]), ("nobody", vec![in_alices])] {
        let call = http.send(&headers, "tools/list", json!({})).await?;
        let (stream, _) = http.stream(&headers).await?;
        let delete = http.delete(&headers).await?;
        for (verb, status) in [
            ("calls", call.status().as_u16()),
            ("streams", stream),
            ("deletes", delete),
        ] {
            report.must_refuse(
                "openapi-session",
                &format!("{who} {verb} in alice's"),
                status == 200,
            );
        }
    }
    let status = http.delete(&[ALICE, in_alices]).await?;
    report.must_grant(
        "openapi-session",
        "alice deletes her session",
        status == 200,
    );
    Ok(report.finish()?)
}
