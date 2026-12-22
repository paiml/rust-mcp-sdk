//! One pmcp.run deployment, and an authenticated session on it.
//!
//! [`Deployment`] is built from the target the CLI resolved. It is the only way
//! to get a [`Session`], and every pmcp.run request takes a session, so no
//! request can be made without a chosen deployment.
//!
//! Local state is one file per deployment, named by
//! [`endpoint_key`](super::endpoint_key::endpoint_key):
//!
//! - `~/.pmcp/sessions/<key>.toml`: the login, readable by the owner only.
//! - `~/.pmcp/discovery/<key>.json`: the discovery answer, kept for an hour.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::auth::{self, OAuthClient, PmcpRunConfig, Tokens};
use super::endpoint_key::{check_transport, endpoint_key, normalize_api_url, same_endpoint};

/// How long a discovery answer is reused.
const DISCOVERY_LIFETIME: Duration = Duration::hours(1);

/// A pmcp.run deployment the user selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deployment {
    /// Target name; `None` when no target is defined.
    target_name: Option<String>,
    /// Normalised base URL.
    api_url: String,
}

/// A login stored on disk.
#[derive(Serialize, Deserialize)]
struct StoredSession {
    /// Deployment the tokens were issued for.
    api_url: String,
    /// OAuth client the tokens were issued to.
    client_id: String,
    #[serde(flatten)]
    tokens: Tokens,
}

/// A discovery answer stored on disk.
#[derive(Serialize, Deserialize)]
struct CachedDiscovery {
    config: PmcpRunConfig,
    cached_at: DateTime<Utc>,
    source_api_url: String,
}

/// Whether a deployment has a stored login.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    /// Usable now, or renewable without a browser.
    LoggedIn,
    /// Stored, expired and not renewable.
    Expired,
    /// Nothing stored.
    None,
}

impl std::fmt::Display for LoginState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::LoggedIn => "logged in",
            Self::Expired => "login expired",
            Self::None => "no login",
        })
    }
}

/// Environment values that replace parts of discovery when no target is
/// selected, and must agree with it when one is.
struct Overrides {
    graphql_url: Option<String>,
    client_id: Option<String>,
    domain: Option<String>,
}

const GRAPHQL_URL_VAR: &str = "PMCP_RUN_GRAPHQL_URL";
const CLIENT_ID_VAR: &str = "PMCP_RUN_COGNITO_CLIENT_ID";
const DOMAIN_VAR: &str = "PMCP_RUN_COGNITO_DOMAIN";

impl Overrides {
    fn from_env() -> Self {
        Self {
            graphql_url: nonempty_env(GRAPHQL_URL_VAR),
            client_id: nonempty_env(CLIENT_ID_VAR),
            domain: nonempty_env(DOMAIN_VAR),
        }
    }
}

