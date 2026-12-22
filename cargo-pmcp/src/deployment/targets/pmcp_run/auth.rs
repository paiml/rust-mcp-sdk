//! pmcp.run discovery and the OAuth exchanges behind a login.
//!
//! These functions take the endpoint or client they talk to. Choosing and
//! storing them is [`super::session`]'s job.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use oauth2::{
    basic::{
        BasicErrorResponse, BasicRevocationErrorResponse, BasicTokenIntrospectionResponse,
        BasicTokenType,
    },
    AuthUrl, AuthorizationCode, Client, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl,
    RefreshToken, Scope, StandardRevocableToken, StandardTokenResponse, TokenResponse, TokenUrl,
};
use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::time::Duration;

// Custom token fields to capture Cognito's id_token
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CognitoTokenFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
}

impl oauth2::ExtraTokenFields for CognitoTokenFields {}

type CognitoTokenResponse = StandardTokenResponse<CognitoTokenFields, BasicTokenType>;

// Custom OAuth2 client with Cognito token fields
// This is like BasicClient but with custom token response type
type CognitoClient<
    HasAuthUrl = oauth2::EndpointNotSet,
    HasDeviceAuthUrl = oauth2::EndpointNotSet,
    HasIntrospectionUrl = oauth2::EndpointNotSet,
    HasRevocationUrl = oauth2::EndpointNotSet,
    HasTokenUrl = oauth2::EndpointNotSet,
> = Client<
    BasicErrorResponse,
    CognitoTokenResponse,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    BasicRevocationErrorResponse,
    HasAuthUrl,
    HasDeviceAuthUrl,
    HasIntrospectionUrl,
    HasRevocationUrl,
    HasTokenUrl,
>;

// OAuth callback port for local server
const CALLBACK_PORT: u16 = 8787;

/// Budget for one token exchange. A renewal holds the login lock, so it must end.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);

/// pmcp.run service configuration discovered from well-known endpoint
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PmcpRunConfig {
    /// OAuth client ID for authentication
    pub cognito_client_id: String,
    /// Cognito domain for OAuth flows (may include https:// prefix)
    pub cognito_domain: String,
    /// GraphQL API URL
    #[serde(default)]
    pub graphql_url: Option<String>,
    /// MCP endpoint base URL (CLI appends /{serverId}/mcp)
    #[serde(default)]
    pub mcp_url: Option<String>,
    /// API type (must be "graphql" — CLI fails on unknown types)
    #[serde(default)]
    pub api_type: Option<String>,
    /// Config version for compatibility checking
    #[serde(default)]
    pub version: Option<String>,
}

/// Read `{api_url}/.well-known/pmcp-config`, retrying one transient failure.
///
/// # Errors
///
/// When the endpoint does not answer with a supported configuration.
pub(super) async fn fetch_config(api_url: &str) -> Result<PmcpRunConfig> {
    let url = format!("{api_url}/.well-known/pmcp-config");
    let client = reqwest::Client::new();
    let get = || client.get(&url).timeout(Duration::from_secs(10)).send();

    let mut response = get().await;
    let transient = |r: &Result<reqwest::Response, reqwest::Error>| match r {
        Ok(response) => response.status().is_server_error(),
        Err(_) => true,
    };
    if transient(&response) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        response = get().await;
    }

    let response = response.with_context(|| format!("No answer from {url}"))?;
    if !response.status().is_success() {
        bail!("{url} returned status {}", response.status());
    }
    let config: PmcpRunConfig = response
        .json()
        .await
        .with_context(|| format!("{url} did not return a pmcp.run configuration"))?;
    validate_api_type(config.api_type.as_deref())?;
    Ok(config)
}

/// Enforce that the discovered config advertises a supported api_type.
fn validate_api_type(api_type: Option<&str>) -> Result<()> {
    if let Some(api_type) = api_type {
        if api_type != "graphql" {
            bail!(
                "Unsupported API type: \"{}\". This version of cargo-pmcp only supports \"graphql\".\n\
                 💡 Update cargo-pmcp: cargo install cargo-pmcp",
                api_type
            );
        }
    }
    Ok(())
}

/// Tokens issued by a deployment's OAuth server.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    pub expires_at: DateTime<Utc>,
}

impl Tokens {
    pub(super) fn expired(&self) -> bool {
        self.expires_at <= Utc::now()
    }

