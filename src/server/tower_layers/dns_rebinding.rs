//! DNS rebinding protection layer for MCP servers.
//!
//! Validates `Host` and `Origin` request headers against an allowlist derived
//! from the server's bind address. Rejects requests with disallowed headers
//! with HTTP 403, protecting against DNS rebinding attacks (CVE-2025-66414).

use axum::body::Body;
use http::{header, HeaderValue, Request, Response, StatusCode};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use tower::Layer;
use tower::Service;
use tower_http::cors::AllowOrigin;
use tracing::warn;

pub use crate::server::allowed_origins::AllowedOrigins;

impl AllowedOrigins {
    /// Convert to a `tower_http` CORS `AllowOrigin` for use with `CorsLayer`.
    ///
    /// For [`AllowedOrigins::any()`], returns `AllowOrigin::any()` (wildcard `*`).
    /// Otherwise, uses a predicate that judges an `Origin` as
    /// [`DnsRebindingLayer`] does.
    pub fn to_cors_allow_origin(&self) -> AllowOrigin {
        if self.is_any() {
            return AllowOrigin::any();
        }
        let this = self.clone();
        AllowOrigin::predicate(move |origin: &HeaderValue, parts: &http::request::Parts| {
            this.lets_in_on(origin, &parts.headers)
        })
    }
}

/// Tower Layer that validates Host and Origin headers for DNS rebinding protection.
///
/// Wraps an inner service, rejecting requests whose `Host` header is not in
/// the allowed set with HTTP 403. If an `Origin` header is present and not
/// allowed, also returns 403. Missing `Origin` is permitted (non-browser clients
/// like curl do not send it).
#[derive(Debug, Clone)]
pub struct DnsRebindingLayer {
    allowed_origins: AllowedOrigins,
}

impl DnsRebindingLayer {
    /// Create a new DNS rebinding protection layer.
    pub fn new(allowed_origins: AllowedOrigins) -> Self {
        Self { allowed_origins }
    }
}

impl<S> Layer<S> for DnsRebindingLayer {
    type Service = DnsRebindingService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        DnsRebindingService {
            inner,
            allowed_origins: self.allowed_origins.clone(),
        }
    }
}

/// Tower Service that performs DNS rebinding header validation.
///
/// Created by [`DnsRebindingLayer`]. Validates Host (always) and Origin
/// (when present) headers against the configured [`AllowedOrigins`].
#[derive(Clone)]
pub struct DnsRebindingService<S> {
    inner: S,
    allowed_origins: AllowedOrigins,
}

impl<S> std::fmt::Debug for DnsRebindingService<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsRebindingService")
            .field("allowed_origins", &self.allowed_origins)
            .finish_non_exhaustive()
    }
}

