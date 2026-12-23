//! Who is calling: the one authentication rule every HTTP verb runs.
//!
//! POST (plain and middleware), GET, DELETE and inbound JSON-RPC responses all
//! resolve their caller here, so no verb can be served under a weaker rule than
//! another. What a credential is worth is decided by [`ingress::identify`], the
//! rule every other transport asks too.
//!
//! The server's auth configuration is read once and kept outside the server
//! handle. A tool handler parked on a peer call holds the `Locked` server mutex
//! for its whole duration, so a check that needed that mutex could never admit
//! the response which releases the handler.
//!
//! Every decision is a `tracing` event with target `mcp.auth`: refusals at
//! `info`, the rest at `debug`. An event never carries a credential, a session
//! id, a subject, or the provider's own error text, which may quote one.

// Why: this is a `pub(crate) mod`, so `pub(crate)` on its items is correct but
// clippy's nursery `redundant_pub_crate` flags it. Same resolution as
// `peer_channel.rs` and `v1_session.rs`.
#![allow(clippy::redundant_pub_crate)]

use super::{
    build_middleware_context, create_error_response, extract_auth_from_proxy_headers,
    run_request_middleware, ServerState,
};
use crate::server::auth::{ingress, AuthContext, AuthProvider};
use crate::server::http_middleware::{
    ServerHttpContext, ServerHttpMiddlewareChain, ServerHttpRequest,
};
use crate::types::protocol::error_codes;
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use std::sync::Arc;

/// The server's auth configuration, as the transport needs it.
#[derive(Clone)]
pub(crate) struct AuthPolicy {
    provider: Option<Arc<dyn AuthProvider>>,
    /// Consulted only when there is no provider.
    trust_proxy_identity_headers: bool,
}

impl AuthPolicy {
    /// Resolve the caller, or say why the request is refused.
    async fn authenticate(
        &self,
        headers: &HeaderMap,
    ) -> std::result::Result<Option<AuthContext>, String> {
        let Some(provider) = &self.provider else {
            let caller = self
                .trust_proxy_identity_headers
                .then(|| extract_auth_from_proxy_headers(headers))
                .flatten();
            ingress::admitted("proxy headers", caller.as_ref());
            return Ok(caller);
        };
        let values = headers.get_all(header::AUTHORIZATION).iter();
        let authorization = ingress::only_value(values.map(|value| value.to_str()))?;
        ingress::identify(provider.as_ref(), authorization).await
    }
}

/// The server's auth policy, read through the server handle on first use.
async fn policy(state: &ServerState) -> &AuthPolicy {
    state
        .auth_policy
        .get_or_init(|| async {
            let server = state.server.get().await;
            AuthPolicy {
                provider: server.get_auth_provider(),
                trust_proxy_identity_headers: server.trusts_proxy_identity_headers(),
            }
        })
        .await
}

fn unauthorized(message: &str) -> Response {
    create_error_response(
        StatusCode::UNAUTHORIZED,
        error_codes::AUTHENTICATION_REQUIRED,
        message,
    )
}

/// Authenticate a request: the caller's identity, or a `401`.
pub(crate) async fn authenticate(
    state: &ServerState,
    headers: &HeaderMap,
) -> std::result::Result<Option<AuthContext>, Response> {
    policy(state)
        .await
        .authenticate(headers)
        .await
        .map_err(|message| unauthorized(&message))
}

/// [`authenticate`], reporting a refusal to the middleware error hook.
pub(crate) async fn authenticate_with_error_hook(
    state: &ServerState,
    headers: &HeaderMap,
    http_middleware: &ServerHttpMiddlewareChain,
    context: &ServerHttpContext,
) -> std::result::Result<Option<AuthContext>, Response> {
    match policy(state).await.authenticate(headers).await {
        Ok(caller) => Ok(caller),
        Err(message) => {
            let error = crate::Error::authentication(message.clone());
            let _ = http_middleware.handle_error(&error, context).await;
            Err(unauthorized(&message))
        },
    }
}

/// Authenticate an inbound JSON-RPC response WITHOUT touching the server handle.
///
/// `Ok(None)` means no request has been authenticated on this transport yet, so
/// there is no session and nothing a response could answer.
pub(crate) async fn authenticate_response(
    state: &ServerState,
    headers: &HeaderMap,
) -> std::result::Result<Option<Option<AuthContext>>, Response> {
    let Some(policy) = state.auth_policy.get() else {
        return Ok(None);
    };
    policy
        .authenticate(headers)
        .await
        .map(Some)
        .map_err(|message| unauthorized(&message))
}

/// Authenticate a GET or DELETE, running the HTTP request middleware first.
///
/// The middleware runs for the same reason it runs on POST: it may reject the
/// request, or rewrite the headers the provider is about to read. Returns the
/// headers as the middleware left them.
pub(crate) async fn authenticate_bodyless(
    state: &ServerState,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> std::result::Result<(HeaderMap, Option<AuthContext>), Response> {
    let Some(http_middleware) = state.config.http_middleware.as_ref() else {
        let caller = authenticate(state, &headers).await?;
        return Ok((headers, caller));
    };
    let mut request = ServerHttpRequest::new(method, uri, headers, Vec::new());
    let context = build_middleware_context(&request);
    run_request_middleware(http_middleware, &mut request, &context).await?;
    let caller =
        authenticate_with_error_hook(state, &request.headers, http_middleware, &context).await?;
    Ok((request.headers, caller))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    /// Lets in anyone, with or without a name.
    struct Open;

    #[async_trait::async_trait]
    impl AuthProvider for Open {
        async fn validate_request(
            &self,
            _: Option<&str>,
        ) -> crate::error::Result<Option<AuthContext>> {
            Ok(None)
        }

        fn is_required(&self) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn an_authorization_must_be_one_readable_value() {
        let policy = AuthPolicy {
            provider: Some(Arc::new(Open)),
            trust_proxy_identity_headers: false,
        };
        let one = HeaderValue::from_static("Bearer a");
        let unreadable = HeaderValue::from_bytes(b"Bearer \xff").unwrap();
        for (values, let_in) in [
            (vec![], true),
            (vec![one.clone()], true),
            (vec![one.clone(), one], false),
            (vec![unreadable], false),
        ] {
            let mut headers = HeaderMap::new();
            for value in &values {
                headers.append(header::AUTHORIZATION, value.clone());
            }
            let answer = policy.authenticate(&headers).await;
            assert_eq!(answer.is_ok(), let_in, "{values:?}");
        }
    }
}