    /// `previous_refresh` is kept when the server does not issue a new one.
    fn from_response(response: &CognitoTokenResponse, previous_refresh: &str) -> Self {
        Self {
            access_token: response.access_token().secret().clone(),
            refresh_token: response
                .refresh_token()
                .map_or_else(|| previous_refresh.to_string(), |t| t.secret().clone()),
            id_token: response.extra_fields().id_token.clone().unwrap_or_default(),
            expires_at: Utc::now() + response.expires_in().unwrap_or(Duration::from_secs(3600)),
        }
    }
}

/// The public OAuth client a deployment advertises.
pub(super) struct OAuthClient {
    /// Client id.
    pub id: String,
    /// Base URL of the authorization server.
    base_url: String,
}

impl OAuthClient {
    pub(super) fn new(id: String, domain: &str) -> Self {
        let bare = bare_domain(domain);
        // Plain http only for a local mock server: tokens travel over this URL.
        let scheme = if domain.trim().starts_with("http://") && is_loopback(&bare) {
            "http"
        } else {
            "https"
        };
        Self {
            id,
            base_url: format!("{scheme}://{bare}"),
        }
    }

    fn token_url(&self) -> String {
        format!("{}/oauth2/token", self.base_url)
    }

    fn client(&self) -> Result<ReadyClient> {
        let auth_url = AuthUrl::new(format!("{}/oauth2/authorize", self.base_url))
            .context("Invalid auth URL")?;
        let token_url = TokenUrl::new(self.token_url()).context("Invalid token URL")?;
        Ok(Client::new(ClientId::new(self.id.clone()))
            .set_auth_uri(auth_url)
            .set_token_uri(token_url))
    }
}

/// A [`CognitoClient`] with both endpoints set.
type ReadyClient = CognitoClient<
    oauth2::EndpointSet,
    oauth2::EndpointNotSet,
    oauth2::EndpointNotSet,
    oauth2::EndpointNotSet,
    oauth2::EndpointSet,
>;

/// `domain` without scheme or trailing slash. Discovery may return either form.
pub(super) fn bare_domain(domain: &str) -> String {
    let domain = domain.trim();
    domain
        .strip_prefix("https://")
        .or_else(|| domain.strip_prefix("http://"))
        .unwrap_or(domain)
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn is_loopback(bare: &str) -> bool {
    match url::Url::parse(&format!("http://{bare}")) {
        Ok(url) => match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(name)) => name == "localhost",
            None => false,
        },
        Err(_) => false,
    }
}

/// HTTP client for token exchanges. The oauth2 crate needs its own reqwest type.
fn token_http_client() -> Result<oauth2::reqwest::Client> {
    oauth2::reqwest::Client::builder()
        .timeout(TOKEN_TIMEOUT)
        // A token endpoint has no reason to redirect, and following one would
        // hand the refresh token to another host.
        .redirect(oauth2::reqwest::redirect::Policy::none())
        .build()
        .context("Could not create the HTTP client")
}

/// The `access_token` of a client_credentials response.
#[derive(Deserialize)]
struct ClientCredentialsResponse {
    access_token: String,
}

/// Exchange CI client credentials for an access token.
///
/// Needs a Cognito app client with the client_credentials grant and a secret.
///
/// # Errors
///
/// When the token endpoint refuses the credentials.
pub(super) async fn client_credentials_token(
    client: &OAuthClient,
    client_id: &str,
    client_secret: &str,
) -> Result<String> {
    let url = client.token_url();
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("Could not create the HTTP client")?
        .post(&url)
        .basic_auth(client_id, Some(client_secret))
        .form(&[("grant_type", "client_credentials")])
        .timeout(TOKEN_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("No answer from {url}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        bail!(
            "{url} refused PMCP_CLIENT_ID and PMCP_CLIENT_SECRET with status {status}: {body}\n  \
             Check that they belong to this deployment and that the app client allows \
             the client_credentials grant"
        );
    }
    let token: ClientCredentialsResponse = response
        .json()
        .await
        .context("Failed to parse token response")?;
    Ok(token.access_token)
}

/// Exchange a refresh token for new tokens.
///
/// # Errors
///
/// When the token endpoint refuses it.
pub(super) async fn refresh(client: &OAuthClient, refresh_token: &str) -> Result<Tokens> {
    let response = client
        .client()?
        .exchange_refresh_token(&RefreshToken::new(refresh_token.to_string()))
        .request_async(&token_http_client()?)
        .await
        .map_err(|e| anyhow::anyhow!("Token renewal failed: {e}"))?;
    Ok(Tokens::from_response(&response, refresh_token))
}

