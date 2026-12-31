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
    /// The `WWW-Authenticate` value of a `401`: the provider's scheme and,
    /// when it publishes one, where its sign-in metadata is.
    challenge: Option<header::HeaderValue>,
}

/// The `WWW-Authenticate` value for `provider`.
///
/// A metadata URL that could not sit inside a quoted header parameter is left
/// out, so a misconfigured provider still gets a well-formed challenge.
fn challenge_for(provider: &dyn AuthProvider) -> Option<header::HeaderValue> {
    let scheme = provider.auth_scheme();
    let quotable = |url: &String| {
        (url.starts_with("https://") || url.starts_with("http://"))
            && !url
                .chars()
                .any(|c| c == '"' || c == '\\' || c.is_whitespace() || c.is_control())
    };
    let with_metadata = provider
        .resource_metadata_url()
        .filter(quotable)
        .map(|url| format!("{scheme} resource_metadata=\"{url}\""))
        .and_then(|value| header::HeaderValue::from_str(&value).ok());
    with_metadata.or_else(|| header::HeaderValue::from_str(scheme).ok())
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

    /// The `401` for a refused request, with this server's challenge.
    fn unauthorized(&self, message: &str) -> Response {
        let mut response = create_error_response(
            StatusCode::UNAUTHORIZED,
            error_codes::AUTHENTICATION_REQUIRED,
            message,
        );
        if let Some(challenge) = &self.challenge {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, challenge.clone());
        }
        response
    }
}

/// The server's auth policy, read through the server handle on first use.
async fn policy(state: &ServerState) -> &AuthPolicy {
    state
        .auth_policy
        .get_or_init(|| async {
            let server = state.server.get().await;
            let provider = server.get_auth_provider();
            AuthPolicy {
                challenge: provider.as_deref().and_then(challenge_for),
                provider,
                trust_proxy_identity_headers: server.trusts_proxy_identity_headers(),
            }
        })
        .await
}

/// Authenticate a request: the caller's identity, or a `401`.
pub(crate) async fn authenticate(
    state: &ServerState,
    headers: &HeaderMap,
) -> std::result::Result<Option<AuthContext>, Response> {
    let policy = policy(state).await;
    policy
        .authenticate(headers)
        .await
        .map_err(|message| policy.unauthorized(&message))
}

/// [`authenticate`], reporting a refusal to the middleware error hook.
pub(crate) async fn authenticate_with_error_hook(
    state: &ServerState,
    headers: &HeaderMap,
    http_middleware: &ServerHttpMiddlewareChain,
    context: &ServerHttpContext,
) -> std::result::Result<Option<AuthContext>, Response> {
    let policy = policy(state).await;
    match policy.authenticate(headers).await {
        Ok(caller) => Ok(caller),
        Err(message) => {
            let error = crate::Error::authentication(message.clone());
            let _ = http_middleware.handle_error(&error, context).await;
            Err(policy.unauthorized(&message))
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
        .map_err(|message| policy.unauthorized(&message))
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
            challenge: challenge_for(&Open),
        };
        assert_eq!(policy.challenge.as_ref().unwrap(), "Bearer");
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
