//! Tower middleware layers for MCP server security.
//!
//! Provides composable Tower Layers for DNS rebinding protection and
//! security response headers. These layers wrap OUTSIDE the existing
//! `ServerHttpMiddleware` chain.

pub mod dns_rebinding;
pub mod security_headers;

pub use dns_rebinding::{AllowedOrigins, DnsRebindingLayer, DnsRebindingService};
pub use security_headers::{SecurityHeadersLayer, SecurityHeadersService};

use crate::shared::http_constants::{MCP_METHOD, MCP_NAME, MCP_PROTOCOL_VERSION, MCP_SESSION_ID};
use http::Method;
use std::time::Duration;
use tower_http::cors::CorsLayer;

/// Build the standard MCP CORS layer for the given allowed origins.
///
/// Single source of truth for the CORS configuration used by both
/// [`StreamableHttpServer::start()`] and [`pmcp::axum::router()`].
pub(crate) fn build_mcp_cors_layer(allowed: &AllowedOrigins) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(allowed.to_cors_allow_origin())
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            http::header::CONTENT_TYPE,
            http::header::ACCEPT,
            http::header::AUTHORIZATION,
            http::HeaderName::from_static(MCP_SESSION_ID),
            http::HeaderName::from_static(MCP_PROTOCOL_VERSION),
            http::HeaderName::from_static("last-event-id"),
            // MCP 2026-07-28 request headers. Without them a browser client's
            // preflight is refused and no v2 request ever reaches the server.
            http::HeaderName::from_static(MCP_METHOD),
            http::HeaderName::from_static(MCP_NAME),
        ])
        .expose_headers([
            http::HeaderName::from_static(MCP_SESSION_ID),
            http::HeaderName::from_static(MCP_PROTOCOL_VERSION),
        ])
        .max_age(Duration::from_hours(24))
}

/// Shared test utilities for tower layer tests.
#[cfg(test)]
#[allow(clippy::redundant_pub_crate)]
pub(crate) mod test_util {
    use axum::body::Body;
    use http::{Request, Response, StatusCode};
    use std::convert::Infallible;
    use std::future::Future;
    use std::pin::Pin;
    use tower::Service;

    /// Pinned boxed future for service responses.
    type BoxFut = Pin<Box<dyn Future<Output = Result<Response<Body>, Infallible>> + Send>>;

    pub(crate) fn ok_service(
    ) -> impl Service<Request<Body>, Response = Response<Body>, Error = Infallible, Future = BoxFut>
           + Clone
           + Send
           + 'static {
        tower::service_fn(|_req: Request<Body>| {
            Box::pin(async {
                Ok::<_, Infallible>(
                    Response::builder()
                        .status(StatusCode::OK)
                        .body(Body::from("ok"))
                        .unwrap(),
                )
            }) as BoxFut
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::ok_service;
    use super::*;
    use axum::body::Body;
    use http::Request;
    use tower::{Layer, ServiceExt};

    #[tokio::test]
    async fn a_named_page_may_send_its_login() {
        let page = "https://app.example.com";
        let allowed = AllowedOrigins::explicit(vec![page.to_string()]);
        let preflight = Request::builder()
            .method(Method::OPTIONS)
            .uri("/")
            .header("origin", page)
            .header("access-control-request-method", "POST")
            .header(
                "access-control-request-headers",
                "authorization, content-type",
            )
            .body(Body::empty())
            .unwrap();
        let answer = build_mcp_cors_layer(&allowed)
            .layer(ok_service())
            .oneshot(preflight)
            .await
            .unwrap();
        let named = answer.headers()["access-control-allow-headers"]
            .to_str()
            .unwrap();
        assert!(named.split(',').any(|h| h == "authorization"), "{named}");
    }
}

#[cfg(test)]
mod cors_tests {
    use super::*;
    use axum::body::Body;
    use http::{header, Request};
    use tower::{Layer, ServiceExt};

    /// The value of `Access-Control-Allow-Headers` for a preflight that asks
    /// for `requested`, lowercased.
    async fn allowed_for(requested: &str) -> String {
        let service = build_mcp_cors_layer(&AllowedOrigins::any()).layer(test_util::ok_service());
        let preflight = Request::builder()
            .method(Method::OPTIONS)
            .uri("/")
            .header(header::ORIGIN, "https://example.invalid")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, requested)
            .body(Body::empty())
            .unwrap();
        let response = service.oneshot(preflight).await.unwrap();
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
    }

    /// A browser sends a preflight before any request that carries a
    /// non-safelisted header. MCP `2026-07-28` puts `Mcp-Method` on EVERY
    /// request and `Mcp-Name` on the name-bearing ones, so a CORS answer that
    /// omits them blocks every browser v2 client before the server sees a
    /// request.
    #[tokio::test]
    async fn preflight_allows_the_2026_07_28_request_headers() {
        let allowed = allowed_for("content-type, mcp-protocol-version, mcp-method, mcp-name").await;
        let names: Vec<&str> = allowed.split(',').map(str::trim).collect();
        for wanted in ["mcp-protocol-version", "mcp-method", "mcp-name"] {
            assert!(names.contains(&wanted), "{wanted} not allowed: {allowed}");
        }
    }

    /// The v1 headers stay allowed: the list grew, nothing was replaced.
    #[tokio::test]
    async fn preflight_still_allows_the_v1_request_headers() {
        let allowed = allowed_for("content-type, accept, mcp-session-id, last-event-id").await;
        let names: Vec<&str> = allowed.split(',').map(str::trim).collect();
        for wanted in ["content-type", "accept", "mcp-session-id", "last-event-id"] {
            assert!(names.contains(&wanted), "{wanted} not allowed: {allowed}");
        }
    }
}
