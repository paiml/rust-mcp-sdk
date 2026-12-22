//! Configuration for secret providers.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::error::{SecretError, SecretResult};

/// Which provider stores the secrets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SecretProviderKind {
    /// pmcp.run managed platform (enterprise)
    Pmcp,
    /// AWS Secrets Manager
    Aws,
    /// GCP Secret Manager (future)
    Gcp,
    /// Cloudflare Workers secrets (future)
    Cloudflare,
    /// Local filesystem (development)
    #[default]
    Local,
}

impl std::str::FromStr for SecretProviderKind {
    type Err = SecretError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "pmcp" | "pmcp-run" | "pmcp.run" => Ok(SecretProviderKind::Pmcp),
            "aws" | "aws-secrets-manager" => Ok(SecretProviderKind::Aws),
            "gcp" | "google" | "gcp-secret-manager" => Ok(SecretProviderKind::Gcp),
            "cloudflare" | "cf" => Ok(SecretProviderKind::Cloudflare),
            "local" | "file" | "filesystem" => Ok(SecretProviderKind::Local),
            _ => Err(SecretError::ConfigError(format!(
                "Unknown secret provider: {}. Valid providers: pmcp, aws, gcp, cloudflare, local",
                s
            ))),
        }
    }
}

impl std::fmt::Display for SecretProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretProviderKind::Pmcp => write!(f, "pmcp"),
            SecretProviderKind::Aws => write!(f, "aws"),
            SecretProviderKind::Gcp => write!(f, "gcp"),
            SecretProviderKind::Cloudflare => write!(f, "cloudflare"),
            SecretProviderKind::Local => write!(f, "local"),
        }
    }
}

/// Configuration for the local secrets provider.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalProviderConfig {
    /// Directory to store secrets (default: .pmcp/secrets)
    #[serde(default)]
    pub secrets_dir: Option<PathBuf>,
    /// Optional .env file for secrets (alternative format)
    #[serde(default)]
    pub env_file: Option<PathBuf>,
}

/// Configuration for the pmcp.run secrets provider.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PmcpProviderConfig {
    /// Organization ID (DEPRECATED: no longer needed, derived from server ID)
    #[serde(default)]
    #[allow(dead_code)]
    pub org_id: Option<String>,
}

/// Configuration for the AWS Secrets Manager provider.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AwsProviderConfig {
    /// AWS profile to use
    #[serde(default)]
    pub profile: Option<String>,
    /// AWS region
    #[serde(default)]
    pub region: Option<String>,
    /// Prefix for secret names in AWS
    #[serde(default)]
    pub secret_prefix: Option<String>,
}

/// Provider configurations.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProvidersConfig {
    #[serde(default)]
    pub local: LocalProviderConfig,
    #[serde(default)]
    pub pmcp: PmcpProviderConfig,
    #[serde(default)]
    pub aws: AwsProviderConfig,
}

/// Security settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    /// Require confirmation for deletes
    #[serde(default = "default_true")]
    pub confirm_deletes: bool,
    /// Warn when outputting to terminal
    #[serde(default = "default_true")]
    pub warn_terminal_output: bool,
    /// Session timeout in seconds
    #[serde(default = "default_session_timeout")]
    pub session_timeout: u64,
}

fn default_true() -> bool {
    true
}

fn default_session_timeout() -> u64 {
    3600
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            confirm_deletes: true,
            warn_terminal_output: true,
            session_timeout: 3600,
        }
    }
}

/// Profile for different environments.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecretsProfile {
    /// Provider for this profile
    pub provider: Option<String>,
    /// Organization ID (for pmcp)
    pub org_id: Option<String>,
    /// Provider-specific overrides
    #[serde(flatten)]
    pub overrides: HashMap<String, toml::Value>,
}

/// Main secrets configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecretsConfig {
    /// Default provider
    #[serde(default)]
    pub provider: Option<String>,
    /// Default organization ID
    #[serde(default)]
    pub org_id: Option<String>,
    /// Provider configurations
    #[serde(default)]
    pub providers: ProvidersConfig,
    /// Security settings
    #[serde(default)]
    pub security: SecurityConfig,
    /// Named profiles
    #[serde(default)]
    pub profiles: HashMap<String, SecretsProfile>,
}

impl SecretsConfig {
    /// Load configuration from .pmcp/config.toml
    pub fn load(project_root: &Path) -> SecretResult<Self> {
        let config_path = project_root.join(".pmcp").join("config.toml");

        if !config_path.exists() {
            return Ok(Self::default());
        }

        let content = std::fs::read_to_string(&config_path)
            .map_err(|e| SecretError::ConfigError(format!("Failed to read config file: {}", e)))?;

        Self::parse(&content)
            .map_err(|e| SecretError::ConfigError(format!("{}: {e}", config_path.display())))
    }

    fn parse(content: &str) -> Result<Self, String> {
        let raw: toml::Table =
            toml::from_str(content).map_err(|e| format!("failed to parse: {e}"))?;
        refuse_retired_keys(&raw)?;
        raw.try_into().map_err(|e| format!("failed to parse: {e}"))
    }