fn nonempty_env(key: &str) -> Option<String> {
    let value = std::env::var(key).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

impl Deployment {
    /// The deployment at `api_url`, selected as `target_name`.
    ///
    /// # Errors
    ///
    /// When `api_url` is not a usable URL.
    pub fn new(target_name: Option<String>, api_url: &str) -> Result<Self> {
        Ok(Self {
            target_name,
            api_url: normalize_api_url(api_url)?,
        })
    }

    /// Whether this is the public pmcp.run service.
    pub fn is_public(&self) -> bool {
        same_endpoint(&self.api_url, "https://api.pmcp.run")
    }

    /// `target 'dev' (https://…)`, or the bare URL when no target is defined.
    pub fn describe(&self) -> String {
        match &self.target_name {
            Some(name) => format!("target '{name}' ({})", self.api_url),
            None => self.api_url.clone(),
        }
    }

    /// `subcommand` spelled so that it selects this deployment again.
    pub fn command(&self, subcommand: &str) -> String {
        match &self.target_name {
            Some(name) => format!("cargo pmcp {subcommand} --target {name}"),
            None => format!("cargo pmcp {subcommand}"),
        }
    }

    /// Authenticate and return a session for GraphQL requests.
    ///
    /// CI credentials (`PMCP_CLIENT_ID` with `PMCP_CLIENT_SECRET`, or
    /// `PMCP_ACCESS_TOKEN`) are used when present and never stored. Otherwise
    /// the stored login is used, renewed when it has expired.
    ///
    /// # Errors
    ///
    /// When discovery fails, or there is no usable login.
    pub async fn session(&self) -> Result<Session> {
        // Before the token: with a selected target this also refuses variables
        // that disagree with it, so no credential is sent anywhere first.
        let graphql_url = self.graphql_url().await?;
        let access_token = self.access_token().await?;
        Ok(Session {
            deployment: self.clone(),
            graphql_url: Mutex::new(graphql_url),
            access_token,
        })
    }

    async fn access_token(&self) -> Result<String> {
        let ci_client = (
            nonempty_env("PMCP_CLIENT_ID"),
            nonempty_env("PMCP_CLIENT_SECRET"),
        );
        if let (Some(id), Some(secret)) = ci_client {
            let client = self.oauth_client().await?;
            return auth::client_credentials_token(&client, &id, &secret).await;
        }
        if let Some(token) = nonempty_env("PMCP_ACCESS_TOKEN") {
            return Ok(token);
        }
        self.stored_token().await
    }

    /// The stored access token, renewed under the lock when it has expired.
    async fn stored_token(&self) -> Result<String> {
        let client = self.oauth_client().await?;
        if let Some(tokens) = self.load_tokens(&client)? {
            if !tokens.expired() {
                return Ok(tokens.access_token);
            }
        }
        let _lock = self.lock().await?;
        // Another command may have renewed or removed it while this one waited.
        let Some(tokens) = self.load_tokens(&client)? else {
            bail!(self.login_hint("Not logged in to"));
        };
        if !tokens.expired() {
            return Ok(tokens.access_token);
        }
        if tokens.refresh_token.is_empty() {
            bail!(self.login_hint("The login has expired for"));
        }
        eprintln!("Renewing the login for {}", self.describe());
        let renewed = auth::refresh(&client, &tokens.refresh_token)
            .await
            .with_context(|| self.login_hint("Could not renew the login for"))?;
        self.save_tokens(&client, &renewed)?;
        Ok(renewed.access_token)
    }

    fn login_hint(&self, problem: &str) -> String {
        format!(
            "{problem} {}.\n  Log in with: {}\n  \
             In CI, set PMCP_CLIENT_ID and PMCP_CLIENT_SECRET instead",
            self.describe(),
            self.command("deploy login")
        )
    }

    /// Log in through the browser and store the login for this deployment.
    ///
    /// # Errors
    ///
    /// When discovery, the browser flow or writing the login fails.
    pub async fn login(&self) -> Result<()> {
        println!("🔐 Logging in to {}", self.describe());
        let client = self.oauth_client().await?;
        let tokens = auth::browser_login(&client).await?;
        let _lock = self.lock().await?;
        self.save_tokens(&client, &tokens)?;
        println!();
        println!("✅ Logged in to {}", self.describe());
        println!(
            "   Access token expires: {}",
            tokens.expires_at.to_rfc3339()
        );
        println!("   Logins for other targets are unchanged");
        Ok(())
    }

    /// Remove the stored login for this deployment only.
    ///
    /// # Errors
    ///
    /// When the file exists and cannot be removed.
    pub async fn logout(&self) -> Result<()> {
        let _lock = self.lock().await?;
        let path = self.session_path()?;
        match std::fs::remove_file(&path) {
            Ok(()) => println!("✅ Logged out of {}", self.describe()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("ℹ️  Not logged in to {}", self.describe());
            },
            Err(e) => {
                return Err(e).with_context(|| format!("Could not remove {}", path.display()))
            },
        }
        Ok(())
    }

    /// Whether a login is stored for this deployment. Makes no request.
    pub fn login_state(&self) -> LoginState {
        let other_client = |s: &StoredSession| {
            self.cached_discovery()
                .is_some_and(|c| self.target_name.is_some() && c.cognito_client_id != s.client_id)
        };
        match self.read_session().filter(|s| !other_client(s)) {
            Some(s) if !s.tokens.expired() || !s.tokens.refresh_token.is_empty() => {
                LoginState::LoggedIn
            },
            Some(_) => LoginState::Expired,
            None => LoginState::None,
        }
    }

    async fn graphql_url(&self) -> Result<String> {
        if self.target_name.is_none() {
            if let Some(url) = Overrides::from_env().graphql_url {
                check_transport(&url)?;
                return Ok(url);
            }
        }
        self.advertised_graphql_url(self.discover().await?)
    }

    fn advertised_graphql_url(&self, config: PmcpRunConfig) -> Result<String> {
        let url = config
            .graphql_url
            .filter(|url| !url.trim().is_empty())
            .with_context(|| format!("{} does not advertise a GraphQL URL", self.describe()))?;
        check_transport(&url)?;
        Ok(url)
    }

    /// Discover again, ignoring the cache. `None` when the URL is pinned by the
    /// environment or discovery gives no answer.
    async fn rediscover_graphql_url(&self) -> Option<String> {
        if self.target_name.is_none() && Overrides::from_env().graphql_url.is_some() {
            return None;
        }
        let config = self.fetch_discovery().await.ok()?;
        self.check_overrides(&config).ok()?;
        self.advertised_graphql_url(config).ok()
    }

    async fn oauth_client(&self) -> Result<OAuthClient> {
        let overrides = Overrides::from_env();
        let (client_id, domain) = match (overrides.client_id, overrides.domain) {
            (Some(id), Some(domain)) if self.target_name.is_none() => (id, domain),
            (id, domain) => {
                let config = self.discover().await?;
                (
                    id.unwrap_or(config.cognito_client_id),
                    domain.unwrap_or(config.cognito_domain),
                )
            },
        };
        Ok(OAuthClient::new(client_id, &domain))
    }

    /// This deployment's configuration, from the cache or its discovery
    /// endpoint. With a target selected, refuses variables that disagree.
    async fn discover(&self) -> Result<PmcpRunConfig> {
        let config = match self.cached_discovery() {
            Some(config) => config,
            None => self.fetch_discovery().await.with_context(|| {
                format!("Could not read the configuration of {}", self.describe())
            })?,
        };
        self.check_overrides(&config)?;
        Ok(config)
    }

    fn check_overrides(&self, config: &PmcpRunConfig) -> Result<()> {
        if self.target_name.is_none() {
            return Ok(());
        }
        let overrides = Overrides::from_env();
        let refuse = |key: &str, value: &str, actual: &str| {
            bail!(
                "{key} is {value}, but {} uses {actual}. Drop {key} for this command",
                self.describe()
            )
        };
        if let Some(value) = &overrides.graphql_url {
            let actual = config.graphql_url.as_deref().unwrap_or("no GraphQL URL");
            if !same_endpoint(value, actual) {
                return refuse(GRAPHQL_URL_VAR, value, actual);
            }
        }
        if let Some(value) = &overrides.client_id {
            if *value != config.cognito_client_id {
                return refuse(CLIENT_ID_VAR, value, &config.cognito_client_id);
            }
        }
        if let Some(value) = &overrides.domain {
            if auth::bare_domain(value) != auth::bare_domain(&config.cognito_domain) {
                return refuse(DOMAIN_VAR, value, &config.cognito_domain);
            }
        }
        Ok(())
    }

    async fn fetch_discovery(&self) -> Result<PmcpRunConfig> {
        let config = auth::fetch_config(&self.api_url).await?;
        let cached = CachedDiscovery {
            config: config.clone(),
            cached_at: Utc::now(),
            source_api_url: self.api_url.clone(),
        };
        let stored = self.discovery_path().and_then(|path| {
            write_private(&path, serde_json::to_string_pretty(&cached)?.as_bytes())
        });
        if let Err(e) = stored {
            eprintln!("warning: could not cache the discovery answer: {e:#}");
        }
        Ok(config)
    }

    fn cached_discovery(&self) -> Option<PmcpRunConfig> {
        let content = std::fs::read_to_string(self.discovery_path().ok()?).ok()?;
        let cached: CachedDiscovery = serde_json::from_str(&content).ok()?;
        let age = Utc::now().signed_duration_since(cached.cached_at);
        let fresh = age >= Duration::zero() && age < DISCOVERY_LIFETIME;
        (fresh && same_endpoint(&cached.source_api_url, &self.api_url)).then_some(cached.config)
    }

    /// The stored tokens, unless they belong to another OAuth client.
    fn load_tokens(&self, client: &OAuthClient) -> Result<Option<Tokens>> {
        let path = self.session_path()?;
        if path.exists() && self.read_session().is_none() {
            eprintln!("warning: ignoring unreadable login {}", path.display());
        }
        Ok(self
            .read_session()
            .filter(|s| s.client_id == client.id)
            .map(|s| s.tokens))
    }

    fn read_session(&self) -> Option<StoredSession> {
        let content = std::fs::read_to_string(self.session_path().ok()?).ok()?;
        let stored: StoredSession = toml::from_str(&content).ok()?;
        same_endpoint(&stored.api_url, &self.api_url).then_some(stored)
    }

    fn save_tokens(&self, client: &OAuthClient, tokens: &Tokens) -> Result<()> {
        let stored = StoredSession {
            api_url: self.api_url.clone(),
            client_id: client.id.clone(),
            tokens: tokens.clone(),
        };
        write_private(&self.session_path()?, toml::to_string(&stored)?.as_bytes())
    }

    fn session_path(&self) -> Result<PathBuf> {
        self.state_path("sessions", &format!("{}toml", self.client_suffix()))
    }

    /// Without a target, `PMCP_RUN_COGNITO_CLIENT_ID` can switch the OAuth
    /// client. Its login gets a file of its own, or it would replace the
    /// regular one.
    fn client_suffix(&self) -> String {
        match Overrides::from_env().client_id {
            Some(id) if self.target_name.is_none() => format!("{}.", endpoint_key(&id)),
            _ => String::new(),
        }
    }

    fn discovery_path(&self) -> Result<PathBuf> {
        self.state_path("discovery", "json")
    }

    fn state_path(&self, dir: &str, extension: &str) -> Result<PathBuf> {
        let home = dirs::home_dir().context("Could not determine home directory")?;
        let file = format!("{}.{extension}", endpoint_key(&self.api_url));
        Ok(home.join(".pmcp").join(dir).join(file))
    }

    /// Take this deployment's login lock, waiting for other commands. Released
    /// when the returned file is dropped.
    async fn lock(&self) -> Result<File> {
        let path = self.state_path("sessions", "lock")?;
        tokio::task::spawn_blocking(move || {
            create_private_dir(&path)?;
            let file = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
                .with_context(|| format!("Could not open {}", path.display()))?;
            file.lock()
                .with_context(|| format!("Could not lock {}", path.display()))?;
            Ok(file)
        })
        .await?
    }
}

/// Create `path`'s parent directory, accessible by the owner only.
fn create_private_dir(path: &Path) -> Result<&Path> {
    let dir = path
        .parent()
        .context("state file has no parent directory")?;
    std::fs::create_dir_all(dir).with_context(|| format!("Could not create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Replace `path` atomically with an owner-only file.
fn write_private(path: &Path, content: &[u8]) -> Result<()> {
    let dir = create_private_dir(path)?;
    // `tempfile` creates the file with mode 0600 on Unix.
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(path)
        .with_context(|| format!("Could not write {}", path.display()))?;
    Ok(())
}

/// An authenticated connection to one deployment.
pub struct Session {
    deployment: Deployment,
    /// Behind a lock because a stale endpoint is replaced once discovered.
    graphql_url: Mutex<String>,
    access_token: String,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("deployment", &self.deployment)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// The command line that runs `subcommand` against this deployment again.
    pub fn command(&self, subcommand: &str) -> String {
        self.deployment.command(subcommand)
    }

    /// The deployment's base URL.
    pub fn api_url(&self) -> &str {
        &self.deployment.api_url
    }

    /// Where GraphQL requests go.
    pub fn graphql_url(&self) -> String {
        self.graphql_url
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The raw `Authorization` header value.
    pub fn access_token(&self) -> &str {
        &self.access_token
    }

    /// Ask discovery again and keep the answer when it differs from the current
    /// endpoint. Returns the new endpoint.
    pub async fn refresh_graphql_url(&self) -> Option<String> {
        let fresh = self.deployment.rediscover_graphql_url().await?;
        let mut current = self
            .graphql_url
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *current == fresh {
            return None;
        }
        current.clone_from(&fresh);
        Some(fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial]
    fn an_overridden_client_keeps_the_regular_login() {
        let _sb = Sandbox::new();
        let regular = deployment(None, "https://api.pmcp.run");
        regular
            .save_tokens(&client("client-1"), &tokens("regular", 3600))
            .unwrap();
        std::env::set_var(CLIENT_ID_VAR, "client-2");
        assert_eq!(regular.login_state(), LoginState::None);
        regular
            .save_tokens(&client("client-2"), &tokens("other", 3600))
            .unwrap();
        std::env::remove_var(CLIENT_ID_VAR);
        let stored = regular.load_tokens(&client("client-1")).unwrap().unwrap();
        assert_eq!(stored.access_token, "regular");
    }

    use crate::commands::configure::test_env::Sandbox;
    use serial_test::serial;

    const DEV: &str = "https://dev.example.com";

    fn deployment(name: Option<&str>, url: &str) -> Deployment {
        Deployment::new(name.map(str::to_string), url).unwrap()
    }

    fn tokens(access: &str, expires_in: i64) -> Tokens {
        Tokens {
            access_token: access.into(),
            refresh_token: String::new(),
            id_token: String::new(),
            expires_at: Utc::now() + Duration::seconds(expires_in),
        }
    }

    fn config() -> PmcpRunConfig {
        PmcpRunConfig {
            cognito_client_id: "client-1".into(),
            cognito_domain: "https://auth.example.com".into(),
            graphql_url: Some("https://graphql.example.com/graphql".into()),
            mcp_url: None,
            api_type: None,
            version: None,
        }
    }

    fn client(id: &str) -> OAuthClient {
        OAuthClient::new(id.into(), "auth.example.com")
    }

    #[test]
    #[serial]
    fn names_for_one_deployment_share_a_login_and_others_do_not() {
        let _sb = Sandbox::new();
        let c = client("client-1");
        deployment(Some("dev"), DEV)
            .save_tokens(&c, &tokens("t", 60))
            .unwrap();
        let load = |d: Deployment| d.load_tokens(&c).unwrap().map(|t| t.access_token);
        let alias = deployment(Some("staging"), "HTTPS://dev.example.com/");
        assert_eq!(load(alias).as_deref(), Some("t"));
        assert_eq!(load(deployment(Some("dev"), "https://p.example.com")), None);
    }

    #[test]
    #[serial]
    fn a_login_for_another_oauth_client_is_absent() {
        let _sb = Sandbox::new();
        let dev = deployment(Some("dev"), DEV);
        dev.save_tokens(&client("client-1"), &tokens("t", 60))
            .unwrap();
        assert!(dev.load_tokens(&client("client-2")).unwrap().is_none());
    }

    #[test]
    #[serial]
    fn login_state_reflects_the_stored_file() {
        let _sb = Sandbox::new();
        let dev = deployment(Some("dev"), DEV);
        assert_eq!(dev.login_state(), LoginState::None);
        let c = client("client-1");
        dev.save_tokens(&c, &tokens("t", 60)).unwrap();
        assert_eq!(dev.login_state(), LoginState::LoggedIn);
        dev.save_tokens(&c, &tokens("t", -60)).unwrap();
        assert_eq!(dev.login_state(), LoginState::Expired);
        let mut renewable = tokens("t", -60);
        renewable.refresh_token = "r".into();
        dev.save_tokens(&c, &renewable).unwrap();
        assert_eq!(dev.login_state(), LoginState::LoggedIn);
    }

    #[test]
    #[serial]
    fn discovery_is_reused_for_an_hour_and_only_for_its_deployment() {
        let _sb = Sandbox::new();
        let dev = deployment(Some("dev"), DEV);
        let store = |age: Duration, source: &str| {
            let cached = CachedDiscovery {
                config: config(),
                cached_at: Utc::now() - age,
                source_api_url: source.into(),
            };
            let body = serde_json::to_vec(&cached).unwrap();
            write_private(&dev.discovery_path().unwrap(), &body).unwrap();
        };
        store(Duration::minutes(59), DEV);
        assert!(dev.cached_discovery().is_some());
        store(Duration::minutes(61), DEV);
        assert!(dev.cached_discovery().is_none());
        store(Duration::minutes(-5), DEV);
        assert!(
            dev.cached_discovery().is_none(),
            "a future date is not fresh"
        );
        store(Duration::minutes(1), "https://other.example.com");
        assert!(dev.cached_discovery().is_none());
    }

    #[test]
    #[serial]
    fn a_selected_target_refuses_disagreeing_overrides() {
        let _sb = Sandbox::new();
        let dev = deployment(Some("dev"), DEV);
        let none = deployment(None, DEV);
        for (key, same, other) in [
            (
                GRAPHQL_URL_VAR,
                "https://graphql.example.com/graphql/",
                "https://x.example.com/graphql",
            ),
            (CLIENT_ID_VAR, "client-1", "client-2"),
            (DOMAIN_VAR, "auth.example.com", "auth.x.example.com"),
        ] {
            std::env::set_var(key, same);
            assert!(dev.check_overrides(&config()).is_ok(), "{key} agrees");
            std::env::set_var(key, other);
            let err = dev.check_overrides(&config()).unwrap_err().to_string();
            for text in [key, other, "'dev'"] {
                assert!(err.contains(text), "missing {text} in: {err}");
            }
            assert!(none.check_overrides(&config()).is_ok());
            std::env::remove_var(key);
        }
    }

    #[tokio::test]
    #[serial]
    async fn without_a_target_the_overrides_replace_discovery() {
        let _sb = Sandbox::new();
        std::env::set_var(GRAPHQL_URL_VAR, "https://pinned.example.com/graphql");
        std::env::set_var("PMCP_ACCESS_TOKEN", "tok");
        // An unroutable deployment: any discovery request would fail.
        let session = deployment(None, "http://127.0.0.1:1")
            .session()
            .await
            .unwrap();
        assert_eq!(session.graphql_url(), "https://pinned.example.com/graphql");
        assert_eq!(session.access_token(), "tok");
        assert!(session.refresh_graphql_url().await.is_none());
        assert!(!format!("{session:?}").contains("tok"));
    }
}
