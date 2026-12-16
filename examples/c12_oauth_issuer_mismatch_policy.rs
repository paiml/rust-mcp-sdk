//! Example: the opt-in OAuth issuer-mismatch policy, against a local OAuth proxy.
//!
//! Run with:
//!   cargo run --example c12_oauth_issuer_mismatch_policy --features full
//!
//! This example needs no network access, no browser and no credentials. It
//! starts a local `mockito` server that plays an OAuth PROXY in front of an
//! upstream identity provider — the shape pmcp.run serves in front of Amazon
//! Cognito: the discovery document is served from the MCP host, its
//! authorization, token and registration endpoints are on that host, but its
//! `issuer` names the upstream Cognito user pool.
//!
//! # What it shows
//!
//! 1. Refusal (default) — `IssuerMismatchPolicy::Strict` refuses the document,
//!    because RFC 8414 section 3.3 requires its `issuer` to equal the issuer
//!    the discovery URL was built from.
//! 2. Acceptance (opt-in) — `IssuerMismatchPolicy::AcceptDeclared` accepts it,
//!    because every endpoint the client contacts is on the origin it fetched
//!    the document from. The declared issuer is returned as `metadata.issuer`.
//! 3. Refusal (opt-in) — the same opt-in refuses a variant whose token endpoint
//!    is on another host: the relaxation covers only endpoints on the fetch
//!    origin.
//!
//! The two refusals are EXPECTED outcomes that this example handles and
//! reports. It exits 0.

use mockito::{Server, ServerGuard};
use pmcp::client::auth::{IssuerMismatchPolicy, OidcDiscoveryClient};
use serde_json::{json, Value};

/// The upstream issuer the proxy declares (the measured Cognito user-pool shape).
const DECLARED_ISSUER: &str = "https://cognito-idp.us-east-1.amazonaws.com/us-east-1_example";

/// The proxy's discovery document: endpoints on `mcp_base`, issuer upstream.
fn proxy_document(mcp_base: &str) -> Value {
    json!({
        "issuer": DECLARED_ISSUER,
        "authorization_endpoint": format!("{mcp_base}/oauth2/authorize"),
        "token_endpoint": format!("{mcp_base}/oauth2/token"),
        "registration_endpoint": format!("{mcp_base}/oauth2/register"),
        "jwks_uri": format!("{DECLARED_ISSUER}/.well-known/jwks.json"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
    })
}

/// Serve `document` on both well-known discovery paths of `server`.
async fn serve(server: &mut ServerGuard, document: &Value) {
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
    ] {
        server
            .mock("GET", path)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(document.to_string())
            .create_async()
            .await;
    }
}

/// Print the first line of a refusal; the full text also carries remediation.
fn report_refusal(label: &str, error: &pmcp::Error) {
    let text = error.to_string();
    let first_line = text.lines().next().unwrap_or_default();
    println!("{label}: REFUSED (expected)\n    {first_line}\n");
}

#[tokio::main]
async fn main() -> pmcp::Result<()> {
    println!("=== OAuth issuer-mismatch policy ===\n");

    // The OAuth proxy: everything on its own origin, issuer upstream.
    let mut proxy = Server::new_async().await;
    let mcp_base = proxy.url();
    serve(&mut proxy, &proxy_document(&mcp_base)).await;
    println!("Proxy origin:    {mcp_base}");
    println!("Declared issuer: {DECLARED_ISSUER}\n");

    // 1. The default policy refuses the mismatched document.
    match OidcDiscoveryClient::new().discover(&mcp_base).await {
        Ok(metadata) => {
            return Err(pmcp::Error::internal(format!(
                "1. Strict: unexpectedly accepted issuer {}",
                metadata.issuer
            )));
        },
        Err(error) => report_refusal("1. Strict (default)", &error),
    }

    // 2. The opt-in accepts it, because every contacted endpoint is on the
    //    origin the document was fetched from.
    let accept_declared = OidcDiscoveryClient::new()
        .with_issuer_mismatch_policy(IssuerMismatchPolicy::AcceptDeclared);
    let metadata = accept_declared.discover(&mcp_base).await?;
    println!("2. AcceptDeclared: ACCEPTED");
    println!("    issuer:                 {}", metadata.issuer);
    println!(
        "    authorization_endpoint: {}",
        metadata.authorization_endpoint
    );
    println!("    token_endpoint:         {}", metadata.token_endpoint);
    println!(
        "    registration_endpoint:  {}\n",
        metadata
            .registration_endpoint
            .as_deref()
            .unwrap_or("<none>")
    );

    // 3. The opt-in still refuses a token endpoint on another host.
    let mut off_origin = Server::new_async().await;
    let off_origin_base = off_origin.url();
    let mut document = proxy_document(&off_origin_base);
    document["token_endpoint"] = json!(format!("{DECLARED_ISSUER}/oauth2/token"));
    serve(&mut off_origin, &document).await;
    match OidcDiscoveryClient::new()
        .with_issuer_mismatch_policy(IssuerMismatchPolicy::AcceptDeclared)
        .discover(&off_origin_base)
        .await
    {
        Ok(metadata) => {
            return Err(pmcp::Error::internal(format!(
                "3. AcceptDeclared, off-origin token endpoint: unexpectedly accepted issuer {}",
                metadata.issuer
            )));
        },
        Err(error) => report_refusal("3. AcceptDeclared, off-origin token endpoint", &error),
    }

    println!("Done.");
    Ok(())
}