/// Start local HTTP server to receive OAuth callback
fn start_callback_server() -> Result<String> {
    let (tx, rx) = mpsc::channel();

    println!(
        "🌐 Starting local callback server on http://localhost:{}...",
        CALLBACK_PORT
    );

    std::thread::spawn(move || run_callback_server_loop(&tx));

    rx.recv_timeout(Duration::from_secs(300))
        .context("Authentication timed out (5 minutes)")
}

/// Main loop of the OAuth callback HTTP server: accept one matching request,
/// send success/failure HTML, and forward the decoded code through `tx`.
fn run_callback_server_loop(tx: &mpsc::Sender<String>) {
    let server = tiny_http::Server::http(format!("127.0.0.1:{}", CALLBACK_PORT)).unwrap();

    for request in server.incoming_requests() {
        let code_value = extract_code_from_url(request.url());

        if let Some(code) = code_value {
            respond_callback_success(request);
            let decoded = urlencoding::decode(&code).unwrap();
            tx.send(decoded.to_string()).unwrap();
            return;
        }

        respond_callback_failure(request);
    }
}

/// Parse a callback URL's query string and return the first `code` value.
fn extract_code_from_url(url: &str) -> Option<String> {
    let query = url.split('?').nth(1)?;
    for param in query.split('&') {
        if let Some((key, value)) = param.split_once('=') {
            if key == "code" {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Send the success HTML response for the callback.
fn respond_callback_success(request: tiny_http::Request) {
    let response = tiny_http::Response::from_string(
        "<html><body><h1>✅ Authentication Successful!</h1>\
        <p>You can close this window and return to your terminal.</p>\
        </body></html>",
    )
    .with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/html"[..]).unwrap());
    let _ = request.respond(response);
}

/// Send the failure HTML response for the callback.
fn respond_callback_failure(request: tiny_http::Request) {
    let response = tiny_http::Response::from_string(
        "<html><body><h1>❌ Authentication Failed</h1>\
        <p>No code received. Please try again.</p>\
        </body></html>",
    );
    let _ = request.respond(response);
}

/// Log in through the browser with PKCE.
///
/// # Errors
///
/// When no code arrives within five minutes, or the exchange fails.
pub(super) async fn browser_login(oauth: &OAuthClient) -> Result<Tokens> {
    let client = oauth.client()?;
    let redirect_url = RedirectUrl::new(format!("http://localhost:{CALLBACK_PORT}"))
        .context("Invalid redirect URL")?;
    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
    let (auth_url, _csrf_token) = client
        .authorize_url(CsrfToken::new_random)
        .add_scope(Scope::new("openid".to_string()))
        .add_scope(Scope::new("email".to_string()))
        .add_scope(Scope::new("profile".to_string()))
        .set_pkce_challenge(pkce_challenge)
        .set_redirect_uri(std::borrow::Cow::Borrowed(&redirect_url))
        .url();

    let code = tokio::task::spawn_blocking(start_callback_server);
    println!("📱 Opening browser. If it does not open, visit:");
    println!("   {auth_url}");
    if let Err(e) = open::that(auth_url.as_str()) {
        println!("⚠️  Could not open browser automatically: {e}");
    }
    println!("⏳ Waiting for authentication callback...");
    let code = code.await??;

    let response = client
        .exchange_code(AuthorizationCode::new(code))
        .set_pkce_verifier(pkce_verifier)
        .set_redirect_uri(std::borrow::Cow::Borrowed(&redirect_url))
        .request_async(&token_http_client()?)
        .await
        .map_err(|e| anyhow::anyhow!("Could not exchange the authorization code: {e:?}"))?;
    Ok(Tokens::from_response(&response, ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_only_for_loopback() {
        let base = |domain: &str| OAuthClient::new("id".into(), domain).base_url;
        assert_eq!(base("auth.example.com"), "https://auth.example.com");
        assert_eq!(
            base("https://auth.example.com/"),
            "https://auth.example.com"
        );
        assert_eq!(base("http://auth.example.com"), "https://auth.example.com");
        assert_eq!(
            base("http://localhost.example.com"),
            "https://localhost.example.com"
        );
        assert_eq!(base("http://127.0.0.1:9000"), "http://127.0.0.1:9000");
        assert_eq!(base("http://localhost:9000/"), "http://localhost:9000");
    }

    #[test]
    fn only_graphql_deployments_are_supported() {
        assert!(validate_api_type(None).is_ok());
        assert!(validate_api_type(Some("graphql")).is_ok());
        assert!(validate_api_type(Some("rest")).is_err());
    }
}