impl<S, ReqBody> Service<Request<ReqBody>> for DnsRebindingService<S>
where
    S: Service<Request<ReqBody>, Response = Response<Body>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Send,
    ReqBody: Send + 'static,
{
    type Response = Response<Body>;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<ReqBody>) -> Self::Future {
        // Check Host header.
        if !self.allowed_origins.is_allowed_host(req.headers()) {
            let host_val = self
                .allowed_origins
                .refused_host(req.headers())
                .map_or("<missing>", |v| v.to_str().unwrap_or("<non-ascii>"));
            warn!(
                host = %host_val,
                "DNS rebinding protection: rejected request with disallowed Host header"
            );
            return Box::pin(async {
                Ok(Response::builder()
                    .status(StatusCode::FORBIDDEN)
                    .header("content-type", "text/plain")
                    .body(Body::from(
                        "Forbidden: Host header not in allowed origins\n",
                    ))
                    .expect("static response"))
            });
        }

        // Check every Origin header (non-browser clients send none).
        let mut origins = req.headers().get_all(header::ORIGIN).iter();
        if let Some(origin) = origins.find(|o| !self.allowed_origins.lets_in_on(o, req.headers())) {
            let origin_val = origin.to_str().unwrap_or("<non-ascii>");
            warn!(
                origin = %origin_val,
                "DNS rebinding protection: rejected request with disallowed Origin header"
            );
            return Box::pin(async {
                Ok(Response::builder()
                    .status(StatusCode::FORBIDDEN)
                    .header("content-type", "text/plain")
                    .body(Body::from("Forbidden: Origin not in allowed origins\n"))
                    .expect("static response"))
            });
        }

        // Both checks passed -- forward to inner service.
        let mut inner = self.inner.clone();
        std::mem::swap(&mut inner, &mut self.inner);
        Box::pin(async move { inner.call(req).await })
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::ok_service;
    use super::*;
    use http::HeaderMap;
    use tower::ServiceExt;

    // -- AllowedOrigins unit tests --

    #[test]
    fn test_auto_detect_localhost() {
        let ao = AllowedOrigins::from_bind_addr("127.0.0.1:8080".parse().unwrap());
        assert!(ao.hostnames().contains("localhost"));
        assert!(ao.hostnames().contains("127.0.0.1"));
        assert!(ao.hostnames().contains("[::1]"));
    }

    #[test]
    fn test_auto_detect_unspecified() {
        let ao = AllowedOrigins::from_bind_addr("0.0.0.0:8080".parse().unwrap());
        assert!(ao.hostnames().contains("localhost"));
        assert!(ao.hostnames().contains("127.0.0.1"));
        assert!(ao.hostnames().contains("[::1]"));
    }

    #[test]
    fn test_auto_detect_public_ip() {
        let ao = AllowedOrigins::from_bind_addr("192.168.1.5:8080".parse().unwrap());
        assert!(ao.hostnames().contains("192.168.1.5"));
        assert!(!ao.hostnames().contains("localhost"));
        assert_eq!(ao.hostnames().len(), 1);
    }

    #[test]
    fn test_explicit_origins() {
        let ao = AllowedOrigins::explicit(vec!["https://myapp.com".to_string()]);
        assert!(ao.hostnames().contains("myapp.com"));
    }

    #[test]
    fn test_any_allows_all_hosts() {
        let ao = AllowedOrigins::any();
        assert!(ao.is_any());
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("evil.com"));
        assert!(ao.is_allowed_host(&headers));
    }

    #[test]
    fn test_any_allows_all_origins() {
        let ao = AllowedOrigins::any();
        let origin = HeaderValue::from_static("https://anything.example.com");
        assert!(ao.is_allowed_origin(&origin));
    }

    #[test]
    fn test_any_allows_missing_host() {
        let ao = AllowedOrigins::any();
        let headers = HeaderMap::new();
        assert!(ao.is_allowed_host(&headers));
    }

    #[test]
    fn test_localhost_is_not_any() {
        let ao = AllowedOrigins::localhost();
        assert!(!ao.is_any());
    }

    #[test]
    fn test_is_allowed_host_good() {
        let ao = AllowedOrigins::localhost();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost"));
        assert!(ao.is_allowed_host(&headers));
    }

    #[test]
    fn test_is_allowed_host_with_port() {
        let ao = AllowedOrigins::localhost();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:8080"));
        assert!(ao.is_allowed_host(&headers));
    }

    #[test]
    fn test_is_allowed_host_bad() {
        let ao = AllowedOrigins::localhost();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("evil.com"));
        assert!(!ao.is_allowed_host(&headers));
    }

    #[test]
    fn test_is_allowed_host_missing() {
        let ao = AllowedOrigins::localhost();
        let headers = HeaderMap::new();
        assert!(!ao.is_allowed_host(&headers));
    }

    #[test]
    fn test_is_allowed_origin_good() {
        let ao = AllowedOrigins::from_bind_addr("127.0.0.1:8080".parse().unwrap());
        let origin = HeaderValue::from_static("http://localhost:8080");
        assert!(ao.is_allowed_origin(&origin));
    }

    #[test]
    fn test_is_allowed_origin_bad() {
        let ao = AllowedOrigins::localhost();
        let origin = HeaderValue::from_static("http://evil.com");
        assert!(!ao.is_allowed_origin(&origin));
    }

    // -- DnsRebindingService integration tests --

    #[tokio::test]
    async fn test_reject_bad_host() {
        let layer = DnsRebindingLayer::new(AllowedOrigins::localhost());
        let svc = layer.layer(ok_service());

        let req = Request::builder()
            .header(header::HOST, "evil.com")
            .body(Body::empty())
            .unwrap();

        let resp = svc.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn test_accept_good_host_no_origin() {
        let layer = DnsRebindingLayer::new(AllowedOrigins::localhost());
        let svc = layer.layer(ok_service());

        let req = Request::builder()
            .header(header::HOST, "localhost")
            .body(Body::empty())
            .unwrap();

        let resp = svc.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_reject_bad_origin() {
        let ao = AllowedOrigins::from_bind_addr("127.0.0.1:8080".parse().unwrap());
        let layer = DnsRebindingLayer::new(ao);
        let svc = layer.layer(ok_service());

        let req = Request::builder()
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, "http://evil.com")
            .body(Body::empty())
            .unwrap();

        let resp = svc.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn test_accept_good_host_good_origin() {
        let ao = AllowedOrigins::from_bind_addr("127.0.0.1:8080".parse().unwrap());
        let layer = DnsRebindingLayer::new(ao);
        let svc = layer.layer(ok_service());

        let req = Request::builder()
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, "http://localhost:8080")
            .body(Body::empty())
            .unwrap();

        let resp = svc.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[test]
    fn test_to_cors_allow_origin() {
        let ao = AllowedOrigins::from_bind_addr("127.0.0.1:8080".parse().unwrap());
        // Verify it returns an AllowOrigin (type check -- the inner value is opaque).
        let _cors: AllowOrigin = ao.to_cors_allow_origin();
    }

    #[tokio::test]
    async fn test_any_passes_through_layer() {
        let layer = DnsRebindingLayer::new(AllowedOrigins::any());
        let svc = layer.layer(ok_service());

        // External host + external origin — would fail with localhost()
        let req = Request::builder()
            .header(header::HOST, "api.example.com")
            .header(header::ORIGIN, "https://myapp.example.com")
            .body(Body::empty())
            .unwrap();

        let resp = svc.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn every_origin_and_host_value_has_to_be_allowed() {
        let two_origins = Request::builder()
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, "http://localhost:8080")
            .header(header::ORIGIN, "https://app.example.com")
            .body(Body::empty())
            .unwrap();
        let two_hosts = Request::builder()
            .header(header::HOST, "localhost")
            .header(header::HOST, "app.example.com")
            .body(Body::empty())
            .unwrap();
        for req in [two_origins, two_hosts] {
            let svc = DnsRebindingLayer::new(AllowedOrigins::localhost()).layer(ok_service());
            let resp = svc.oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        }
    }

    #[tokio::test]
    async fn cors_names_only_an_origin_that_is_let_in() {
        let rule = AllowedOrigins::explicit(vec!["https://app.example.com".to_string()]);
        let cors = super::super::build_mcp_cors_layer(&rule);
        for (origin, named) in [
            ("https://app.example.com", true),
            ("https://app.example.com:8443", false),
            ("http://app.example.com", false),
        ] {
            let req = Request::builder()
                .method(http::Method::OPTIONS)
                .header(header::ORIGIN, origin)
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .body(Body::empty())
                .unwrap();
            let resp = cors.layer(ok_service()).oneshot(req).await.unwrap();
            let allowed = resp.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
            assert_eq!(allowed.is_some(), named, "{origin}");
        }
    }
}
