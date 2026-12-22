//! Secret management CLI commands.
//!
//! Provides `cargo pmcp secret` commands for managing secrets across
//! multiple providers (local, pmcp.run, AWS).

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;

use colored::Colorize;

use crate::commands::configure::resolver::{Need, ResolvedTarget, PMCP_RUN};
use crate::commands::configure::settings::TargetSettings;
use crate::commands::flags::FormatValue;
use crate::secrets::{
    config::{detect_provider, SecretProviderKind, SecretsConfig},
    Audience, ListOptions, ProviderRegistry, SecretCharset, SecretValue, SetOptions,
};

/// Manage secrets for MCP servers.
///
/// Secrets are resolved during `cargo pmcp deploy` from local env vars and `.env`
/// files. For pmcp.run, secrets are stored server-side in managed Secrets Manager.
///
/// # Local Development
///
/// Create a `.env` file in your project root:
/// ```text
/// ANTHROPIC_API_KEY=sk-ant-...
/// DATABASE_URL=postgresql://localhost/mydb
/// ```
///
/// `cargo pmcp dev` automatically loads `.env` into the server process.
///
/// # Deployment
///
/// For AWS Lambda: secrets from `.env` + shell env are injected as Lambda env vars.
/// For pmcp.run: use `cargo pmcp secret set` to store in managed Secrets Manager.
///
/// # Runtime
///
/// Server code reads secrets via `pmcp::secrets::require("SECRET_NAME")`.
#[derive(Debug, Parser)]
pub struct SecretCommand {
    /// Where secrets are stored: pmcp, aws or local.
    ///
    /// Default: the provider in .pmcp/config.toml, else the one that matches the
    /// selected target (pmcp for pmcp-run, aws for aws-lambda), else a guess from
    /// the credentials found.
    #[arg(long, global = true)]
    provider: Option<String>,

    /// Profile from .pmcp/config.toml
    #[arg(long, global = true)]
    profile: Option<String>,

    /// Server ID for namespacing secrets
    #[arg(long, global = true)]
    server: Option<String>,

    /// Which Lambda the secret targets.
    ///
    /// `mcp` (default) sets env vars on the MCP server Lambda. `billing` sets
    /// env vars on the subscription Lambda (for servers that opt into Stripe
    /// billing via pmcp.run's Server Status > BILLING). `billing` is only
    /// supported with --provider pmcp.
    #[arg(long, value_enum, global = true, default_value_t = Audience::Mcp)]
    audience: Audience,

    /// Output format (text, json)
    #[arg(long, value_enum, default_value = "text", global = true)]
    format: FormatValue,

    /// Suppress non-essential output
    #[arg(long, global = true)]
    quiet: bool,

    #[command(subcommand)]
    action: SecretAction,
}

#[derive(Debug, Subcommand)]
pub enum SecretAction {
    /// List secrets (names only, never values)
    List {
        /// Filter by name pattern (glob syntax)
        #[arg(long)]
        filter: Option<String>,

        /// Include metadata (creation date, version)
        #[arg(long)]
        metadata: bool,
    },

    /// Get a secret value
    Get {
        /// Secret name (format: server-id/SECRET_NAME)
        name: String,

        /// Write to file instead of stdout
        #[arg(long, short)]
        output: Option<PathBuf>,

        /// Omit trailing newline (for piping)
        #[arg(long)]
        no_newline: bool,
    },

    /// Set a secret value.
    ///
    /// # Examples
    ///
    /// Local storage:
    ///   cargo pmcp secret set chess/ANTHROPIC_API_KEY --prompt
    ///
    /// pmcp.run (server-side Secrets Manager):
    ///   cargo pmcp secret set --server chess ANTHROPIC_API_KEY --provider pmcp --prompt
    Set {
        /// Secret name (format: server-id/SECRET_NAME)
        name: String,

        /// Interactive hidden input (recommended)
        #[arg(long, conflicts_with_all = ["stdin", "file", "env", "value", "generate"])]
        prompt: bool,

        /// Read from stdin
        #[arg(long, conflicts_with_all = ["prompt", "file", "env", "value", "generate"])]
        stdin: bool,

        /// Read from file
        #[arg(long, conflicts_with_all = ["prompt", "stdin", "env", "value", "generate"])]
        file: Option<PathBuf>,

        /// Read from environment variable
        #[arg(long, conflicts_with_all = ["prompt", "stdin", "file", "value", "generate"])]
        env: Option<String>,

        /// Direct value (WARNING: visible in process list)
        #[arg(long, conflicts_with_all = ["prompt", "stdin", "file", "env", "generate"])]
        value: Option<String>,

        /// Generate random value
        #[arg(long, conflicts_with_all = ["prompt", "stdin", "file", "env", "value"])]
        generate: bool,

        /// Length for generated secrets
        #[arg(long, default_value = "32")]
        generate_length: usize,

        /// Charset for generated secrets (alphanumeric, ascii, hex)
        #[arg(long, default_value = "alphanumeric")]
        generate_charset: String,

        /// Human-readable description
        #[arg(long)]
        description: Option<String>,

        /// Fail if secret already exists
        #[arg(long)]
        no_overwrite: bool,
    },

