//! Identity headers from a proxy, and providers that find no identity.
//!
//! `X-PMCP-*` headers name the caller only on a server that opted in with
//! `trust_proxy_identity_headers()`, which is safe only when clients cannot
//! reach it except through the proxy. See `docs/proxy-contract.md`.
//!
//! Run with: `cargo run --example s60_auth_proxy_identity --features full`

#[path = "support/auth_probe.rs"]
mod auth_probe;

use auth_probe::{Http, NameIsToken, Report, Vault};
use pmcp::server::streamable_http_server::StreamableHttpServerConfig;
use pmcp::{Server, ServerBuilder};

const SAYS_ADMIN: (&str, &str) = ("x-pmcp-user-id", "admin");
const BOB: (&str, &str) = ("authorization", "Bearer bob");

fn server() -> ServerBuilder {
    Server::builder()
        .name("auth-proxy-identity")
        .version("1.0.0")
        .tool("vault", Vault::default())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut report = Report::new("s60_auth_proxy_identity");
    let stateless = StreamableHttpServerConfig::stateless;

    let open = Http::serve(server().build()?, stateless()).await?;
    let (_, body) = open.open_vault(&[SAYS_ADMIN]).await?;
    report.must_refuse(
        "proxy-headers",
        "a client calls itself admin",
        body.contains("admin"),
    );

    let behind_proxy = server().trust_proxy_identity_headers().build()?;
    let behind_proxy = Http::serve(behind_proxy, stateless()).await?;
    let (_, body) = behind_proxy.open_vault(&[SAYS_ADMIN]).await?;
    report.must_grant(
        "proxy-headers",
        "a trusted proxy names admin",
        body.contains("admin"),
    );

    let both = server()
        .auth_provider(NameIsToken { required: true })
        .trust_proxy_identity_headers()
        .build()?;
    let both = Http::serve(both, stateless()).await?;
    let (_, body) = both.open_vault(&[SAYS_ADMIN, BOB]).await?;
    report.must_refuse(
        "proxy-headers",
        "bob's token, admin's header",
        body.contains("admin"),
    );

    let strict = server()
        .auth_provider(NameIsToken { required: true })
        .build()?;
    let strict = Http::serve(strict, stateless()).await?;
    let (status, _) = strict.open_vault(&[]).await?;
    report.must_refuse(
        "required-provider",
        "no identity, auth required",
        status == 200,
    );
    let (status, _) = strict.open_vault(&[BOB]).await?;
    report.must_grant("required-provider", "bob signs in", status == 200);

    Ok(report.finish()?)
}