    /// The provider this file names: the profile's, else the default.
    ///
    /// # Errors
    ///
    /// When `profile` is not defined, or a named provider does not exist. A typo
    /// must not send a secret to another store.
    pub fn configured_provider(
        &self,
        profile: Option<&str>,
    ) -> SecretResult<Option<SecretProviderKind>> {
        let from_profile = match profile {
            Some(name) => self
                .profiles
                .get(name)
                .ok_or_else(|| {
                    SecretError::ConfigError(format!(
                        "Profile '{name}' is not defined in .pmcp/config.toml"
                    ))
                })?
                .provider
                .as_deref(),
            None => None,
        };
        from_profile
            .or(self.provider.as_deref())
            .map(str::parse)
            .transpose()
    }

    /// Get the secrets directory for local provider.
    pub fn get_secrets_dir(&self, project_root: &Path) -> PathBuf {
        self.providers
            .local
            .secrets_dir
            .clone()
            .unwrap_or_else(|| project_root.join(".pmcp").join("secrets"))
    }
}

/// Refuse keys that used to choose a provider or an endpoint here. Ignoring them
/// would silently send secrets somewhere else than the file says.
fn refuse_retired_keys(raw: &toml::Table) -> Result<(), String> {
    let renamed = |place: &str| Err(format!("`target` {place} is now called `provider`"));
    if raw.contains_key("target") {
        return renamed("at the top level");
    }
    let profiles = raw.get("profiles").and_then(toml::Value::as_table);
    for (name, profile) in profiles.into_iter().flatten() {
        if profile.get("target").is_some() {
            return renamed(&format!("in [profiles.{name}]"));
        }
    }
    let api_url = raw
        .get("providers")
        .and_then(|p| p.get("pmcp"))
        .and_then(|p| p.get("api_url"));
    if api_url.is_some() {
        return Err(
            "`api_url` in [providers.pmcp] is no longer read. The endpoint comes from the \
             selected target: add one with `cargo pmcp configure add <name> --type pmcp-run \
             --api-url <url>` and remove this key"
                .to_string(),
        );
    }
    Ok(())
}

/// Guess the provider from available credentials.
pub fn detect_provider() -> SecretProviderKind {
    if has_pmcp_credentials() {
        return SecretProviderKind::Pmcp;
    }
    if has_aws_credentials() {
        return SecretProviderKind::Aws;
    }
    SecretProviderKind::Local
}

/// A stored pmcp.run login, or a token in the environment.
fn has_pmcp_credentials() -> bool {
    let stored = dirs::home_dir()
        .and_then(|home| std::fs::read_dir(home.join(".pmcp").join("sessions")).ok())
        .is_some_and(|mut files| {
            files.any(|f| f.is_ok_and(|f| f.path().extension().is_some_and(|e| e == "toml")))
        });
    let set = |key| std::env::var(key).is_ok_and(|v| !v.trim().is_empty());
    stored || set("PMCP_ACCESS_TOKEN") || (set("PMCP_CLIENT_ID") && set("PMCP_CLIENT_SECRET"))
}

fn has_aws_credentials() -> bool {
    // Check common AWS credential sources
    std::env::var("AWS_ACCESS_KEY_ID").is_ok()
        || std::env::var("AWS_PROFILE").is_ok()
        || std::env::var("AWS_ROLE_ARN").is_ok()
        || {
            let home = dirs::home_dir();
            home.map(|h| h.join(".aws").join("credentials").exists())
                .unwrap_or(false)
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secret_provider_parse() {
        assert_eq!(
            "pmcp".parse::<SecretProviderKind>().unwrap(),
            SecretProviderKind::Pmcp
        );
        assert_eq!(
            "pmcp-run".parse::<SecretProviderKind>().unwrap(),
            SecretProviderKind::Pmcp
        );
        assert_eq!(
            "aws".parse::<SecretProviderKind>().unwrap(),
            SecretProviderKind::Aws
        );
        assert_eq!(
            "local".parse::<SecretProviderKind>().unwrap(),
            SecretProviderKind::Local
        );
    }

    #[test]
    fn test_secret_provider_display() {
        assert_eq!(SecretProviderKind::Pmcp.to_string(), "pmcp");
        assert_eq!(SecretProviderKind::Aws.to_string(), "aws");
        assert_eq!(SecretProviderKind::Local.to_string(), "local");
    }

    #[test]
    fn retired_keys_are_refused_with_the_replacement() {
        for (text, expected) in [
            ("target = \"pmcp\"", "`provider`"),
            ("[profiles.ci]\ntarget = \"aws\"", "[profiles.ci]"),
            ("[providers.pmcp]\napi_url = \"https://x\"", "configure add"),
        ] {
            let err = SecretsConfig::parse(text).unwrap_err();
            assert!(err.contains(expected), "{text}: {err}");
        }
    }

    #[test]
    fn a_profile_wins_and_unknown_names_are_errors() {
        let config = SecretsConfig::parse(
            "provider = \"local\"\n[profiles.ci]\nprovider = \"aws\"\n[profiles.plain]\n",
        )
        .unwrap();
        let provider = |profile| config.configured_provider(profile).unwrap();
        assert_eq!(provider(None), Some(SecretProviderKind::Local));
        assert_eq!(provider(Some("ci")), Some(SecretProviderKind::Aws));
        assert_eq!(provider(Some("plain")), Some(SecretProviderKind::Local));
        assert!(config.configured_provider(Some("missing")).is_err());
        let typo = SecretsConfig::parse("provider = \"pcmp\"").unwrap();
        assert!(typo.configured_provider(None).is_err());
    }

    #[test]
    fn test_config_default() {
        let config = SecretsConfig::default();
        assert!(config.security.confirm_deletes);
        assert!(config.security.warn_terminal_output);
        assert_eq!(config.security.session_timeout, 3600);
    }
}
