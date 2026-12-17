//! What a call costs, in the library and over HTTP, with and without
//! authentication.
//!
//! `library/*` calls `ServerCore` in process and validates a JWT. `http/*`
//! sends one request at a time to a live server on localhost. The anonymous
//! and refused cases are the baselines that show what authentication adds.
//!
//! Run with: `cargo bench --bench auth_calls --features full`, or `make perf`
//! for this and a load test.

#[path = "../examples/support/auth_probe.rs"]
mod auth_probe;
#[path = "../examples/support/jwt_issuer.rs"]
mod jwt_issuer;

use async_trait::async_trait;
use auth_probe::{Http, NameIsToken, Vault};
use criterion::{criterion_group, criterion_main, Criterion};
use jwt_issuer::Issuer;
use pmcp::server::auth::config::JwtValidatorConfig;
use pmcp::server::auth::TokenValidator as _;
use pmcp::server::auth::{AuthContext, JwtValidator, ToolAuthorizer};
use pmcp::server::builder::ServerCoreBuilder;
use pmcp::server::core::{ProtocolHandler, ServerCore};
use pmcp::server::streamable_http_server::StreamableHttpServerConfig;
use pmcp::types::jsonrpc::ResponsePayload;
use pmcp::types::{Request, RequestId};
use pmcp::Server;
use serde_json::{json, Value};
use tokio::runtime::Runtime;

type AnyError = Box<dyn std::error::Error>;

const ALICE: &[(&str, &str)] = &[("authorization", "Bearer alice")];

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

fn request(value: Value) -> Request {
    serde_json::from_value(value).expect("request")
}

/// Send a request to the server in process. Panics on an error response: an
/// error is cheaper than an answer and would pass for a fast one.
async fn call(server: &ServerCore, request: &Request, auth: Option<AuthContext>) {
    let response = server
        .handle_request(RequestId::from(1i64), request.clone(), auth)
        .await;
    assert!(
        matches!(response.payload, ResponsePayload::Result(_)),
        "{response:?}"
    );
}

fn library(c: &mut Criterion) {
    let rt = Runtime::new().expect("runtime");
    let builder = || {
        ServerCoreBuilder::new()
            .name("perf")
            .version("1.0.0")
            .stateless_mode(true)
            .tool("vault", Vault::default())
    };
    let open = builder().build().expect("open server");
    let guarded = builder()
        .tool_authorizer(Everyone)
        .build()
        .expect("guarded server");
    let list = request(json!({"method": "tools/list", "params": {}}));
    let params = json!({"name": "vault", "arguments": {}});
    let vault = request(json!({"method": "tools/call", "params": params}));
    let alice = || Some(AuthContext::new("alice"));

    let mut group = c.benchmark_group("library");
    group.bench_function("tools_list", |b| {
        b.to_async(&rt).iter(|| call(&open, &list, None));
    });
    group.bench_function("tools_call", |b| {
        b.to_async(&rt).iter(|| call(&open, &vault, None));
    });
    group.bench_function("tools_call_authorized", |b| {
        b.to_async(&rt).iter(|| call(&guarded, &vault, alice()));
    });

    let (validator, token) = rt.block_on(jwt()).expect("validator");
    group.bench_function("jwt_validate", |b| {
        b.to_async(&rt)
            .iter(|| async { validator.validate(&token).await.expect("valid token") });
    });
    group.finish();
}

/// A validator whose key set is already cached, and a token it accepts.
async fn jwt() -> Result<(JwtValidator, String), AnyError> {
    let issuer = Issuer::start().await?;
    let mut config = JwtValidatorConfig::cognito("local", "pool", "app");
    config.issuer = issuer.url.clone();
    config.jwks_uri = Some(issuer.jwks_uri.clone());
    let validator = JwtValidator::new(config).await?;
    let token = issuer.sign(json!({"iss": issuer.url, "aud": "app", "token_use": "access"}))?;
    validator.validate(&token).await?;
    Ok((validator, token))
}

fn http(c: &mut Criterion) {
    let rt = Runtime::new().expect("runtime");
    let serve = |required: Option<bool>| {
        let mut server = Server::builder()
            .name("perf")
            .version("1.0.0")
            .tool("vault", Vault::default());
        if let Some(required) = required {
            server = server.auth_provider(NameIsToken { required });
        }
        let server = server.build().expect("server");
        rt.block_on(Http::serve(server, StreamableHttpServerConfig::stateless()))
            .expect("serve")
    };
    let open = serve(None);
    let guarded = serve(Some(true));

    let mut group = c.benchmark_group("http");
    for (name, server, headers, expected) in [
        ("tools_call_anonymous", &open, &[][..], 200),
        ("tools_call_authenticated", &guarded, ALICE, 200),
        ("tools_call_refused", &guarded, &[][..], 401),
    ] {
        group.bench_function(name, |b| {
            b.to_async(&rt).iter(|| async {
                let (status, _) = server.open_vault(headers).await.expect("response");
                assert_eq!(status, expected, "{name}");
            });
        });
    }
    group.finish();
}

criterion_group!(benches, library, http);
criterion_main!(benches);