    /// Delete a secret
    Delete {
        /// Secret name (format: server-id/SECRET_NAME)
        name: String,

        /// Skip confirmation
        #[arg(long, short = 'y')]
        yes: bool,
    },

    /// Show provider status
    Providers {
        /// Check connectivity to each provider
        #[arg(long)]
        check: bool,
    },

    /// Sync secrets from configuration
    Sync {
        /// TOML file to analyze
        #[arg(long, default_value = "pmcp.toml")]
        file: PathBuf,

        /// Check only, no changes
        #[arg(long)]
        check: bool,

        /// Prompt for each missing secret
        #[arg(long)]
        interactive: bool,
    },
}

impl SecretCommand {
    pub fn execute(&self, global_flags: &crate::commands::GlobalFlags) -> Result<()> {
        // The secret module already has its own --quiet flag.
        // Merge with global --quiet so either suppresses output.
        let effective_quiet = self.quiet || global_flags.quiet;
        tokio::runtime::Runtime::new()?.block_on(self.execute_async(effective_quiet, global_flags))
    }

    /// The provider named by `--provider`, the profile or the config file.
    fn configured_provider(&self, config: &SecretsConfig) -> Result<Option<SecretProviderKind>> {
        match &self.provider {
            Some(name) => Ok(Some(name.parse()?)),
            None => Ok(config.configured_provider(self.profile.as_deref())?),
        }
    }

    /// What this command needs from target selection. `named` is the explicitly
    /// selected target, if any.
    pub fn target_need(&self, named: Option<&str>, settings: &TargetSettings) -> Result<Need> {
        let config = SecretsConfig::load(&std::env::current_dir()?)?;
        let configured = self.configured_provider(&config)?;
        let targets = &settings.config.targets;
        let kind = match (named, targets.len()) {
            (Some(name), _) => match targets.get(name) {
                Some(entry) => Some(entry.type_tag()),
                // Selection reports the unknown name.
                None if configured.is_none() => return Ok(Need::Named),
                None => None,
            },
            (None, 1) => targets.values().next().map(|entry| entry.type_tag()),
            (None, 0) => None,
            (None, _) if configured.is_some() => None,
            // Guessing from credentials here could store the secret somewhere
            // the user does not look, and report success.
            (None, _) => bail!(
                "several targets are defined and none is selected: {}. \
                 Use `--target <name>`, `cargo pmcp configure use <name>`, or \
                 `--provider local` for secrets on this machine",
                targets.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        };
        Ok(
            match configured.clone().unwrap_or_else(|| infer_provider(kind)) {
                SecretProviderKind::Pmcp => Need::pmcp_run(PMCP_PROVIDER),
                SecretProviderKind::Local => Need::Nothing,
                _ if configured.is_none() && named.is_none() && kind.is_some() => {
                    Need::of_type("aws-lambda", "the aws secret provider")
                },
                _ => Need::Named,
            },
        )
    }

    async fn execute_async(
        &self,
        quiet: bool,
        global_flags: &crate::commands::GlobalFlags,
    ) -> Result<()> {
        let project_root = std::env::current_dir()?;
        let config = SecretsConfig::load(&project_root)?;
        let target = global_flags.target.as_deref();
        let kind = self
            .configured_provider(&config)?
            .unwrap_or_else(|| infer_provider(target.map(|t| t.kind.as_str())));
        let deployment = target
            .filter(|t| t.kind == PMCP_RUN)
            .map(ResolvedTarget::deployment)
            .transpose()?;
        let registry = ProviderRegistry::new(&project_root, &config, deployment);
        let provider = registry.get_for_kind(kind)?;

        match &self.action {
            SecretAction::List { filter, metadata } => {
                let options = ListOptions {
                    filter: filter.clone(),
                    server_id: self.server.clone(),
                    include_metadata: *metadata,
                };

                let result = provider.list(self.audience, options).await?;

                if matches!(self.format, FormatValue::Json) {
                    println!("{}", serde_json::to_string_pretty(&result.secrets)?);
                } else {
                    if result.secrets.is_empty() {
                        if !quiet {
                            println!("No secrets found.");
                        }
                    } else {
                        println!("{:<40} {:<10} {}", "NAME", "VERSION", "MODIFIED");
                        for secret in &result.secrets {
                            let version = secret
                                .metadata
                                .version
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "-".to_string());
                            let modified = secret.metadata.modified_at.as_deref().unwrap_or("-");
                            println!("{:<40} {:<10} {}", secret.name, version, modified);
                        }
                    }
                }
            },

            SecretAction::Get {
                name,
                output,
                no_newline,
            } => {
                // Security warning for terminal output
                if output.is_none() && io::stdout().is_terminal() && !quiet {
                    eprintln!("⚠️  Warning: Outputting secret to terminal.");
                    eprintln!("   Consider using --output <file> or piping.");
                    eprintln!();
                }

                let secret_name = self.resolve_secret_name(name)?;
                let value = provider.get(self.audience, &secret_name).await?;

                if let Some(output_path) = output {
                    // Write to file with restricted permissions
                    let mut file = std::fs::File::create(output_path)?;
                    file.write_all(value.expose().as_bytes())?;

                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let mut perms = file.metadata()?.permissions();
                        perms.set_mode(0o600);
                        std::fs::set_permissions(output_path, perms)?;
                    }

                    if !quiet {
                        println!("Secret written to: {}", output_path.display());
                    }
                } else {
                    // Output to stdout
                    if *no_newline {
                        print!("{}", value.expose());
                    } else {
                        println!("{}", value.expose());
                    }
                }
            },

            SecretAction::Set {
                name,
                prompt,
                stdin,
                file,
                env,
                value,
                generate,
                generate_length,
                generate_charset,
                description,
                no_overwrite,
            } => {
                // Determine input method
                let secret_value = if *generate {
                    let charset: SecretCharset = generate_charset
                        .parse()
                        .map_err(|e: String| anyhow::anyhow!(e))?;
                    SecretValue::generate(*generate_length, charset)
                } else if let Some(env_var) = env {
                    let val = std::env::var(env_var)
                        .with_context(|| format!("Environment variable '{}' not set", env_var))?;
                    SecretValue::new(val)
                } else if let Some(file_path) = file {
                    let val = std::fs::read_to_string(file_path)?;
                    SecretValue::new(val.trim_end().to_string())
                } else if *stdin {
                    let mut val = String::new();
                    io::stdin().read_to_string(&mut val)?;
                    SecretValue::new(val.trim_end().to_string())
                } else if let Some(direct_value) = value {
                    // Warn about direct value
                    if !quiet {
                        eprintln!("⚠️  SECURITY WARNING: Passing secrets via --value is insecure!");
                        eprintln!("   The value may appear in:");
                        eprintln!("     - Shell history");
                        eprintln!("     - Process listings");
                        eprintln!("     - System logs");
                        eprintln!();
                        eprintln!("   Recommended alternatives:");
                        eprintln!("     - cargo pmcp secret set NAME --prompt");
                        eprintln!("     - echo -n 'value' | cargo pmcp secret set NAME --stdin");
                        eprintln!();
                    }
                    SecretValue::new(direct_value.clone())
                } else if *prompt || io::stdin().is_terminal() {
                    // Default to prompt for interactive use
                    let val = rpassword::prompt_password("Enter secret value: ")?;
                    SecretValue::new(val)
                } else {
                    // Fall back to stdin if not a tty
                    let mut val = String::new();
                    io::stdin().read_to_string(&mut val)?;
                    SecretValue::new(val.trim_end().to_string())
                };

                let secret_name = self.resolve_secret_name(name)?;
                let options = SetOptions {
                    description: description.clone(),
                    no_overwrite: *no_overwrite,
                    server_id: self.server.clone(),
                    ..Default::default()
                };

                let metadata = provider
                    .set(self.audience, &secret_name, secret_value, options)
                    .await?;

                if !quiet {
                    println!("✅ Secret '{}' set successfully.", secret_name);
                    if let Some(version) = metadata.version {
                        println!("   Version: {}", version);
                    }
                }

                // Per CR Q2: display non-fatal warnings on stderr in yellow,
                // but keep exit code 0 — the secret WAS stored successfully.
                if let Some(warning) = metadata.warning {
                    eprintln!("{}: {}", "warning".yellow().bold(), warning.yellow());
                }
            },

            SecretAction::Delete { name, yes } => {
                let secret_name = self.resolve_secret_name(name)?;

                // Confirm deletion
                if !yes {
                    print!(
                        "Are you sure you want to delete '{}'? Type the secret name to confirm: ",
                        secret_name
                    );
                    io::stdout().flush()?;

                    let mut input = String::new();
                    io::stdin().read_line(&mut input)?;

                    if input.trim() != secret_name {
                        println!("❌ Confirmation failed. Aborting.");
                        return Ok(());
                    }
                }

                provider.delete(self.audience, &secret_name, *yes).await?;

                if !quiet {
                    println!("✅ Secret '{}' deleted.", secret_name);
                }
            },

            SecretAction::Providers { check } => {
                if *check {
                    let health_results = registry.check_all_health().await;

                    println!("{:<15} {:<15} {}", "PROVIDER", "STATUS", "AUTH METHOD");
                    for (id, health) in health_results {
                        let status = if health.available {
                            "✓ connected"
                        } else {
                            "✗ not auth"
                        };
                        let auth = health.auth_method.as_deref().unwrap_or("-");
                        let extra = health.user.as_deref().unwrap_or("");
                        println!("{:<15} {:<15} {} {}", id, status, auth, extra);

                        if let Some(ref message) = health.message {
                            if !health.available {
                                println!("               {}", message);
                            }
                        }
                    }
                } else {
                    println!("Available providers:");
                    for provider in registry.list() {
                        let caps = provider.capabilities();
                        println!("  {} ({})", provider.id(), provider.name());
                        println!("    Max size: {} bytes", caps.max_value_size);
                        println!(
                            "    Features: {}{}{}",
                            if caps.versioning { "versioning " } else { "" },
                            if caps.tags { "tags " } else { "" },
                            if caps.descriptions {
                                "descriptions"
                            } else {
                                ""
                            }
                        );
                    }
                    println!();
                    println!("Use --check to verify connectivity.");
                }
            },

            SecretAction::Sync {
                file,
                check,
                interactive,
            } => {
                // Parse the TOML file to find secret references
                if !file.exists() {
                    anyhow::bail!("Configuration file not found: {}", file.display());
                }

                let content = std::fs::read_to_string(file)?;
                let secrets_refs = parse_secret_references(&content);

                if secrets_refs.is_empty() {
                    println!("No secret references found in {}", file.display());
                    return Ok(());
                }

                println!("Secrets referenced in configuration:");

                // Check which secrets exist
                let list_result = provider.list(self.audience, ListOptions::default()).await?;
                let existing: std::collections::HashSet<_> =
                    list_result.secrets.iter().map(|s| &s.name).collect();

                let mut missing = Vec::new();
                for secret_ref in &secrets_refs {
                    if existing.contains(secret_ref) {
                        println!("  ✓ {}  exists", secret_ref);
                    } else {
                        println!("  ✗ {}  MISSING", secret_ref);
                        missing.push(secret_ref.clone());
                    }
                }

                if missing.is_empty() {
                    println!();
                    println!("All secrets are configured.");
                } else {
                    println!();
                    println!("{} secret(s) missing.", missing.len());

                    if *check {
                        // Just report, don't create
                        println!("Run with --interactive to create missing secrets.");
                    } else if *interactive {
                        // Prompt for each missing secret
                        for name in &missing {
                            println!();
                            println!("Creating secret: {}", name);
                            let value = rpassword::prompt_password("  Enter value (hidden): ")?;

                            provider
                                .set(
                                    self.audience,
                                    name,
                                    SecretValue::new(value),
                                    SetOptions::default(),
                                )
                                .await?;
                            println!("  ✓ Created");
                        }
                    }
                }
            },
        }

        Ok(())
    }

    /// Resolve secret name, adding server prefix if not present.
    fn resolve_secret_name(&self, name: &str) -> Result<String> {
        if name.contains('/') {
            // Already has server prefix
            Ok(name.to_string())
        } else if let Some(ref server) = self.server {
            // Add server prefix
            Ok(format!("{}/{}", server, name))
        } else {
            anyhow::bail!(
                "Secret name must include server prefix (e.g., 'my-server/API_KEY') \
                 or use --server flag"
            )
        }
    }
}

/// Why a pmcp-run target is needed, in error messages.
const PMCP_PROVIDER: &str = "the pmcp secret provider (choose another with --provider)";

/// The provider that matches a target type, else a guess from credentials.
fn infer_provider(target_type: Option<&str>) -> SecretProviderKind {
    match target_type {
        Some(PMCP_RUN) => SecretProviderKind::Pmcp,
        Some("aws-lambda") => SecretProviderKind::Aws,
        _ => detect_provider(),
    }
}

/// Parse secret references from TOML content.
fn parse_secret_references(content: &str) -> Vec<String> {
    let mut refs = Vec::new();
    let re = regex::Regex::new(r#"secret:([a-zA-Z0-9_\-/]+)"#).unwrap();

    for cap in re.captures_iter(content) {
        if let Some(m) = cap.get(1) {
            refs.push(m.as_str().to_string());
        }
    }

    refs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::configure::config::{AwsLambdaEntry, TargetConfigV1, TargetEntry};
    use crate::commands::configure::test_env::Sandbox;
    use serial_test::serial;

    fn need(args: &[&str], named: Option<&str>) -> Result<Need> {
        let args = ["secret"].iter().chain(args).chain(&["list"]);
        SecretCommand::parse_from(args).target_need(named, &TargetSettings::load()?)
    }

    fn pmcp() -> Need {
        Need::pmcp_run(PMCP_PROVIDER)
    }

    #[test]
    #[serial]
    fn the_flag_wins_over_the_selected_target() {
        let sb = Sandbox::new();
        sb.write_global(&[("dev", "https://dev.example.com")]);
        assert_eq!(need(&[], Some("dev")).unwrap(), pmcp());
        assert_eq!(need(&[], None).unwrap(), pmcp(), "the only target");
        let local = need(&["--provider", "local"], Some("dev")).unwrap();
        assert_eq!(local, Need::Nothing);
        let aws = need(&["--provider", "aws"], Some("dev")).unwrap();
        assert_eq!(aws, Need::Named);
        assert!(need(&["--provider", "pcmp"], None).is_err());
    }

    #[test]
    #[serial]
    fn several_targets_are_never_replaced_by_the_local_store() {
        let sb = Sandbox::new();
        sb.write_global(&[
            ("dev", "https://dev.example.com"),
            ("prod", "https://prod.example.com"),
        ]);
        let err = need(&[], None).unwrap_err().to_string();
        assert!(err.contains("dev, prod") && err.contains("--provider local"));
        let local = need(&["--provider", "local"], None).unwrap();
        assert_eq!(local, Need::Nothing);
    }

    #[test]
    #[serial]
    fn an_unknown_target_is_never_replaced_by_a_guess() {
        let sb = Sandbox::new();
        sb.write_global(&[("dev", "https://dev.example.com")]);
        assert_eq!(need(&[], Some("typo")).unwrap(), Need::Named);
    }

    #[test]
    #[serial]
    fn an_aws_target_selects_the_aws_provider() {
        let sb = Sandbox::new();
        let mut config = TargetConfigV1::empty();
        config.targets.insert(
            "customer".into(),
            TargetEntry::AwsLambda(AwsLambdaEntry::default()),
        );
        sb.write_global_config(&config);
        let sole = Need::of_type("aws-lambda", "the aws secret provider");
        assert_eq!(need(&[], None).unwrap(), sole);
        assert_eq!(need(&[], Some("customer")).unwrap(), Need::Named);
        assert_eq!(need(&["--provider", "pmcp"], None).unwrap(), pmcp());
    }

    #[test]
    #[serial]
    fn without_targets_a_token_selects_pmcp() {
        let _sb = Sandbox::new();
        assert_eq!(need(&[], None).unwrap(), Need::Nothing);
        std::env::set_var("PMCP_ACCESS_TOKEN", "tok");
        assert_eq!(need(&[], None).unwrap(), pmcp());
    }
}
