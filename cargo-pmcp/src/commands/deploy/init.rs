use anyhow::{Context, Result};
use std::path::PathBuf;
use std::process::Command;

use crate::deployment::config::CognitoConfig;
use crate::deployment::lambda_function::ScaffoldFunction;
use crate::templates::oauth::{authorizer, proxy};

/// OAuth provider configuration
#[derive(Debug, Clone, Default)]
pub struct OAuthOptions {
    /// OAuth provider type (cognito, oidc, none)
    pub provider: Option<String>,
    /// Shared OAuth infrastructure name
    pub shared: Option<String>,
    /// Existing Cognito User Pool ID
    pub cognito_user_pool_id: Option<String>,
    /// Cognito User Pool name (when creating new)
    pub cognito_pool_name: Option<String>,
    /// Social login providers
    pub social_providers: Vec<String>,
}

/// Operator-overridable stack metadata threaded into `render_stack_ts`
/// (Phase 98, DSTK-02/DSTK-03).
///
/// Carries the optional `[metadata]` block from `.pmcp/deploy.toml` so curated
/// `mcp:serverType` / `mcp:snapshotBaked` literals are reproducible-from-config
/// and survive a regeneration. An empty carrier (both `None`) renders
/// byte-identically to the pre-Phase-98 template — the backward-compat contract.
#[derive(Debug, Clone, Default)]
pub(crate) struct StackMetadata {
    /// Override for the `mcp:serverType` template literal (otherwise `'custom'`).
    pub(crate) server_type: Option<String>,
    /// When `Some(true)`, bakes `mcp:snapshotBaked: 'true'` into the template.
    pub(crate) snapshot_baked: Option<bool>,
}

impl StackMetadata {
    /// Build a `StackMetadata` from the config `[metadata]` block.
    pub(crate) fn from_config(meta: &crate::deployment::config::MetadataConfig) -> Self {
        Self {
            server_type: meta.server_type.clone(),
            snapshot_baked: meta.snapshot_baked,
        }
    }

    /// The JS fallback literal for `mcpServerType` (config override or `custom`).
    fn server_type_default(&self) -> &str {
        self.server_type.as_deref().unwrap_or("custom")
    }

    /// `true` when the operator opted into `mcp:snapshotBaked`.
    fn snapshot_baked_enabled(&self) -> bool {
        self.snapshot_baked.unwrap_or(false)
    }

    /// `true` when no `[metadata]` override is set (both fields `None`).
    fn is_empty(&self) -> bool {
        self.server_type.is_none() && self.snapshot_baked.is_none()
    }
}

/// Render the aws-lambda `templateOptions.metadata` block (DSTK-02/DSTK-03).
///
/// The aws-lambda template carries no metadata block by default and `cdk deploy`
/// passes no `-c` context flags (see `run_cdk_deploy`), so the operator's
/// `[metadata]` literals must be baked directly into the emitted TypeScript.
/// Returns `""` when no override is set so non-opting servers' output is
/// byte-identical to the pre-Phase-98 template (backward-compat).
fn render_aws_lambda_metadata_block(meta: &StackMetadata) -> String {
    if meta.is_empty() {
        return String::new();
    }

    let mut lines = String::from(
        "\n    // MCP METADATA (config-driven, Phase 98 DSTK-02/DSTK-03)\n\
         \x20   const metadata: Record<string, any> = {",
    );
    lines.push_str(&format!(
        "\n      'mcp:serverType': '{}',",
        meta.server_type_default()
    ));
    lines.push_str("\n    };");
    if meta.snapshot_baked_enabled() {
        lines.push_str("\n    metadata['mcp:snapshotBaked'] = 'true';");
    }
    lines.push_str("\n    this.templateOptions.metadata = metadata;\n");
    lines
}

#[derive(Clone)]
pub struct InitCommand {
    project_root: PathBuf,
    region: String,
    check_credentials: bool,
    oauth_options: OAuthOptions,
    target_type: String,
    /// `--name`: the `[server] name` to use. `None` keeps an existing
    /// deploy.toml's name, or derives the default for a new one.
    server_name: Option<String>,
    /// A name the caller already resolved, used only for a NEW deploy.toml in
    /// place of [`Self::get_server_name`]'s package default. Never validated
    /// (it may be the package default) and never renames an existing file.
    default_server_name: Option<String>,
}

impl InitCommand {
    pub fn new(project_root: PathBuf) -> Self {
        Self {
            project_root,
            region: std::env::var("AWS_REGION")
                .or_else(|_| std::env::var("AWS_DEFAULT_REGION"))
                .unwrap_or_else(|_| "us-east-1".to_string()),
            check_credentials: true,
            oauth_options: OAuthOptions::default(),
            target_type: "aws-lambda".to_string(),
            server_name: None,
            default_server_name: None,
        }
    }

    pub fn with_region(mut self, region: &str) -> Self {
        self.region = region.to_string();
        self
    }

    /// Set `[server] name` explicitly (`deploy init --name`). On an existing
    /// `.pmcp/deploy.toml` this renames the server; everything else in the
    /// file is kept.
    pub fn with_server_name(mut self, name: &str) -> Self {
        self.server_name = Some(name.to_string());
        self
    }

    /// Use `name` for a NEW `.pmcp/deploy.toml` instead of deriving it from
    /// Cargo.toml. An existing deploy.toml keeps its own name. For callers
    /// that resolved the name themselves (the `pmcp-run` init path).
    pub fn with_default_server_name(mut self, name: &str) -> Self {
        self.default_server_name = Some(name.to_string());
        self
    }

    pub fn with_credentials_check(mut self, check: bool) -> Self {
        self.check_credentials = check;
        self
    }

    pub fn with_oauth_provider(mut self, provider: &str) -> Self {
        self.oauth_options.provider = Some(provider.to_string());
        self
    }

    pub fn with_oauth_shared(mut self, name: &str) -> Self {
        self.oauth_options.shared = Some(name.to_string());
        self
    }

    pub fn with_cognito_user_pool_id(mut self, pool_id: &str) -> Self {
        self.oauth_options.cognito_user_pool_id = Some(pool_id.to_string());
        self
    }

    pub fn with_cognito_pool_name(mut self, name: &str) -> Self {
        self.oauth_options.cognito_pool_name = Some(name.to_string());
        self
    }

    pub fn with_social_providers(mut self, providers: Vec<String>) -> Self {
        self.oauth_options.social_providers = providers;
        self
    }

    pub fn with_target_type(mut self, target_type: &str) -> Self {
        self.target_type = target_type.to_string();
        self
    }

    pub fn execute(&self) -> Result<()> {
        // Dispatch on target_type at the TOP, BEFORE any AWS-specific work.
        // Container targets (e.g. azure-container-apps) generate a Dockerfile
        // via the target's own `init()` and must NOT touch AWS creds or CDK.
        if self.target_type == "azure-container-apps" {
            return self.init_container_target("azure-container-apps");
        }

        println!("🚀 Initializing AWS Lambda deployment...");
        println!();

        // 1. Check AWS credentials
        if self.check_credentials {
            self.check_aws_credentials()?;
        }

        // 2. Create (or keep) .pmcp/deploy.toml. It decides the server name
        //    and, when kept, the OAuth setup the scaffold follows.
        let config = self.resolve_deploy_config()?;
        let server_name = config.server.name.clone();
        let init = self.with_effective_oauth(&config);
        let oauth_enabled = init.oauth_flags_enabled();
        if oauth_enabled {
            println!("🔐 OAuth authentication enabled");
        }

        // 3. Create deploy/ directory with CDK templates
        init.create_cdk_project(&server_name)?;

        // 4. Install CDK dependencies
        init.install_cdk_deps()?;

        println!();
        println!("✅ AWS Lambda deployment initialized!");
        println!();
        init.print_next_steps(&server_name, oauth_enabled);
        Ok(())
    }

    /// The closing summary of [`Self::execute`].
    fn print_next_steps(&self, server_name: &str, oauth_enabled: bool) {
        if oauth_enabled {
            println!("OAuth Configuration:");
            if let Some(ref provider) = self.oauth_options.provider {
                println!("  Provider: {}", provider);
            }
            if let Some(ref pool_id) = self.oauth_options.cognito_user_pool_id {
                println!("  User Pool: {} (existing)", pool_id);
            } else if let Some(ref pool_name) = self.oauth_options.cognito_pool_name {
                println!("  User Pool: {} (will be created)", pool_name);
            } else {
                println!("  User Pool: {}-users (will be created)", server_name);
            }
            if !self.oauth_options.social_providers.is_empty() {
                println!(
                    "  Social Providers: {}",
                    self.oauth_options.social_providers.join(", ")
                );
            }
            println!();
        }

        println!("Next steps:");
        println!("1. (Optional) Edit .pmcp/deploy.toml to customize deployment");
        println!("2. Deploy: cargo pmcp deploy");

        if oauth_enabled {
            println!();
            println!("OAuth endpoints will be available after deployment:");
            println!("  Discovery:     <api-url>/.well-known/openid-configuration");
            println!("  Registration:  <api-url>/oauth2/register");
            println!("  Authorization: <api-url>/oauth2/authorize");
            println!("  Token:         <api-url>/oauth2/token");
        }
    }

    /// Initialise a container deploy target (e.g. Azure Container Apps).
    ///
    /// Writes a `.pmcp/deploy.toml` stub with `[target] type = "<target_id>"`
    /// (via `create_config`), then resolves the target from the registry and
    /// invokes its async `DeploymentTarget::init`, which generates the
    /// Dockerfile + `.dockerignore` and prints the ingress security warning.
    /// Deliberately skips `check_aws_credentials` / `create_cdk_project` /
    /// `install_cdk_deps` — those are AWS-Lambda-only.
    fn init_container_target(&self, target_id: &str) -> Result<()> {
        println!("🚀 Initializing {target_id} deployment...");
        println!();

        // 1. Write the deploy.toml stub, or keep an existing one.
        //    Either way `[target] type` ends up as `self.target_type`.
        let config = self.resolve_deploy_config()?;

        // 2. Resolve the target and run its own init() (Dockerfile + .dockerignore).
        let registry = crate::deployment::TargetRegistry::new();
        let target = registry.get(target_id)?;

        // `execute()` is sync but is itself invoked from inside the tokio runtime
        // started by `DeployCommand::execute` (block_on). Creating a *new* runtime
        // here panics ("Cannot start a runtime from within a runtime"). Drive the
        // async init() on the current runtime when one exists; otherwise (unit
        // tests) spin a fresh one.
        let init_fut = target.init(&config);
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => tokio::task::block_in_place(|| handle.block_on(init_fut))?,
            Err(_) => tokio::runtime::Runtime::new()?.block_on(init_fut)?,
        }

        Ok(())
    }

    fn check_aws_credentials(&self) -> Result<()> {
        print!("🔍 Checking AWS credentials...");
        std::io::Write::flush(&mut std::io::stdout())?;

        let output = Command::new("aws")
            .args(&["sts", "get-caller-identity"])
            .output();

        match output {
            Ok(output) if output.status.success() => {
                println!(" ✅");
                Ok(())
            },
            Ok(_) => {
                println!(" ❌");
                anyhow::bail!(
                    "AWS credentials not configured. Run: aws configure\n\
                     Or use --skip-credentials-check to skip this check"
                );
            },
            Err(_) => {
                println!(" ⚠️");
                println!("   AWS CLI not found. Continuing anyway...");
                println!("   Make sure AWS credentials are configured before deploying.");
                Ok(())
            },
        }
    }

    fn get_server_name(&self) -> Result<String> {
        let cargo_toml_path = self.project_root.join("Cargo.toml");
        let cargo_toml_str =
            std::fs::read_to_string(&cargo_toml_path).context("Failed to read Cargo.toml")?;

        let cargo_toml: toml::Value =
            toml::from_str(&cargo_toml_str).context("Failed to parse Cargo.toml")?;

        // First check if this is a package with a name
        if let Some(name) = cargo_toml
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
        {
            return Ok(crate::deployment::server_name::default_server_name(name));
        }

        // Otherwise, check if this is a workspace
        let members = cargo_toml
            .get("workspace")
            .and_then(|workspace| workspace.get("members"))
            .and_then(|members| members.as_array());
        let members: Vec<&str> = members
            .into_iter()
            .flatten()
            .filter_map(|member| member.as_str())
            .collect();
        server_name_from_members(&members)
            .context("Could not find package name or workspace members in Cargo.toml")
    }

    /// `true` when OAuth flags (`--oauth cognito`, `--oauth-shared`) were given.
    fn oauth_flags_enabled(&self) -> bool {
        self.oauth_options.provider.as_deref() == Some("cognito")
            || self.oauth_options.shared.is_some()
    }

    /// This command with the OAuth options the scaffold must follow: the
    /// flags when given, otherwise a kept deploy.toml's Cognito `[auth]`.
    ///
    /// Without the second half, re-running `deploy init` (no flags) on an
    /// OAuth project would keep `[auth] enabled = true` in deploy.toml while
    /// rewriting stack.ts as the plain, OAuth-less scaffold.
    fn with_effective_oauth(&self, config: &crate::deployment::config::DeployConfig) -> Self {
        let mut effective = self.clone();
        let auth = &config.auth;
        if self.oauth_flags_enabled() || !(auth.enabled && auth.provider == "cognito") {
            return effective;
        }
        let cognito = auth.cognito.as_ref();
        effective.oauth_options = OAuthOptions {
            provider: Some("cognito".to_string()),
            shared: None,
            cognito_user_pool_id: cognito
                .and_then(|c| c.user_pool_id.clone())
                .or_else(|| auth.user_pool_id.clone()),
            cognito_pool_name: cognito.and_then(|c| c.user_pool_name.clone()),
            social_providers: cognito
                .map(|c| c.social_providers.clone())
                .unwrap_or_default(),
        };
        effective
    }

    /// The deploy config this init works with: an existing
    /// `.pmcp/deploy.toml` is KEPT (debug session `cargo-pmcp-deploy-targets`,
    /// findings #3/A4), otherwise a new one is written.
    ///
    /// Re-running `deploy init` used to rewrite the whole file from defaults,
    /// resetting `[server] name` to the package name and dropping
    /// `[environment]`, `[iam]`, `[secrets]`, `[metadata]` and sizing.
    pub(crate) fn resolve_deploy_config(&self) -> Result<crate::deployment::config::DeployConfig> {
        if let Some(name) = &self.server_name {
            crate::deployment::server_name::validate_server_name(name)?;
        }
        if self.project_root.join(".pmcp/deploy.toml").exists() {
            return self.keep_existing_config();
        }
        let server_name = match self
            .server_name
            .as_ref()
            .or(self.default_server_name.as_ref())
        {
            Some(name) => name.clone(),
            None => self.get_server_name()?,
        };
        self.create_config(&server_name)?;
        crate::deployment::config::DeployConfig::load(&self.project_root)
    }

    /// Keep an existing `.pmcp/deploy.toml`. Only what this init explicitly
    /// asks for changes, each as a verified in-place edit: `--name`, a
    /// different `--target-type`, and an `[aws]` section the AWS targets need
    /// when the file has none. Everything else (comments included) stays
    /// byte-for-byte. Refuses, before writing anything, OAuth flags that
    /// contradict the kept `[auth]`.
    fn keep_existing_config(&self) -> Result<crate::deployment::config::DeployConfig> {
        let path = self.project_root.join(".pmcp/deploy.toml");
        let kept = crate::deployment::config::DeployConfig::load(&self.project_root).context(
            "`deploy init` keeps an existing .pmcp/deploy.toml, so it must parse: fix it, or move \
             it aside to scaffold a new one",
        )?;
        self.ensure_oauth_flags_match(&kept.auth)?;

        let original = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let (edited, changes) = self.planned_config_edits(&original, &kept)?;
        if edited != original {
            std::fs::write(&path, &edited)
                .with_context(|| format!("Failed to write {}", path.display()))?;
        }
        println!("📝 Keeping existing deployment configuration (.pmcp/deploy.toml)... ✅");
        for change in &changes {
            println!("   • {change}");
        }
        self.note_kept_region(&kept);

        crate::deployment::config::DeployConfig::load(&self.project_root)
    }

    /// The in-place edits [`Self::keep_existing_config`] applies, and a
    /// human-readable line for each.
    fn planned_config_edits(
        &self,
        original: &str,
        kept: &crate::deployment::config::DeployConfig,
    ) -> Result<(String, Vec<String>)> {
        let mut text = original.to_string();
        let mut changes = Vec::new();
        if let Some(name) = self
            .server_name
            .as_deref()
            .filter(|n| *n != kept.server.name)
        {
            text = edit_deploy_toml(&text, "server", "name", name)?;
            changes.push(format!(
                "[server] name: \"{}\" -> \"{name}\"",
                kept.server.name
            ));
        }
        if kept.target.target_type != self.target_type {
            text = edit_deploy_toml(&text, "target", "type", &self.target_type)?;
            changes.push(format!(
                "[target] type: \"{}\" -> \"{}\"",
                kept.target.target_type, self.target_type
            ));
        }
        if needs_aws_section(&self.target_type) && kept.aws.is_none() {
            let section = format!(
                "[aws]\nregion = {}\n",
                crate::deployment::deploy_toml_edit::toml_string_literal(&self.region)
            );
            text = crate::deployment::deploy_toml_edit::append_section(&text, &section);
            changes.push(format!("added [aws] region = \"{}\"", self.region));
        }
        Ok((text, changes))
    }

    /// Refuse OAuth flags that would change a kept `[auth]`: applying them
    /// would overwrite the operator's section, and ignoring them would
    /// scaffold an OAuth stack the config does not describe.
    fn ensure_oauth_flags_match(&self, auth: &crate::deployment::config::AuthConfig) -> Result<()> {
        if !self.oauth_flags_enabled() || (auth.enabled && auth.provider == "cognito") {
            return Ok(());
        }
        anyhow::bail!(
            "refusing to change [auth] in the existing .pmcp/deploy.toml: it has \
             `enabled = {}`, `provider = \"{}\"`, and --oauth/--oauth-shared asks for Cognito \
             OAuth. `deploy init` keeps an existing deploy.toml. Set `[auth] enabled = true` and \
             `provider = \"cognito\"` there (see `cargo pmcp deploy init --help`), or move the file \
             aside to scaffold a new one, then re-run. Nothing was changed.",
            auth.enabled,
            auth.provider
        )
    }

    /// Say so when `--region` / `AWS_REGION` differs from the kept `[aws]
    /// region`, which wins.
    fn note_kept_region(&self, kept: &crate::deployment::config::DeployConfig) {
        if let Some(aws) = kept.aws.as_ref().filter(|aws| aws.region != self.region) {
            println!(
                "   • kept [aws] region = \"{}\" (--region / AWS_REGION is \"{}\"; edit \
                 .pmcp/deploy.toml to change it)",
                aws.region, self.region
            );
        }
    }

    fn create_config(&self, server_name: &str) -> Result<()> {
        print!("📝 Creating deployment configuration...");
        std::io::Write::flush(&mut std::io::stdout())?;

        let oauth_enabled = self.oauth_options.provider.as_deref() == Some("cognito")
            || self.oauth_options.shared.is_some();

        let mut config = if oauth_enabled {
            // Create config with Cognito OAuth
            let cognito_config = CognitoConfig {
                user_pool_id: self.oauth_options.cognito_user_pool_id.clone(),
                user_pool_name: self
                    .oauth_options
                    .cognito_pool_name
                    .clone()
                    .or_else(|| Some(format!("{}-users", server_name))),
                resource_server_id: "mcp".to_string(),
                social_providers: self.oauth_options.social_providers.clone(),
                mfa: "optional".to_string(),
                access_token_ttl: "1h".to_string(),
                refresh_token_ttl: "30d".to_string(),
                domain: None,
            };

            crate::deployment::config::DeployConfig::with_cognito_oauth(
                server_name.to_string(),
                self.region.clone(),
                self.project_root.clone(),
                cognito_config,
            )
        } else {
            crate::deployment::config::DeployConfig::default_for_server(
                server_name.to_string(),
                self.region.clone(),
                self.project_root.clone(),
            )
        };

        // Override target type if specified (e.g., "pmcp-run" vs "aws-lambda")
        config.target.target_type = self.target_type.clone();

        config.save(&self.project_root)?;

        println!(" ✅");
        Ok(())
    }

    fn create_cdk_project(&self, server_name: &str) -> Result<()> {
        print!("📁 Creating CDK project...");
        std::io::Write::flush(&mut std::io::stdout())?;

        let deploy_dir = self.project_root.join("deploy");
        std::fs::create_dir_all(&deploy_dir).context("Failed to create deploy directory")?;

        let oauth_enabled = self.oauth_options.provider.as_deref() == Some("cognito")
            || self.oauth_options.shared.is_some();

        // For pmcp-run target, OAuth is handled by the shared pmcp.run infrastructure
        // So we always use the simple stack (no local OAuth lambdas)
        let use_local_oauth = oauth_enabled && self.target_type == "aws-lambda";

        // Create CDK files
        self.create_cdk_json(&deploy_dir)?;
        self.create_package_json(&deploy_dir, server_name)?;
        self.create_tsconfig(&deploy_dir)?;
        self.create_app_ts(&deploy_dir, server_name)?;

        if use_local_oauth {
            self.create_oauth_stack_ts(&deploy_dir, server_name)?;
        } else {
            self.create_stack_ts(&deploy_dir, server_name)?;
        }

        self.create_constructs(&deploy_dir)?;

        // Create Lambda wrapper binary
        self.create_lambda_wrapper(server_name)?;

        // Create OAuth Lambda projects only for aws-lambda target with OAuth enabled
        if use_local_oauth {
            self.create_oauth_lambdas(server_name)?;
        }

        println!(" ✅");
        Ok(())
    }

    fn create_cdk_json(&self, deploy_dir: &PathBuf) -> Result<()> {
        let cdk_json = serde_json::json!({
            "app": "npx ts-node --prefer-ts-exts bin/app.ts",
            "watch": {
                "include": ["**"],
                "exclude": [
                    "README.md",
                    "cdk*.json",
                    "**/*.d.ts",
                    "**/*.js",
                    "tsconfig.json",
                    "package*.json",
                    "yarn.lock",
                    "node_modules"
                ]
            },
            "context": {
                "@aws-cdk/aws-lambda:recognizeLayerVersion": true,
                "@aws-cdk/core:checkSecretUsage": true,
                "@aws-cdk/core:target-partitions": ["aws", "aws-cn"]
            }
        });

        std::fs::write(
            deploy_dir.join("cdk.json"),
            serde_json::to_string_pretty(&cdk_json)?,
        )?;

        Ok(())
    }

    fn create_package_json(&self, deploy_dir: &PathBuf, server_name: &str) -> Result<()> {
        let package_json = serde_json::json!({
            "name": format!("{}-deploy", server_name),
            "version": "1.0.0",
            "bin": {
                "app": "bin/app.js"
            },
            "scripts": {
                "build": "tsc",
                "cdk": "cdk"
            },
            "devDependencies": {
                "@types/node": "^20.0.0",
                "typescript": "^5.0.0",
                "aws-cdk": "^2.100.0",
                "ts-node": "^10.9.1"
            },
            "dependencies": {
                "aws-cdk-lib": "^2.100.0",
                "constructs": "^10.0.0"
            }
        });

        std::fs::write(
            deploy_dir.join("package.json"),
            serde_json::to_string_pretty(&package_json)?,
        )?;

        Ok(())
    }

    fn create_tsconfig(&self, deploy_dir: &PathBuf) -> Result<()> {
        let tsconfig = serde_json::json!({
            "compilerOptions": {
                "target": "ES2020",
                "module": "commonjs",
                "lib": ["es2020"],
                "declaration": true,
                "strict": true,
                "noImplicitAny": true,
                "strictNullChecks": true,
                "noImplicitThis": true,
                "alwaysStrict": true,
                "noUnusedLocals": false,
                "noUnusedParameters": false,
                "noImplicitReturns": true,
                "noFallthroughCasesInSwitch": false,
                "inlineSourceMap": true,
                "inlineSources": true,
                "experimentalDecorators": true,
                "strictPropertyInitialization": false,
                "types": ["node"]
            },
            "exclude": ["node_modules", "cdk.out"]
        });

        std::fs::write(
            deploy_dir.join("tsconfig.json"),
            serde_json::to_string_pretty(&tsconfig)?,
        )?;

        Ok(())
    }

    fn create_app_ts(&self, deploy_dir: &PathBuf, server_name: &str) -> Result<()> {
        let bin_dir = deploy_dir.join("bin");
        std::fs::create_dir_all(&bin_dir)?;
        let app_ts = render_app_ts(server_name);
        std::fs::write(bin_dir.join("app.ts"), &app_ts)?;
        // Provenance (#409): recorded beside stack.ts, so a deploy can tell
        // this file from a hand-edited one and keep it following the name.
        crate::deployment::scaffold_provenance::record_app_ts(&self.project_root, &app_ts)?;
        Ok(())
    }

    fn create_stack_ts(&self, deploy_dir: &PathBuf, server_name: &str) -> Result<()> {
        let lib_dir = deploy_dir.join("lib");
        std::fs::create_dir_all(&lib_dir)?;
        let iam = crate::deployment::config::IamConfig::default();
        let stack_ts = self.render_stack_ts(server_name, &iam, &StackMetadata::default());
        std::fs::write(lib_dir.join("stack.ts"), &stack_ts)?;
        // Provenance (debug session `cargo-pmcp-deploy-targets`, #4): record
        // what was written, so a later `[server] name` rename still sees this
        // file as cargo-pmcp's own, unmodified scaffold.
        crate::deployment::scaffold_provenance::record_stack_ts(&self.project_root, &stack_ts)?;
        Ok(())
    }

    /// Render the CDK `stack.ts` as a string, without touching the filesystem,
    /// with the scaffold's default Lambda function settings (what `deploy
    /// init` writes). See [`Self::render_stack_ts_with`].
    pub(crate) fn render_stack_ts(
        &self,
        server_name: &str,
        iam: &crate::deployment::config::IamConfig,
        meta: &StackMetadata,
    ) -> String {
        self.render_stack_ts_with(server_name, iam, meta, &ScaffoldFunction::default())
    }

    /// Render the CDK `stack.ts` as a string, without touching the filesystem.
    ///
    /// Operator-declared `[iam]` is spliced in at a single `{iam_block}` seam
    /// in each template branch; empty config renders as `""` so files with no
    /// `[iam]` section produce byte-identical output. Operator `[metadata]`
    /// (`meta`) overrides the `mcp:serverType` default and bakes
    /// `mcp:snapshotBaked` (Phase 98, DSTK-02/DSTK-03); an empty carrier renders
    /// byte-identically to the pre-Phase-98 template.
    ///
    /// `function` (`[server]` sizing and `[environment]`) is spliced into the
    /// `aws-lambda` branch at a single `{function_props}` seam (debug session
    /// `cargo-pmcp-deploy-targets`, #13/#16); [`ScaffoldFunction::default`]
    /// renders byte-identically to the template before that seam existed. The
    /// `pmcp-run` branch ignores it: that target merges sizing and
    /// `[environment]` into the synthesized template instead.
    pub(crate) fn render_stack_ts_with(
        &self,
        server_name: &str,
        iam: &crate::deployment::config::IamConfig,
        meta: &StackMetadata,
        function: &ScaffoldFunction,
    ) -> String {
        let iam_block = crate::deployment::render_iam_block(iam);
        // DSTK-02: the JS fallback for mcpServerType (config override or 'custom').
        let server_type_default = meta.server_type_default();
        // DSTK-03: conditional TS line that bakes mcp:snapshotBaked into the
        // metadata object; "" when not opted in → byte-identical output.
        let snapshot_baked_block = if meta.snapshot_baked_enabled() {
            "\n    metadata['mcp:snapshotBaked'] = this.node.tryGetContext('mcp:snapshotBaked') || 'true';"
        } else {
            ""
        };
        // DSTK-02/03 (aws-lambda): the aws-lambda template has no metadata block
        // by default. Inject one ONLY when the operator opted in via `[metadata]`,
        // so non-opting servers' output is byte-identical. Unlike pmcp-run (which
        // reaches the template via CDK synth context), `cdk deploy` on aws-lambda
        // passes no `-c` flags (see run_cdk_deploy), so the literals are baked
        // directly here from the config carrier.
        let aws_metadata_block = render_aws_lambda_metadata_block(meta);
        let function_props = function.render_cdk_props();

        // For pmcp-run target: Lambda-only stack (no API Gateway)
        // The shared pmcp.run API Gateway handles all routing
        if self.target_type == "pmcp-run" {
            return format!(
                r#"import * as cdk from 'aws-cdk-lib';
import * as lambda from 'aws-cdk-lib/aws-lambda';
import * as logs from 'aws-cdk-lib/aws-logs';
import * as iam from 'aws-cdk-lib/aws-iam';
import {{ Construct }} from 'constructs';

/**
 * MCP Server Stack for pmcp.run deployment
 *
 * This stack deploys only the Lambda function. The API Gateway is managed
 * by the shared pmcp.run infrastructure at https://api.pmcp.run/{{serverId}}/mcp
 */
export class McpServerStack extends cdk.Stack {{
  constructor(scope: Construct, id: string, props?: cdk.StackProps) {{
    super(scope, id, props);

    // ========================================================================
    // MCP METADATA (for pmcp.run platform enrichment)
    // Read from CDK context, passed by `cargo pmcp deploy`
    // Platforms read this metadata to provision secrets, add IAM, etc.
    // ========================================================================
    const mcpVersion = this.node.tryGetContext('mcp:version') || '1.0';
    const mcpServerType = this.node.tryGetContext('mcp:serverType') || '{server_type_default}';
    const mcpServerId = this.node.tryGetContext('mcp:serverId');
    const mcpTemplateId = this.node.tryGetContext('mcp:templateId');
    const mcpTemplateVersion = this.node.tryGetContext('mcp:templateVersion');
    const mcpResources = this.node.tryGetContext('mcp:resources');
    const mcpCapabilities = this.node.tryGetContext('mcp:capabilities');

    // Set CloudFormation template metadata
    // This is ignored by vanilla CloudFormation but read by pmcp.run
    const metadata: Record<string, any> = {{
      'mcp:version': mcpVersion,
      'mcp:serverType': mcpServerType,
    }};
    if (mcpServerId) metadata['mcp:serverId'] = mcpServerId;
    if (mcpTemplateId) metadata['mcp:templateId'] = mcpTemplateId;
    if (mcpTemplateVersion) metadata['mcp:templateVersion'] = mcpTemplateVersion;
    if (mcpResources) {{
      try {{
        metadata['mcp:resources'] = typeof mcpResources === 'string'
          ? JSON.parse(mcpResources)
          : mcpResources;
      }} catch (e) {{
        metadata['mcp:resources'] = mcpResources;
      }}
    }}
    if (mcpCapabilities) {{
      try {{
        metadata['mcp:capabilities'] = typeof mcpCapabilities === 'string'
          ? JSON.parse(mcpCapabilities)
          : mcpCapabilities;
      }} catch (e) {{
        metadata['mcp:capabilities'] = mcpCapabilities;
      }}
    }}{snapshot_baked_block}
    this.templateOptions.metadata = metadata;

    // Get configuration from context or environment
    // These can be overridden via CDK context: -c serverId=myserver
    const serverId = this.node.tryGetContext('serverId') || '{server_name}';
    const organizationId = this.node.tryGetContext('organizationId') || process.env.PMCP_ORGANIZATION_ID || 'default-org';
    const mcpServersTable = this.node.tryGetContext('mcpServersTable') || process.env.MCP_SERVERS_TABLE || 'McpServer';

    // Cost allocation tags — propagate to all resources in this stack
    cdk.Tags.of(this).add('project', 'hosting');
    cdk.Tags.of(this).add('service', serverId);
    cdk.Tags.of(this).add('managed-by', 'pmcp');
    cdk.Tags.of(this).add('target', 'pmcp-run');

    // Lambda function (ARM64 for better price/performance)
    const mcpFunction = new lambda.Function(this, 'McpFunction', {{
      functionName: serverId,
      runtime: lambda.Runtime.PROVIDED_AL2023,
      handler: 'bootstrap',
      code: lambda.Code.fromAsset('.build'),
      architecture: lambda.Architecture.ARM_64,
      memorySize: 256,
      timeout: cdk.Duration.seconds(30),
      environment: {{
        RUST_LOG: 'info',
        // Composition configuration for domain servers calling foundation servers
        PMCP_ORGANIZATION_ID: organizationId,
        PMCP_SERVER_ID: serverId,
        MCP_SERVERS_TABLE: mcpServersTable,
      }},
      tracing: lambda.Tracing.ACTIVE,
      // Structured JSON logging so CloudWatch correctly parses log levels
      loggingFormat: lambda.LoggingFormat.JSON,
    }});

    // Log group with 7-day retention (cost optimization)
    new logs.LogGroup(this, 'LogGroup', {{
      logGroupName: `/aws/lambda/${{mcpFunction.functionName}}`,
      retention: logs.RetentionDays.ONE_WEEK,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
    }});

    // IAM permissions for domain server composition
    // These permissions allow domain servers to call foundation servers via Lambda
    // 1. Read from DynamoDB McpServer table to discover foundation servers
    mcpFunction.addToRolePolicy(new iam.PolicyStatement({{
      effect: iam.Effect.ALLOW,
      actions: [
        'dynamodb:GetItem',
        'dynamodb:Query',
      ],
      resources: [
        `arn:aws:dynamodb:${{this.region}}:${{this.account}}:table/${{mcpServersTable}}`,
        `arn:aws:dynamodb:${{this.region}}:${{this.account}}:table/${{mcpServersTable}}/*`,
      ],
    }}));

    // 2. Invoke other Lambda functions (foundation servers)
    mcpFunction.addToRolePolicy(new iam.PolicyStatement({{
      effect: iam.Effect.ALLOW,
      actions: ['lambda:InvokeFunction'],
      resources: [
        `arn:aws:lambda:${{this.region}}:${{this.account}}:function:*`,
      ],
    }}));{iam_block}

    // Outputs
    new cdk.CfnOutput(this, 'LambdaArn', {{
      value: mcpFunction.functionArn,
      description: 'MCP Server Lambda ARN',
    }});

    new cdk.CfnOutput(this, 'LambdaName', {{
      value: mcpFunction.functionName,
      description: 'MCP Server Lambda Name',
    }});

    // ApiUrl output for backward compatibility with pmcp.run workflow
    // The actual URL is constructed from serverId: https://api.pmcp.run/{{serverId}}/mcp
    // This placeholder is used until pmcp.run workflow is updated to use LambdaArn
    new cdk.CfnOutput(this, 'ApiUrl', {{
      value: 'https://api.pmcp.run/{{use-deployment-id}}/mcp',
      description: 'MCP endpoint (construct from deployment ID)',
    }});

    new cdk.CfnOutput(this, 'DashboardUrl', {{
      value: `https://console.aws.amazon.com/cloudwatch/home?region=${{this.region}}`,
      description: 'CloudWatch Console',
    }});

    new cdk.CfnOutput(this, 'McpRoleArn', {{
      value: mcpFunction.role!.roleArn,
      description: 'MCP Server Lambda execution role ARN (stable export for downstream stacks)',
      exportName: `pmcp-${{serverId}}-McpRoleArn`,
    }});
  }}
}}
"#
            );
        }

        // For aws-lambda target: Full stack with API Gateway
        format!(
            r#"import * as cdk from 'aws-cdk-lib';
import * as lambda from 'aws-cdk-lib/aws-lambda';
import * as apigatewayv2 from 'aws-cdk-lib/aws-apigatewayv2';
import * as logs from 'aws-cdk-lib/aws-logs';
import * as iam from 'aws-cdk-lib/aws-iam';
import {{ Construct }} from 'constructs';

export class McpServerStack extends cdk.Stack {{
  constructor(scope: Construct, id: string, props?: cdk.StackProps) {{
    super(scope, id, props);
{aws_metadata_block}
    const serverName = '{server_name}';

    // Cost allocation tags — propagate to all resources in this stack
    cdk.Tags.of(this).add('project', serverName);
    cdk.Tags.of(this).add('service', serverName);
    cdk.Tags.of(this).add('managed-by', 'pmcp');
    cdk.Tags.of(this).add('target', 'aws-lambda');

    // Lambda function (ARM64 for better price/performance)
    const mcpFunction = new lambda.Function(this, 'McpFunction', {{
      functionName: serverName,
      runtime: lambda.Runtime.PROVIDED_AL2023,
      handler: 'bootstrap',
      code: lambda.Code.fromAsset('.build'),
      architecture: lambda.Architecture.ARM_64,
{function_props}
      tracing: lambda.Tracing.ACTIVE,
      // Structured JSON logging so CloudWatch correctly parses log levels
      loggingFormat: lambda.LoggingFormat.JSON,
    }});

    // Log group
    new logs.LogGroup(this, 'LogGroup', {{
      logGroupName: `/aws/lambda/${{mcpFunction.functionName}}`,
      retention: logs.RetentionDays.ONE_MONTH,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
    }});

    // HTTP API
    const httpApi = new apigatewayv2.HttpApi(this, 'HttpApi', {{
      apiName: '{server_name}',
      description: 'MCP Server HTTP API',
      corsPreflight: {{
        allowOrigins: ['*'],
        allowMethods: [
          apigatewayv2.CorsHttpMethod.GET,
          apigatewayv2.CorsHttpMethod.POST,
          apigatewayv2.CorsHttpMethod.OPTIONS,
        ],
        allowHeaders: ['*'],
      }},
    }});

    // Lambda integration
    const integration = new apigatewayv2.CfnIntegration(this, 'Integration', {{
      apiId: httpApi.apiId,
      integrationType: 'AWS_PROXY',
      integrationUri: mcpFunction.functionArn,
      payloadFormatVersion: '2.0',
    }});

    // Route
    new apigatewayv2.CfnRoute(this, 'Route', {{
      apiId: httpApi.apiId,
      routeKey: 'POST /{{proxy+}}',
      target: `integrations/${{integration.ref}}`,
    }});

    // Permission for API Gateway to invoke Lambda
    mcpFunction.addPermission('ApiGatewayInvoke', {{
      principal: new cdk.aws_iam.ServicePrincipal('apigateway.amazonaws.com'),
      sourceArn: `arn:aws:execute-api:${{this.region}}:${{this.account}}:${{httpApi.apiId}}/*/*`,
    }});{iam_block}

    // Outputs
    new cdk.CfnOutput(this, 'ApiUrl', {{
      value: httpApi.apiEndpoint || '',
      description: 'MCP Server API URL',
    }});

    new cdk.CfnOutput(this, 'LambdaArn', {{
      value: mcpFunction.functionArn,
      description: 'MCP Server Lambda ARN',
    }});

    new cdk.CfnOutput(this, 'DashboardUrl', {{
      value: `https://console.aws.amazon.com/cloudwatch/home?region=${{this.region}}`,
      description: 'CloudWatch Console',
    }});

    new cdk.CfnOutput(this, 'McpRoleArn', {{
      value: mcpFunction.role!.roleArn,
      description: 'MCP Server Lambda execution role ARN (stable export for downstream stacks)',
      exportName: `pmcp-${{serverName}}-McpRoleArn`,
    }});
  }}
}}
"#
        )
    }

    fn create_constructs(&self, deploy_dir: &PathBuf) -> Result<()> {
        let constructs_dir = deploy_dir.join("lib/constructs");
        std::fs::create_dir_all(&constructs_dir)?;

        // Placeholder files for future constructs
        std::fs::write(constructs_dir.join(".gitkeep"), "")?;

        Ok(())
    }

    /// `[package] name` of the project root's Cargo.toml, if it has one.
    fn root_package_name(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.project_root.join("Cargo.toml")).ok()?;
        let cargo_toml: toml::Value = toml::from_str(&text).ok()?;
        cargo_toml
            .get("package")?
            .get("name")?
            .as_str()
            .map(str::to_string)
    }

    /// Find an existing Lambda wrapper package in the workspace.
    /// Returns the first *-lambda package that has a 'bootstrap' binary.
    fn find_existing_lambda_wrapper(
        &self,
    ) -> Result<Option<crate::deployment::naming::BinaryInfo>> {
        let binaries = crate::deployment::naming::detect_workspace_binaries(&self.project_root)?;

        // Look for any Lambda wrapper package (ends with -lambda) that has the bootstrap binary
        for binary in binaries {
            if binary.binary_name == "bootstrap" && binary.package_name.ends_with("-lambda") {
                return Ok(Some(binary));
            }
        }

        Ok(None)
    }

    fn create_lambda_wrapper(&self, server_name: &str) -> Result<()> {
        let new_package_name = format!("{}-lambda", server_name);
        let new_binary_name = "bootstrap";

        // Check if target Lambda wrapper package already exists
        let lambda_wrapper_dir = self.project_root.join(&new_package_name);
        if lambda_wrapper_dir.exists() {
            println!(
                "   ℹ️  Lambda wrapper '{}' already exists, skipping creation",
                new_package_name
            );
            return Ok(());
        }

        // The project root may itself be the `<server>-lambda` package: the
        // default server name is the package name with `-lambda` stripped.
        // Creating a wrapper package of the same name would break the build.
        if self.root_package_name().as_deref() == Some(new_package_name.as_str()) {
            println!(
                "   ℹ️  The project package '{}' is the Lambda package, skipping wrapper creation",
                new_package_name
            );
            return Ok(());
        }

        // Check for existing compatible Lambda wrapper (any *-lambda package with bootstrap binary)
        // This handles the case where the project was created with a different naming convention
        if let Some(existing) = self.find_existing_lambda_wrapper()? {
            println!(
                "   ℹ️  Found existing Lambda wrapper '{}' with 'bootstrap' binary",
                existing.package_name
            );
            println!("   ℹ️  Skipping new Lambda wrapper creation - using existing wrapper");
            println!(
                "   💡 To use this wrapper, ensure it references 'mcp-{}-core'",
                server_name
            );
            return Ok(());
        }

        // Check for binary name conflicts before creating package
        if let Some(existing) = crate::deployment::would_conflict(
            &self.project_root,
            new_binary_name,
            &new_package_name,
        )? {
            // Only error if the conflicting package is not a Lambda wrapper
            // (should not happen given the check above, but be defensive)
            if !existing.package_name.ends_with("-lambda") {
                crate::deployment::naming::print_conflict_warning(
                    &existing,
                    new_binary_name,
                    &new_package_name,
                );
                anyhow::bail!(
                    "Cannot create deployment: binary name '{}' conflicts with existing package '{}'",
                    new_binary_name,
                    existing.package_name
                );
            }
        }

        // Create a Lambda-specific binary wrapper
        let lambda_server_dir = self.project_root.join(&new_package_name);
        std::fs::create_dir_all(lambda_server_dir.join("src"))?;

        // Read workspace Cargo.toml to get pmcp dependency
        let workspace_cargo = self.project_root.join("Cargo.toml");
        let workspace_toml_str = std::fs::read_to_string(&workspace_cargo)?;
        let workspace_toml: toml::Value = toml::from_str(&workspace_toml_str)?;

        // The wrapper inherits pmcp from workspace.dependencies
        workspace_toml
            .get("workspace")
            .and_then(|w| w.get("dependencies"))
            .and_then(|d| d.get("pmcp"))
            .ok_or_else(|| anyhow::anyhow!("pmcp dependency not found in workspace"))?;

        // Auto-detect workspace directory structure (core-workspace vs crates)
        let core_workspace_dir = if self.project_root.join("core-workspace").exists() {
            "core-workspace"
        } else {
            "crates"
        };

        let server_common_path = if self.project_root.join("crates/server-common").exists() {
            "../crates/server-common"
        } else if self
            .project_root
            .join("core-workspace/server-common")
            .exists()
        {
            "../core-workspace/server-common"
        } else {
            // server-common might not exist in new projects
            ""
        };

        // Create Cargo.toml for Lambda wrapper
        let cargo_toml = if !server_common_path.is_empty() {
            format!(
                r#"[package]
name = "{}-lambda"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "bootstrap"
# ⚠️  REQUIRED: AWS Lambda Custom Runtime API requires this exact name
# This is a platform requirement and cannot be changed.
# See: https://docs.aws.amazon.com/lambda/latest/dg/runtimes-custom.html
path = "src/main.rs"

[dependencies]
mcp-{}-core = {{ path = "../{}/mcp-{}-core" }}
server-common = {{ path = "{}" }}
pmcp = {{ workspace = true }}

# Lambda runtime
lambda_http = "0.13"
tokio = {{ version = "1", features = ["full"] }}
reqwest = {{ version = "0.13", default-features = false, features = ["json", "rustls"] }}
once_cell = "1.19"

# Serialization
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"

# Logging
tracing = "0.1"
tracing-subscriber = {{ version = "0.3", features = ["env-filter"] }}

# Error handling
anyhow = "1"
"#,
                server_name, server_name, core_workspace_dir, server_name, server_common_path
            )
        } else {
            // No server-common dependency
            format!(
                r#"[package]
name = "{}-lambda"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "bootstrap"
# ⚠️  REQUIRED: AWS Lambda Custom Runtime API requires this exact name
# This is a platform requirement and cannot be changed.
# See: https://docs.aws.amazon.com/lambda/latest/dg/runtimes-custom.html
path = "src/main.rs"

[dependencies]
mcp-{}-core = {{ path = "../{}/mcp-{}-core" }}
pmcp = {{ workspace = true }}

# Lambda runtime
lambda_http = "0.13"
tokio = {{ version = "1", features = ["full"] }}
reqwest = {{ version = "0.13", default-features = false, features = ["json", "rustls"] }}
once_cell = "1.19"

# Serialization
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"

# Logging
tracing = "0.1"
tracing-subscriber = {{ version = "0.3", features = ["env-filter"] }}

# Error handling
anyhow = "1"
"#,
                server_name, server_name, core_workspace_dir, server_name
            )
        };

        std::fs::write(lambda_server_dir.join("Cargo.toml"), cargo_toml)?;

        // Only the pmcp-run stack has no public endpoint of its own: every
        // request comes through the platform's proxy, which strips and then
        // sets the `X-PMCP-*` identity headers. Anywhere else the client is
        // the one setting them.
        let behind_trusted_proxy = self.target_type == "pmcp-run";
        let trust_identity = if behind_trusted_proxy {
            "\n        // pmcp.run's proxy is the only caller and it vets these headers.\n        // Needs pmcp 2.27 or later.\n        .map(pmcp::Server::with_trusted_proxy_identity_headers)"
        } else {
            ""
        };
        let drop_identity = if behind_trusted_proxy {
            ""
        } else {
            "\n            // Identity headers are for a trusted proxy to set, never the client.\n            if name.as_str().to_ascii_lowercase().starts_with(\"x-pmcp-\") { continue; }"
        };

        // Create main.rs with Lambda runtime wrapper
        let main_rs = format!(
            r#"//! Lambda wrapper for {server_name} MCP Server
//!
//! This binary wraps the MCP server for AWS Lambda deployment.
//! It uses the lambda_http runtime and runs the MCP HTTP server as a background task,
//! proxying Lambda requests to it.

use lambda_http::{{run, service_fn, Body, Error, Request, Response}};
use once_cell::sync::OnceCell;
use reqwest::Client;
use tracing_subscriber::EnvFilter;
use std::net::SocketAddr;

static BASE_URL: OnceCell<String> = OnceCell::new();
static HTTP: OnceCell<Client> = OnceCell::new();

/// Build the MCP server
async fn build_server() -> pmcp::Result<pmcp::Server> {{
    mcp_{server_name_underscore}_core::build_{server_name_underscore}_server(){trust_identity}
}}

/// Start the HTTP server in the background and return the bound address
async fn start_http_in_background(default_port: u16, server_name: &str) -> pmcp::Result<SocketAddr> {{
    let server = build_server().await?;
    let server = std::sync::Arc::new(server);

    // Resolve bind host and port
    let port = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(default_port);

    let host = std::env::var("MCP_HTTP_HOST")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| "127.0.0.1".parse().unwrap());

    let addr = SocketAddr::new(host, port);

    // Create and start HTTP server
    let config = pmcp::server::streamable_http_server::StreamableHttpServerConfig {{
        session_id_generator: None,
        enable_json_response: true,
        event_store: None,
        on_session_initialized: None,
        on_session_closed: None,
        http_middleware: None,
        ..Default::default()
    }};

    let http_server = pmcp::server::streamable_http_server::StreamableHttpServer::with_config_concurrent(
        addr,
        server,
        config,
    );

    let (bound, handle) = http_server.start().await?;
    tracing::info!("{{}}: MCP Server started on {{}}", server_name, bound);

    // Spawn server task
    tokio::spawn(async move {{
        if let Err(e) = handle.await {{
            tracing::error!("HTTP server error: {{}}", e);
        }}
    }});

    Ok(bound)
}}

/// Ensure the background server is started once
async fn ensure_server_started() -> Result<String, Error> {{
    if let Some(url) = BASE_URL.get() {{
        return Ok(url.clone());
    }}

    // Prefer 127.0.0.1 binding for Lambda runtime
    std::env::set_var("MCP_HTTP_HOST", std::env::var("MCP_HTTP_HOST").unwrap_or_else(|_| "127.0.0.1".into()));

    // Default port for Lambda sidecar
    let bound = start_http_in_background(8080, "{server_name}")
        .await
        .map_err(|e| lambda_http::Error::from(e.to_string()))?;

    let base = format!("http://{{}}", bound);
    let _ = BASE_URL.set(base.clone());
    let _ = HTTP.set(Client::builder().build().unwrap());
    Ok(base)
}}

/// Lambda handler that proxies to background HTTP server
async fn handler(event: Request) -> Result<Response<Body>, Error> {{
    let method = event.method().clone();
    let path_q = event.uri().path_and_query().map(|pq| pq.as_str().to_string()).unwrap_or("/".to_string());

    let internal_path = if path_q.is_empty() {{ "/" }} else {{ path_q.as_str() }};

    // Health check for GET requests
    if method.as_str() == "GET" {{
        let body = serde_json::json!({{
            "ok": true,
            "server": "{server_name}",
            "message": "{server_name} MCP Server. POST JSON-RPC to '/' for MCP requests."
        }}).to_string();
        return Ok(
            Response::builder()
                .status(200)
                .header("content-type", "application/json")
                .header("access-control-allow-origin", "*")
                .body(Body::Text(body))
                .unwrap(),
        );
    }}

    // CORS preflight
    if method.as_str() == "OPTIONS" {{
        return Ok(
            Response::builder()
                .status(200)
                .header("access-control-allow-origin", "*")
                .header("access-control-allow-methods", "POST, OPTIONS, GET")
                .header(
                    "access-control-allow-headers",
                    "content-type, accept, authorization, mcp-session-id, mcp-protocol-version, mcp-method, mcp-name, last-event-id",
                )
                .body(Body::Empty)
                .unwrap(),
        );
    }}

    let base = ensure_server_started().await?;
    let client = HTTP.get().expect("client");

    // Map Lambda request to local HTTP request
    let url = format!("{{}}{{}}", base, internal_path);

    // Convert lambda_http Method to reqwest Method
    let reqwest_method = reqwest::Method::from_bytes(method.as_str().as_bytes())
        .map_err(|e| lambda_http::Error::from(e.to_string()))?;

    let mut req = client.request(reqwest_method, &url);

    // Copy headers
    for (name, value) in event.headers() {{
        if let Ok(val) = value.to_str() {{
            if name.as_str().eq_ignore_ascii_case("host") {{ continue; }}{drop_identity}
            req = req.header(name.as_str(), val);
        }}
    }}

    // Copy body
    let body_bytes = match event.body() {{
        Body::Empty => Vec::new(),
        Body::Text(s) => s.as_bytes().to_vec(),
        Body::Binary(b) => b.clone(),
    }};

    req = req.body(body_bytes);

    // Forward request
    let resp = req.send().await.map_err(|e| lambda_http::Error::from(e.to_string()))?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.bytes().await.map_err(|e| lambda_http::Error::from(e.to_string()))?;

    // Build response
    let mut builder = Response::builder().status(status.as_u16());
    builder = builder.header("access-control-allow-origin", "*");

    for (name, value) in headers.iter() {{
        if let Ok(val) = value.to_str() {{
            if name.as_str().eq_ignore_ascii_case("transfer-encoding") ||
               name.as_str().eq_ignore_ascii_case("content-length") {{ continue; }}
            builder = builder.header(name.as_str(), val);
        }}
    }}

    Ok(builder.body(Body::Binary(bytes.to_vec())).unwrap())
}}

#[tokio::main]
async fn main() -> Result<(), Error> {{
    // Initialize logging for Lambda
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_ansi(false)  // Clean CloudWatch logs
        .try_init();

    run(service_fn(handler)).await
}}
"#,
            server_name = server_name,
            server_name_underscore = server_name.replace("-", "_")
        );

        std::fs::write(lambda_server_dir.join("src/main.rs"), main_rs)?;

        // Create README with binary naming explanation
        self.create_lambda_readme(&lambda_server_dir, server_name)?;

        // Add to workspace members
        self.add_to_workspace(format!("{}-lambda", server_name))?;

        Ok(())
    }

    fn create_lambda_readme(&self, lambda_dir: &std::path::Path, server_name: &str) -> Result<()> {
        let readme = format!(
            r#"# {server_name} Lambda Deployment

This package deploys {server_name} MCP Server to AWS Lambda.

## Binary Naming

**Binary Name**: `bootstrap`

**Platform Requirement**: ✅ **REQUIRED BY AWS LAMBDA**

AWS Lambda Custom Runtime API requires the binary to be named exactly `bootstrap`.
This is a hard platform requirement and cannot be changed. The Lambda service looks for
an executable named `bootstrap` in the deployment package.

**Reference**: [AWS Lambda Custom Runtime](https://docs.aws.amazon.com/lambda/latest/dg/runtimes-custom.html)

### Why This Matters

In Cargo workspaces, all binary names must be unique across packages. This means:

- ✅ This package uses `bootstrap` (required by AWS Lambda)
- ✅ Your standalone server should use a different name (e.g., `{server_name}-server`)
- ✅ Other deployment targets should use unique names (e.g., `{server_name}-cloudrun`)

If you see a binary naming conflict, see: `cargo-pmcp/docs/BINARY_NAMING_CONVENTIONS.md`

## Running Locally

```bash
# Run the Lambda handler locally (for testing)
cargo run --bin bootstrap

# With environment variables
RUST_LOG=debug cargo run --bin bootstrap
```

## Building for Deployment

```bash
# Build for Lambda (ARM64)
cargo build --release --target aarch64-unknown-linux-musl --bin bootstrap

# Or use cargo-lambda
cargo lambda build --release --bin bootstrap

# Or use cargo-pmcp
cargo pmcp deploy --target-type aws-lambda
```

## Deployment

```bash
# Deploy to AWS Lambda
cargo pmcp deploy --target-type aws-lambda

# View outputs
cargo pmcp deploy outputs

# View logs
cargo pmcp deploy logs --tail
```

## Environment Variables

- `RUST_LOG` - Logging level (default: `info`)
- `MCP_HTTP_HOST` - Internal HTTP host (default: `127.0.0.1`)
- `PORT` - Internal HTTP port (default: `8080`)

## Architecture

This Lambda handler:
1. Starts the MCP server as a background HTTP server on localhost
2. Proxies Lambda requests to the local HTTP server
3. Returns HTTP responses back to API Gateway

This architecture allows:
- ✅ Use the same MCP server code for Lambda and standalone deployments
- ✅ Simple testing with `cargo run --bin bootstrap`
- ✅ Efficient cold starts (server initialization happens once)
- ✅ Full MCP protocol support via HTTP transport

## Other Deployment Targets

If you need to deploy to multiple platforms:

- **AWS Lambda**: This package (`bootstrap` binary)
- **Google Cloud Run**: Use `cargo pmcp deploy init --target-type google-cloud-run`
- **Standalone**: Run `{server_name}-server` directly

Each deployment target uses a unique binary name to avoid conflicts.

## Troubleshooting

### Error: "Cannot start a runtime from within a runtime"

This error occurs when using blocking async operations (`block_on()`) inside a `#[tokio::main]` function.

**Solution**: Make all functions `async` and use `.await` instead of `Runtime::new()?.block_on()`.

### Error: "multiple binaries with the same name"

This means another package in your workspace is also trying to use the `bootstrap` binary name.

**Solution**: See `cargo-pmcp/docs/BINARY_NAMING_CONVENTIONS.md` for guidance on resolving conflicts.

### Lambda times out on first request

Cold starts can take a few seconds. Consider:
- Increasing Lambda timeout (default: 30s)
- Using provisioned concurrency
- Optimizing server initialization

## Learn More

- [AWS Lambda Documentation](https://docs.aws.amazon.com/lambda/)
- [cargo-pmcp Documentation](../../cargo-pmcp/README.md)
- [Binary Naming Conventions](../../cargo-pmcp/docs/BINARY_NAMING_CONVENTIONS.md)
"#,
            server_name = server_name
        );

        std::fs::write(lambda_dir.join("README.md"), readme)?;

        Ok(())
    }

    fn add_to_workspace(&self, member: String) -> Result<()> {
        let cargo_toml_path = self.project_root.join("Cargo.toml");
        let cargo_toml_str = std::fs::read_to_string(&cargo_toml_path)?;

        // Check if already a member
        if cargo_toml_str.contains(&format!("\"{}\"", member)) {
            return Ok(());
        }

        let mut cargo_toml: toml::Value = toml::from_str(&cargo_toml_str)?;

        if let Some(workspace) = cargo_toml.get_mut("workspace") {
            if let Some(members) = workspace.get_mut("members").and_then(|m| m.as_array_mut()) {
                members.push(toml::Value::String(member));
            }
        }

        let new_content = toml::to_string(&cargo_toml)?;
        std::fs::write(&cargo_toml_path, new_content)?;

        Ok(())
    }

    /// Create CDK stack with OAuth (Cognito + Lambda Authorizer)
    fn create_oauth_stack_ts(&self, deploy_dir: &PathBuf, server_name: &str) -> Result<()> {
        let lib_dir = deploy_dir.join("lib");
        std::fs::create_dir_all(&lib_dir)?;

        let user_pool_name = self
            .oauth_options
            .cognito_pool_name
            .clone()
            .unwrap_or_else(|| format!("{}-users", server_name));

        // CDK stack with Cognito OAuth support
        let stack_ts = format!(
            r#"import * as cdk from 'aws-cdk-lib';
import * as lambda from 'aws-cdk-lib/aws-lambda';
import * as apigatewayv2 from 'aws-cdk-lib/aws-apigatewayv2';
import * as logs from 'aws-cdk-lib/aws-logs';
import * as cognito from 'aws-cdk-lib/aws-cognito';
import * as dynamodb from 'aws-cdk-lib/aws-dynamodb';
import {{ Construct }} from 'constructs';

export class McpServerStack extends cdk.Stack {{
  constructor(scope: Construct, id: string, props?: cdk.StackProps) {{
    super(scope, id, props);

    const serverName = '{server_name}';

    // Cost allocation tags — propagate to all resources in this stack
    cdk.Tags.of(this).add('project', serverName);
    cdk.Tags.of(this).add('service', serverName);
    cdk.Tags.of(this).add('managed-by', 'pmcp');
    cdk.Tags.of(this).add('target', 'aws-lambda');
    cdk.Tags.of(this).add('component', 'oauth');

    // ═══════════════════════════════════════════════════════════════════════
    // Cognito User Pool for OAuth
    // ═══════════════════════════════════════════════════════════════════════
    const userPool = new cognito.UserPool(this, 'UserPool', {{
      userPoolName: '{user_pool_name}',
      selfSignUpEnabled: true,
      signInAliases: {{ email: true }},
      autoVerify: {{ email: true }},
      passwordPolicy: {{
        minLength: 8,
        requireDigits: true,
        requireLowercase: true,
        requireUppercase: false,
        requireSymbols: false,
      }},
      accountRecovery: cognito.AccountRecovery.EMAIL_ONLY,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
    }});

    // Resource Server for MCP scopes
    const resourceServer = new cognito.UserPoolResourceServer(this, 'ResourceServer', {{
      userPool,
      identifier: 'mcp',
      scopes: [
        {{ scopeName: 'read', scopeDescription: 'Read access to MCP tools and resources' }},
        {{ scopeName: 'write', scopeDescription: 'Write access to MCP tools' }},
      ],
    }});

    // User Pool Domain (for hosted UI)
    // Cognito domain requirements: 1-63 chars, lowercase alphanumeric + hyphens, no leading/trailing hyphens
    // Domains must be globally unique across ALL AWS accounts
    const domainPrefix = `${{serverName}}-${{this.account.slice(-8)}}`;
    const userPoolDomain = new cognito.CfnUserPoolDomain(this, 'UserPoolDomain', {{
      domain: domainPrefix,
      userPoolId: userPool.userPoolId,
    }});
    // Ensure domain is created after user pool
    userPoolDomain.node.addDependency(userPool);

    // ═══════════════════════════════════════════════════════════════════════
    // DynamoDB table for Dynamic Client Registration
    // ═══════════════════════════════════════════════════════════════════════
    const clientsTable = new dynamodb.Table(this, 'ClientsTable', {{
      tableName: `${{serverName}}-oauth-clients`,
      partitionKey: {{ name: 'client_id', type: dynamodb.AttributeType.STRING }},
      billingMode: dynamodb.BillingMode.PAY_PER_REQUEST,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
      pointInTimeRecoverySpecification: {{ pointInTimeRecoveryEnabled: true }},
    }});

    // ═══════════════════════════════════════════════════════════════════════
    // MCP Server Lambda
    // ═══════════════════════════════════════════════════════════════════════
    const mcpFunction = new lambda.Function(this, 'McpFunction', {{
      functionName: serverName,
      runtime: lambda.Runtime.PROVIDED_AL2023,
      handler: 'bootstrap',
      code: lambda.Code.fromAsset('.build'),
      architecture: lambda.Architecture.ARM_64,
      memorySize: 512,
      timeout: cdk.Duration.seconds(30),
      environment: {{
        RUST_LOG: 'info',
        COGNITO_USER_POOL_ID: userPool.userPoolId,
        COGNITO_REGION: this.region,
      }},
      tracing: lambda.Tracing.ACTIVE,
      // Structured JSON logging so CloudWatch correctly parses log levels
      loggingFormat: lambda.LoggingFormat.JSON,
    }});

    // Log group for MCP server
    new logs.LogGroup(this, 'McpLogGroup', {{
      logGroupName: `/aws/lambda/${{mcpFunction.functionName}}`,
      retention: logs.RetentionDays.ONE_MONTH,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
    }});

    // ═══════════════════════════════════════════════════════════════════════
    // OAuth Proxy Lambda (handles /oauth2/* endpoints)
    // ═══════════════════════════════════════════════════════════════════════
    const oauthProxyFunction = new lambda.Function(this, 'OAuthProxyFunction', {{
      functionName: `${{serverName}}-oauth-proxy`,
      runtime: lambda.Runtime.PROVIDED_AL2023,
      handler: 'bootstrap',
      code: lambda.Code.fromAsset('.build-oauth-proxy'),
      architecture: lambda.Architecture.ARM_64,
      memorySize: 256,
      timeout: cdk.Duration.seconds(30),
      environment: {{
        RUST_LOG: 'info',
        COGNITO_USER_POOL_ID: userPool.userPoolId,
        COGNITO_REGION: this.region,
        DCR_TABLE_NAME: clientsTable.tableName,
      }},
      loggingFormat: lambda.LoggingFormat.JSON,
    }});

    // OAuth proxy needs access to Cognito and DynamoDB
    clientsTable.grantReadWriteData(oauthProxyFunction);
    oauthProxyFunction.addToRolePolicy(new cdk.aws_iam.PolicyStatement({{
      actions: [
        'cognito-idp:CreateUserPoolClient',
        'cognito-idp:DescribeUserPoolClient',
        'cognito-idp:DeleteUserPoolClient',
        'cognito-idp:ListUserPoolClients',
      ],
      resources: [userPool.userPoolArn],
    }}));

    // Log group for OAuth proxy
    new logs.LogGroup(this, 'OAuthProxyLogGroup', {{
      logGroupName: `/aws/lambda/${{oauthProxyFunction.functionName}}`,
      retention: logs.RetentionDays.ONE_MONTH,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
    }});

    // ═══════════════════════════════════════════════════════════════════════
    // Token Validator Lambda Authorizer
    // ═══════════════════════════════════════════════════════════════════════
    const authorizerFunction = new lambda.Function(this, 'AuthorizerFunction', {{
      functionName: `${{serverName}}-authorizer`,
      runtime: lambda.Runtime.PROVIDED_AL2023,
      handler: 'bootstrap',
      code: lambda.Code.fromAsset('.build-authorizer'),
      architecture: lambda.Architecture.ARM_64,
      memorySize: 256,
      timeout: cdk.Duration.seconds(10),
      environment: {{
        RUST_LOG: 'info',
        COGNITO_USER_POOL_ID: userPool.userPoolId,
        COGNITO_REGION: this.region,
      }},
      loggingFormat: lambda.LoggingFormat.JSON,
    }});

    // Log group for authorizer
    new logs.LogGroup(this, 'AuthorizerLogGroup', {{
      logGroupName: `/aws/lambda/${{authorizerFunction.functionName}}`,
      retention: logs.RetentionDays.ONE_MONTH,
      removalPolicy: cdk.RemovalPolicy.DESTROY,
    }});

    // ═══════════════════════════════════════════════════════════════════════
    // HTTP API with OAuth routes
    // ═══════════════════════════════════════════════════════════════════════
    const httpApi = new apigatewayv2.HttpApi(this, 'HttpApi', {{
      apiName: serverName,
      description: 'MCP Server HTTP API with OAuth',
      corsPreflight: {{
        allowOrigins: ['*'],
        allowMethods: [
          apigatewayv2.CorsHttpMethod.GET,
          apigatewayv2.CorsHttpMethod.POST,
          apigatewayv2.CorsHttpMethod.OPTIONS,
        ],
        allowHeaders: ['*'],
      }},
    }});

    // Lambda Authorizer for protected routes
    const authorizer = new apigatewayv2.CfnAuthorizer(this, 'Authorizer', {{
      apiId: httpApi.apiId,
      authorizerType: 'REQUEST',
      name: `${{serverName}}-authorizer`,
      authorizerUri: `arn:aws:apigateway:${{this.region}}:lambda:path/2015-03-31/functions/${{authorizerFunction.functionArn}}/invocations`,
      authorizerPayloadFormatVersion: '2.0',
      authorizerResultTtlInSeconds: 300,
      identitySource: ['$request.header.Authorization'],
      enableSimpleResponses: true,
    }});

    // Permission for API Gateway to invoke authorizer
    authorizerFunction.addPermission('ApiGatewayInvokeAuthorizer', {{
      principal: new cdk.aws_iam.ServicePrincipal('apigateway.amazonaws.com'),
      sourceArn: `arn:aws:execute-api:${{this.region}}:${{this.account}}:${{httpApi.apiId}}/*/*`,
    }});

    // MCP Server integration (protected)
    const mcpIntegration = new apigatewayv2.CfnIntegration(this, 'McpIntegration', {{
      apiId: httpApi.apiId,
      integrationType: 'AWS_PROXY',
      integrationUri: mcpFunction.functionArn,
      payloadFormatVersion: '2.0',
    }});

    // OAuth Proxy integration (public)
    const oauthIntegration = new apigatewayv2.CfnIntegration(this, 'OAuthIntegration', {{
      apiId: httpApi.apiId,
      integrationType: 'AWS_PROXY',
      integrationUri: oauthProxyFunction.functionArn,
      payloadFormatVersion: '2.0',
    }});

    // Permission for API Gateway to invoke functions
    mcpFunction.addPermission('ApiGatewayInvokeMcp', {{
      principal: new cdk.aws_iam.ServicePrincipal('apigateway.amazonaws.com'),
      sourceArn: `arn:aws:execute-api:${{this.region}}:${{this.account}}:${{httpApi.apiId}}/*/*`,
    }});
    oauthProxyFunction.addPermission('ApiGatewayInvokeOAuth', {{
      principal: new cdk.aws_iam.ServicePrincipal('apigateway.amazonaws.com'),
      sourceArn: `arn:aws:execute-api:${{this.region}}:${{this.account}}:${{httpApi.apiId}}/*/*`,
    }});

    // ═══════════════════════════════════════════════════════════════════════
    // Routes
    // ═══════════════════════════════════════════════════════════════════════

    // OAuth routes (public - no auth required)
    new apigatewayv2.CfnRoute(this, 'OAuthDiscoveryRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'GET /.well-known/{{proxy+}}',
      target: `integrations/${{oauthIntegration.ref}}`,
    }});

    new apigatewayv2.CfnRoute(this, 'OAuthRegisterRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'POST /oauth2/register',
      target: `integrations/${{oauthIntegration.ref}}`,
    }});

    new apigatewayv2.CfnRoute(this, 'OAuthAuthorizeRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'GET /oauth2/authorize',
      target: `integrations/${{oauthIntegration.ref}}`,
    }});

    new apigatewayv2.CfnRoute(this, 'OAuthTokenRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'POST /oauth2/token',
      target: `integrations/${{oauthIntegration.ref}}`,
    }});

    // MCP routes (protected - require valid token)
    new apigatewayv2.CfnRoute(this, 'McpRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'POST /mcp',
      target: `integrations/${{mcpIntegration.ref}}`,
      authorizerId: authorizer.ref,
      authorizationType: 'CUSTOM',
    }});

    new apigatewayv2.CfnRoute(this, 'McpProxyRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'POST /mcp/{{proxy+}}',
      target: `integrations/${{mcpIntegration.ref}}`,
      authorizerId: authorizer.ref,
      authorizationType: 'CUSTOM',
    }});

    // Health check route (public)
    new apigatewayv2.CfnRoute(this, 'HealthRoute', {{
      apiId: httpApi.apiId,
      routeKey: 'GET /',
      target: `integrations/${{mcpIntegration.ref}}`,
    }});

    // ═══════════════════════════════════════════════════════════════════════
    // Outputs
    // ═══════════════════════════════════════════════════════════════════════
    new cdk.CfnOutput(this, 'ApiUrl', {{
      value: httpApi.apiEndpoint || '',
      description: 'MCP Server API URL',
    }});

    new cdk.CfnOutput(this, 'OAuthDiscoveryUrl', {{
      value: `${{httpApi.apiEndpoint}}/.well-known/openid-configuration`,
      description: 'OAuth Discovery URL',
    }});

    new cdk.CfnOutput(this, 'UserPoolId', {{
      value: userPool.userPoolId,
      description: 'Cognito User Pool ID',
    }});

    new cdk.CfnOutput(this, 'UserPoolDomainUrl', {{
      value: `https://${{domainPrefix}}.auth.${{this.region}}.amazoncognito.com`,
      description: 'Cognito Hosted UI Domain',
    }});

    new cdk.CfnOutput(this, 'ClientsTableName', {{
      value: clientsTable.tableName,
      description: 'DynamoDB table for registered OAuth clients',
    }});

    new cdk.CfnOutput(this, 'DashboardUrl', {{
      value: `https://console.aws.amazon.com/cloudwatch/home?region=${{this.region}}`,
      description: 'CloudWatch Console',
    }});
  }}
}}
"#,
            server_name = server_name,
            user_pool_name = user_pool_name
        );

        std::fs::write(lib_dir.join("stack.ts"), stack_ts)?;
        // Deliberately NOT recorded as an unmodified scaffold. `cargo pmcp
        // deploy` regenerates an unmodified stack.ts from
        // `render_stack_ts_for_deploy`, which has no Cognito branch, so a
        // recorded OAuth stack.ts would be replaced by the plain one. Left
        // unrecorded it stays "hand-modified": preserved, and deployed through
        // `npx cdk deploy`, exactly as before. Drop any record an earlier
        // non-OAuth init left behind.
        crate::deployment::scaffold_provenance::forget_stack_ts(&self.project_root)?;

        Ok(())
    }

    fn install_cdk_deps(&self) -> Result<()> {
        print!("📦 Installing CDK dependencies (this may take a minute)...");
        std::io::Write::flush(&mut std::io::stdout())?;

        let deploy_dir = self.project_root.join("deploy");

        let status = Command::new("npm")
            .arg("install")
            .current_dir(&deploy_dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .context("Failed to run npm install")?;

        if !status.success() {
            println!(" ❌");
            anyhow::bail!("npm install failed");
        }

        println!(" ✅");
        Ok(())
    }

    /// Create OAuth Lambda projects (authorizer and proxy) when OAuth is enabled.
    fn create_oauth_lambdas(&self, server_name: &str) -> Result<()> {
        // Get User Pool ID and region for the Lambda templates
        let user_pool_id = self
            .oauth_options
            .cognito_user_pool_id
            .clone()
            .unwrap_or_else(|| format!("${{COGNITO_USER_POOL_ID}}")); // Placeholder for CDK

        let region = &self.region;

        // Create OAuth Proxy Lambda project
        self.create_oauth_proxy_project(server_name, &user_pool_id, region)?;

        // Create Authorizer Lambda project
        self.create_authorizer_project(server_name, &user_pool_id, region)?;

        Ok(())
    }

    fn create_oauth_proxy_project(
        &self,
        server_name: &str,
        user_pool_id: &str,
        region: &str,
    ) -> Result<()> {
        let proxy_dir = self
            .project_root
            .join(format!("{}-oauth-proxy", server_name));
        std::fs::create_dir_all(proxy_dir.join("src"))?;

        // Write Cargo.toml
        let cargo_toml = proxy::get_proxy_cargo_toml(server_name);
        std::fs::write(proxy_dir.join("Cargo.toml"), cargo_toml)?;

        // Write main.rs
        let main_rs = proxy::get_proxy_template(user_pool_id, region, server_name);
        std::fs::write(proxy_dir.join("src/main.rs"), main_rs)?;

        // Add to workspace
        self.add_to_workspace(format!("{}-oauth-proxy", server_name))?;

        Ok(())
    }

    fn create_authorizer_project(
        &self,
        server_name: &str,
        user_pool_id: &str,
        region: &str,
    ) -> Result<()> {
        let authorizer_dir = self
            .project_root
            .join(format!("{}-authorizer", server_name));
        std::fs::create_dir_all(authorizer_dir.join("src"))?;

        // Write Cargo.toml
        let cargo_toml = authorizer::get_authorizer_cargo_toml(server_name);
        std::fs::write(authorizer_dir.join("Cargo.toml"), cargo_toml)?;

        // Write main.rs
        let main_rs = authorizer::get_authorizer_template(user_pool_id, region);
        std::fs::write(authorizer_dir.join("src/main.rs"), main_rs)?;

        // Add to workspace
        self.add_to_workspace(format!("{}-authorizer", server_name))?;

        Ok(())
    }
}

/// The server a workspace holds, read off its member paths. The first rule that
/// any member satisfies wins.
fn server_name_from_members(members: &[&str]) -> Option<String> {
    let names = || {
        members
            .iter()
            .map(|member| member.rsplit('/').next().unwrap_or(member))
    };
    // "crates/hello-server" -> "hello"
    let server = || names().find_map(|name| name.strip_suffix("-server"));
    // "mcp-arithmetics-core" -> "arithmetics" (domain server pattern)
    let core = || {
        let name = names().find(|name| name.starts_with("mcp-") && name.ends_with("-core"))?;
        let inner = name.strip_prefix("mcp-")?.strip_suffix("-core");
        Some(inner.unwrap_or(name))
    };
    // "arithmetics-lambda" -> "arithmetics"
    let lambda = || {
        names()
            .filter(|name| *name != "server-common-lambda")
            .find_map(|name| name.strip_suffix("-lambda"))
    };
    let not_a_utility =
        || names().find(|name| !matches!(*name, "server-common" | "server-common-lambda"));

    server()
        .or_else(core)
        .or_else(lambda)
        .or_else(not_a_utility)
        .or_else(|| names().next())
        .map(str::to_string)
}

/// The `memorySize:` the `aws-lambda` scaffold renders for the MCP function
/// when `[server] memory_mb` is omitted: the default of
/// [`ScaffoldFunction`], and the literal every cargo-pmcp up to 0.28.0
/// hardcoded. `scaffold_sizing_literals_match_the_rendered_template` pins it.
///
/// Rendering the config value into the template was once measured and
/// REJECTED: routing then byte-matched the on-disk stack.ts against a fresh
/// render, so any template change made every pristine scaffold look
/// hand-modified. Since 0.28.0 routing compares against the stack.ts
/// cargo-pmcp last WROTE (`deployment::scaffold_provenance`), an unmodified
/// scaffold is regenerated on deploy, and the defaults render byte-for-byte
/// as before — so the scaffold now renders `[server]` sizing and
/// `[environment]` (debug session `cargo-pmcp-deploy-targets`, #13/#16).
pub(crate) const AWS_LAMBDA_SCAFFOLD_MEMORY_MB: u32 = 512;

/// The `cdk.Duration.seconds(...)` the `aws-lambda` scaffold renders for the
/// MCP function when `[server] timeout_seconds` is omitted. See
/// [`AWS_LAMBDA_SCAFFOLD_MEMORY_MB`].
pub(crate) const AWS_LAMBDA_SCAFFOLD_TIMEOUT_SECONDS: u32 = 30;

/// Whether `target_type` deploys through AWS and so needs `[aws] region`.
fn needs_aws_section(target_type: &str) -> bool {
    matches!(target_type, "aws-lambda" | "pmcp-run")
}

/// Set `[table] key = "value"` in an existing deploy.toml text, or explain why
/// it cannot be done safely (nothing is written in that case).
fn edit_deploy_toml(text: &str, table: &str, key: &str, value: &str) -> Result<String> {
    crate::deployment::deploy_toml_edit::set_string_in_table(text, table, key, value).with_context(
        || {
            format!(
                "could not set `{key}` in the [{table}] table of .pmcp/deploy.toml automatically \
                 (it is not a plain `{key} = \"...\"` line). Set `{key} = \"{value}\"` under \
                 [{table}] by hand, then re-run. Nothing was changed."
            )
        },
    )
}

/// The literal prefix of the `serverName` line in the `deploy/bin/app.ts`
/// scaffold. [`app_ts_scaffold_name`] parses the name back out of it.
const APP_TS_SERVER_NAME_PREFIX: &str = "const serverName = '";

/// Render the `deploy/bin/app.ts` scaffold: a CDK app declaring the single
/// stack `{server_name}-stack`.
pub fn render_app_ts(server_name: &str) -> String {
    format!(
        r"#!/usr/bin/env node
import * as cdk from 'aws-cdk-lib';
import {{ McpServerStack }} from '../lib/stack';

const app = new cdk.App();

// Stack name is hardcoded from config
{APP_TS_SERVER_NAME_PREFIX}{server_name}';
const region = process.env.AWS_REGION || process.env.CDK_DEFAULT_REGION || 'us-east-1';

new McpServerStack(app, `${{serverName}}-stack`, {{
  env: {{
    account: process.env.CDK_DEFAULT_ACCOUNT,
    region: region,
  }},
  description: `MCP Server: ${{serverName}}`,
}});

app.synth();
"
    )
}

/// The server name an UNMODIFIED `deploy/bin/app.ts` scaffold was rendered
/// for, or `None` when `content` is not exactly [`render_app_ts`]'s output for
/// any name (a hand-edited app.ts, or one from a much older cargo-pmcp).
pub fn app_ts_scaffold_name(content: &str) -> Option<String> {
    let start = content.find(APP_TS_SERVER_NAME_PREFIX)? + APP_TS_SERVER_NAME_PREFIX.len();
    let name = &content[start..start + content[start..].find('\'')?];
    (render_app_ts(name) == content).then(|| name.to_string())
}

/// Render `deploy/lib/stack.ts` with the scaffold's DEFAULT Lambda function
/// settings ([`ScaffoldFunction::default`]: what `deploy init` writes, and
/// what every cargo-pmcp up to 0.28.0 baked whatever `.pmcp/deploy.toml`
/// said). A deploy regenerates with [`render_stack_ts_for_config`] instead.
///
/// Operator `[metadata]` (`meta`) reproduces curated `mcp:serverType` /
/// `mcp:snapshotBaked` literals from config so a regeneration is safe (Phase
/// 98, DSTK-02/DSTK-03).
pub(crate) fn render_stack_ts_for_deploy(
    target_type: &str,
    server_name: &str,
    iam: &crate::deployment::config::IamConfig,
    meta: &crate::deployment::config::MetadataConfig,
) -> String {
    render_stack_ts_with_function(
        target_type,
        server_name,
        iam,
        meta,
        &ScaffoldFunction::default(),
    )
}

/// [`render_stack_ts_for_deploy`] with explicit Lambda function settings.
pub fn render_stack_ts_with_function(
    target_type: &str,
    server_name: &str,
    iam: &crate::deployment::config::IamConfig,
    meta: &crate::deployment::config::MetadataConfig,
    function: &ScaffoldFunction,
) -> String {
    let stack_meta = StackMetadata::from_config(meta);
    let init = InitCommand {
        project_root: PathBuf::new(),
        region: String::new(),
        check_credentials: false,
        oauth_options: OAuthOptions::default(),
        target_type: target_type.to_string(),
        server_name: None,
        default_server_name: None,
    };
    init.render_stack_ts_with(server_name, iam, &stack_meta, function)
}

/// Render `deploy/lib/stack.ts` from an already-loaded `DeployConfig`.
///
/// Used by `cargo pmcp deploy` to regenerate the stack file from the user's
/// current `.pmcp/deploy.toml` before handing off to `cdk`, so declared
/// `[iam]` permissions, `[metadata]`, and (on `aws-lambda`) `[server]` sizing
/// and `[environment]` land in the synthesised template. `secret_keys` are the
/// secret NAMES whose `[environment]` entries must not be rendered (see
/// [`crate::deployment::lambda_function`]); no secret value is read.
pub fn render_stack_ts_for_config(
    config: &crate::deployment::config::DeployConfig,
    secret_keys: &std::collections::BTreeSet<String>,
) -> String {
    render_stack_ts_with_function(
        &config.target.target_type,
        &config.server.name,
        &config.iam,
        &config.metadata,
        &ScaffoldFunction::from_config(config, secret_keys),
    )
}

#[cfg(test)]
mod wave1_stack_ts_tests {
    //! Phase 76 Wave 1: in-crate tests for `render_stack_ts`.
    //!
    //! `InitCommand`'s fields are private, so these assertions live in the same
    //! module as the struct rather than in `tests/` where only public APIs are
    //! reachable. The byte-identical golden-file coverage (Task 3) lives in
    //! `tests/backward_compat_stack_ts.rs` and reads committed golden files.

    use super::*;
    use crate::deployment::config::IamConfig;

    fn make_init(target_type: &str) -> InitCommand {
        InitCommand {
            project_root: PathBuf::from("/tmp/phase76-test"),
            region: "us-west-2".to_string(),
            check_credentials: false,
            oauth_options: OAuthOptions::default(),
            target_type: target_type.to_string(),
            server_name: None,
            default_server_name: None,
        }
    }

    /// Drift tripwire for [`AWS_LAMBDA_SCAFFOLD_MEMORY_MB`] /
    /// [`AWS_LAMBDA_SCAFFOLD_TIMEOUT_SECONDS`]: the default render (what
    /// `deploy init` writes, and what pre-record migration recognizes) must
    /// keep carrying exactly those literals.
    #[test]
    fn scaffold_sizing_literals_match_the_rendered_template() {
        let ts = render_stack_ts_for_deploy(
            "aws-lambda",
            "demo-server",
            &IamConfig::default(),
            &crate::deployment::config::MetadataConfig::default(),
        );
        assert!(
            ts.contains(&format!("memorySize: {AWS_LAMBDA_SCAFFOLD_MEMORY_MB},")),
            "AWS_LAMBDA_SCAFFOLD_MEMORY_MB ({AWS_LAMBDA_SCAFFOLD_MEMORY_MB}) no longer matches the \
             aws-lambda stack.ts template literal.\nGot:\n{ts}"
        );
        assert!(
            ts.contains(&format!(
                "timeout: cdk.Duration.seconds({AWS_LAMBDA_SCAFFOLD_TIMEOUT_SECONDS}),"
            )),
            "AWS_LAMBDA_SCAFFOLD_TIMEOUT_SECONDS ({AWS_LAMBDA_SCAFFOLD_TIMEOUT_SECONDS}) no longer \
             matches the aws-lambda stack.ts template literal.\nGot:\n{ts}"
        );
    }

    #[test]
    fn pmcp_run_stack_ts_emits_mcp_role_arn_output() {
        let init = make_init("pmcp-run");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        assert!(
            ts.contains("new cdk.CfnOutput(this, 'McpRoleArn', {"),
            "pmcp-run stack.ts missing McpRoleArn CfnOutput.\nGot:\n{ts}"
        );
        assert!(
            ts.contains("mcpFunction.role!.roleArn"),
            "pmcp-run stack.ts missing mcpFunction.role!.roleArn value"
        );
        assert!(
            ts.contains("pmcp-${serverId}-McpRoleArn"),
            "pmcp-run stack.ts missing exportName pmcp-${{serverId}}-McpRoleArn"
        );
    }

    #[test]
    fn aws_lambda_stack_ts_emits_mcp_role_arn_output() {
        let init = make_init("aws-lambda");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        assert!(
            ts.contains("new cdk.CfnOutput(this, 'McpRoleArn', {"),
            "aws-lambda stack.ts missing McpRoleArn CfnOutput"
        );
        assert!(
            ts.contains("mcpFunction.role!.roleArn"),
            "aws-lambda stack.ts missing mcpFunction.role!.roleArn value"
        );
        assert!(
            ts.contains("pmcp-${serverName}-McpRoleArn"),
            "aws-lambda stack.ts missing exportName pmcp-${{serverName}}-McpRoleArn"
        );
    }

    #[test]
    fn aws_lambda_stack_ts_imports_iam_module() {
        let init = make_init("aws-lambda");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        assert!(
            ts.contains("import * as iam from 'aws-cdk-lib/aws-iam';"),
            "aws-lambda stack.ts missing 'import * as iam from aws-cdk-lib/aws-iam' (D-03)"
        );
    }

    #[test]
    fn pmcp_run_role_output_placed_after_existing_outputs() {
        // Regression guard: McpRoleArn must appear AFTER DashboardUrl so the
        // backward-compat golden (Task 3) diff is minimal when future waves
        // regenerate the file.
        let init = make_init("pmcp-run");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        let dashboard_idx = ts.find("'DashboardUrl'").expect("DashboardUrl present");
        let role_idx = ts.find("'McpRoleArn'").expect("McpRoleArn present");
        assert!(
            role_idx > dashboard_idx,
            "McpRoleArn must be emitted after DashboardUrl (ordering matters for golden diff)"
        );
    }

    // ==========================================================================
    // Golden-file backward-compat tests (Task 3, D-05)
    // ==========================================================================
    //
    // These pin the byte-for-byte output of `render_stack_ts` when IamConfig is
    // empty. Any change to the renderer that affects the no-`[iam]` code path
    // must explicitly regenerate the goldens via
    //   `UPDATE_GOLDEN=1 cargo test -p cargo-pmcp golden`
    // — otherwise CI fails loud on Waves 2-5.
    //
    // Why live here (in-crate) rather than in `tests/backward_compat_stack_ts.rs`:
    // `InitCommand`'s fields are private, and `cargo-pmcp/src/lib.rs` exposes
    // only the `loadtest`/`pentest`/`test_support` surface. Integration tests
    // therefore cannot reach `render_stack_ts` directly. The companion file
    // `tests/backward_compat_stack_ts.rs` reads these committed goldens from
    // disk and runs grep-level invariant checks — that file is where the
    // `files_modified` frontmatter declaration lands.

    fn golden_path(filename: &str) -> std::path::PathBuf {
        // CARGO_MANIFEST_DIR points at `cargo-pmcp/`, so goldens live at
        // `cargo-pmcp/tests/golden/<filename>`.
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("golden")
            .join(filename)
    }

    fn check_or_update_golden(filename: &str, rendered: &str) {
        let path = golden_path(filename);
        if std::env::var("UPDATE_GOLDEN").is_ok() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap_or_else(|e| {
                    panic!("UPDATE_GOLDEN=1 could not create {}: {e}", parent.display())
                });
            }
            std::fs::write(&path, rendered).unwrap_or_else(|e| {
                panic!("UPDATE_GOLDEN=1 could not write {}: {e}", path.display())
            });
            eprintln!("UPDATE_GOLDEN: regenerated {}", path.display());
            return;
        }
        let golden = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "cannot read golden {}: {e}\n\
                 First run? Generate it with:\n\
                 \tUPDATE_GOLDEN=1 cargo test -p cargo-pmcp golden\n\
                 Then inspect the diff and commit if intentional.",
                path.display()
            )
        });
        assert_eq!(
            rendered,
            golden,
            "{} drift — D-05 backward-compat invariant violated.\n\
             Run with UPDATE_GOLDEN=1 to regenerate if the change is intentional.",
            path.display()
        );
    }

    #[test]
    fn golden_pmcp_run_stack_ts_empty_iam() {
        let init = make_init("pmcp-run");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        check_or_update_golden("pmcp-run-empty.ts", &ts);
    }

    #[test]
    fn golden_aws_lambda_stack_ts_empty_iam() {
        let init = make_init("aws-lambda");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        check_or_update_golden("aws-lambda-empty.ts", &ts);
    }

    // ==========================================================================
    // Phase 76 Wave 3 Task 2: render_stack_ts injects render_iam_block output
    // into both template branches via a single `{iam_block}` named placeholder.
    // ==========================================================================
    //
    // These in-crate tests complement the byte-identical golden guards above by
    // checking that a *populated* IamConfig materialises as `addToRolePolicy`
    // calls in the rendered TS on both pmcp-run and aws-lambda targets. They
    // additionally lock the insertion point (between the platform-composition
    // IAM calls and the first `// Outputs` / `new cdk.CfnOutput` block — per
    // RESEARCH.md Q4 ordering) so that future waves don't silently reposition
    // operator-declared IAM.

    use crate::deployment::config::{BucketPermission, IamStatement, TablePermission};

    fn cost_coach_iam() -> IamConfig {
        IamConfig {
            tables: vec![TablePermission {
                name: "cost-coach-tenants".into(),
                actions: vec!["readwrite".into()],
                include_indexes: true,
            }],
            buckets: vec![BucketPermission {
                name: "cost-coach-snapshots".into(),
                actions: vec!["readwrite".into()],
            }],
            statements: vec![IamStatement {
                effect: "Allow".into(),
                actions: vec!["secretsmanager:GetSecretValue".into()],
                resources: vec!["arn:aws:secretsmanager:us-west-2:*:secret:cost-coach/*".into()],
            }],
        }
    }

    #[test]
    fn wave3_pmcp_run_stack_ts_emits_iam_block_before_outputs() {
        let init = make_init("pmcp-run");
        let ts = init.render_stack_ts("demo-server", &cost_coach_iam(), &StackMetadata::default());

        // Locate the operator-declared IAM banner.
        let banner_idx = ts
            .find("// Operator-declared IAM")
            .expect("wave3: operator IAM banner missing");
        let outputs_idx = ts
            .find("// Outputs")
            .expect("wave3: // Outputs comment missing");
        assert!(
            banner_idx < outputs_idx,
            "wave3: operator IAM block must appear BEFORE // Outputs — banner={banner_idx}, outputs={outputs_idx}"
        );

        // Locate the second platform-composition `addToRolePolicy` (the
        // lambda:InvokeFunction one) — operator IAM must come AFTER it.
        let platform_invoke_idx = ts
            .find("'lambda:InvokeFunction'")
            .expect("wave3: platform InvokeFunction addToRolePolicy missing");
        assert!(
            platform_invoke_idx < banner_idx,
            "wave3: operator IAM must follow platform-composition IAM calls"
        );

        // Locate the D-02 DynamoDB action set (readwrite → 8 actions).
        for needle in &[
            "dynamodb:GetItem",
            "dynamodb:BatchGetItem",
            "dynamodb:PutItem",
            "dynamodb:BatchWriteItem",
            "table/cost-coach-tenants/index/*",
            "s3:GetObject",
            "s3:PutObject",
            "s3:DeleteObject",
            "arn:aws:s3:::cost-coach-snapshots/*",
            "secretsmanager:GetSecretValue",
            "arn:aws:secretsmanager:us-west-2:*:secret:cost-coach/*",
        ] {
            assert!(
                ts.contains(needle),
                "wave3 pmcp-run: missing {needle} in rendered stack.ts"
            );
        }
    }

    #[test]
    fn wave3_aws_lambda_stack_ts_emits_iam_block_before_outputs() {
        let init = make_init("aws-lambda");
        let ts = init.render_stack_ts("demo-server", &cost_coach_iam(), &StackMetadata::default());

        let banner_idx = ts
            .find("// Operator-declared IAM")
            .expect("wave3 aws-lambda: banner missing");
        let outputs_idx = ts
            .find("// Outputs")
            .expect("wave3 aws-lambda: // Outputs missing");
        assert!(
            banner_idx < outputs_idx,
            "wave3 aws-lambda: banner={banner_idx}, outputs={outputs_idx}"
        );

        // The aws-lambda branch's preceding block is the API Gateway addPermission
        // call ('ApiGatewayInvoke'). Operator IAM must come after it.
        let api_gw_idx = ts
            .find("'ApiGatewayInvoke'")
            .expect("wave3 aws-lambda: ApiGatewayInvoke anchor missing");
        assert!(
            api_gw_idx < banner_idx,
            "wave3 aws-lambda: operator IAM must follow API Gateway permission"
        );

        for needle in &[
            "dynamodb:BatchGetItem",
            "dynamodb:BatchWriteItem",
            "arn:aws:s3:::cost-coach-snapshots/*",
            "secretsmanager:GetSecretValue",
        ] {
            assert!(ts.contains(needle), "wave3 aws-lambda: missing {needle}");
        }
    }

    #[test]
    fn wave3_empty_iam_still_byte_identical_to_golden() {
        // Redundant with `golden_pmcp_run_stack_ts_empty_iam` but localised
        // here as a Wave 3 guard: the iam_block placeholder must collapse to
        // the empty string without leaving residual whitespace.
        let init = make_init("pmcp-run");
        let ts = init.render_stack_ts(
            "demo-server",
            &IamConfig::default(),
            &StackMetadata::default(),
        );
        assert!(
            !ts.contains("// Operator-declared IAM"),
            "wave3: empty IamConfig must not emit the operator banner"
        );
    }
}

#[cfg(test)]
mod phase98_metadata_render_tests {
    //! Phase 98 Wave 3 (DSTK-02/DSTK-03): config-driven `mcp:serverType` /
    //! `mcp:snapshotBaked` literals survive into the rendered `stack.ts`.
    //!
    //! These live in-crate because `render_stack_ts_for_deploy` and
    //! `InitCommand::render_stack_ts` are `pub(crate)` in the bin-only
    //! `commands::deploy::init` tree the lib does not re-export (the same
    //! boundary documented for the Phase 76 golden tests and in
    //! `tests/deploy_stack_ts_guard.rs`). The external integration Test C in
    //! that file therefore stays `#[ignore]` and these are the live DSTK-02/03
    //! config-survives-render proof.

    use super::*;
    use crate::deployment::config::{IamConfig, MetadataConfig};

    fn graph_rag_metadata() -> MetadataConfig {
        MetadataConfig {
            server_type: Some("graph-rag".to_string()),
            snapshot_baked: Some(true),
        }
    }

    /// DSTK-02: a `[metadata].server_type = "graph-rag"` override surfaces as the
    /// `mcpServerType` default in the rendered pmcp-run stack.ts (instead of the
    /// hardcoded `'custom'`), and DSTK-03 bakes the `mcp:snapshotBaked` literal.
    #[test]
    fn pmcp_run_render_reproduces_config_metadata_literals() {
        let ts = render_stack_ts_for_deploy(
            "pmcp-run",
            "graph-rag-demo",
            &IamConfig::default(),
            &graph_rag_metadata(),
        );
        assert!(
            ts.contains("this.node.tryGetContext('mcp:serverType') || 'graph-rag'"),
            "pmcp-run render must default mcp:serverType to the config override.\nGot:\n{ts}"
        );
        assert!(
            ts.contains("metadata['mcp:snapshotBaked']"),
            "pmcp-run render must bake mcp:snapshotBaked when snapshot_baked=true.\nGot:\n{ts}"
        );
    }

    /// DSTK-02/DSTK-03 (aws-lambda): `cdk deploy` passes no `-c` context, so the
    /// aws-lambda template must bake the literals directly. The rendered output
    /// advertises `mcp:serverType: 'graph-rag'` and `mcp:snapshotBaked = 'true'`.
    #[test]
    fn aws_lambda_render_bakes_config_metadata_literals() {
        let ts = render_stack_ts_for_deploy(
            "aws-lambda",
            "graph-rag-demo",
            &IamConfig::default(),
            &graph_rag_metadata(),
        );
        assert!(
            ts.contains("'mcp:serverType': 'graph-rag'"),
            "aws-lambda render must bake mcp:serverType: 'graph-rag'.\nGot:\n{ts}"
        );
        assert!(
            ts.contains("metadata['mcp:snapshotBaked'] = 'true'"),
            "aws-lambda render must bake mcp:snapshotBaked = 'true'.\nGot:\n{ts}"
        );
    }

    /// Backward-compat: an absent `[metadata]` block (default carrier) emits NO
    /// `mcp:snapshotBaked` literal and keeps the default `'custom'` serverType on
    /// BOTH targets, and the aws-lambda template gains no metadata block at all.
    #[test]
    fn absent_metadata_leaves_render_unchanged() {
        let empty = MetadataConfig::default();

        let pmcp = render_stack_ts_for_deploy("pmcp-run", "demo", &IamConfig::default(), &empty);
        assert!(
            pmcp.contains("this.node.tryGetContext('mcp:serverType') || 'custom'"),
            "absent [metadata] must keep the 'custom' serverType default (pmcp-run)"
        );
        assert!(
            !pmcp.contains("mcp:snapshotBaked"),
            "absent [metadata] must NOT emit mcp:snapshotBaked (pmcp-run)"
        );

        let aws = render_stack_ts_for_deploy("aws-lambda", "demo", &IamConfig::default(), &empty);
        assert!(
            !aws.contains("mcp:snapshotBaked") && !aws.contains("'mcp:serverType'"),
            "absent [metadata] must add no metadata block to the aws-lambda template"
        );
    }
}

#[cfg(test)]
mod azure_container_init_tests {
    //! Phase 80 Wave 2 Task 2: `deploy init --target-type azure-container-apps`
    //! dispatches at the top of `execute()`, writes the container artifacts via
    //! the target's own `init()`, and skips the entire AWS-Lambda/CDK path.
    //!
    //! `InitCommand`'s fields are private, so this lives in-crate.

    use super::*;

    /// A throwaway project dir with a minimal `Cargo.toml` so `get_server_name`
    /// resolves a package name. Returns the dir (caller cleans up).
    fn make_temp_project(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pmcp-azure-init-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo-mcp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        dir
    }

    fn make_azure_init(project_root: PathBuf) -> InitCommand {
        InitCommand {
            project_root,
            region: "eastus".to_string(),
            check_credentials: false,
            oauth_options: OAuthOptions::default(),
            target_type: "azure-container-apps".to_string(),
            server_name: None,
            default_server_name: None,
        }
    }

    #[test]
    fn azure_init_writes_container_artifacts_and_skips_cdk() {
        let dir = make_temp_project("artifacts");
        let cmd = make_azure_init(dir.clone());

        cmd.execute()
            .expect("azure-container-apps init should succeed");

        // Container artifacts exist.
        assert!(
            dir.join("Dockerfile").exists(),
            "init must generate a Dockerfile"
        );
        assert!(
            dir.join(".dockerignore").exists(),
            "init must generate a .dockerignore"
        );

        // deploy.toml stub exists and declares the azure target type.
        let deploy_toml = dir.join(".pmcp/deploy.toml");
        assert!(
            deploy_toml.exists(),
            "init must write .pmcp/deploy.toml stub"
        );
        let toml_body = std::fs::read_to_string(&deploy_toml).unwrap();
        assert!(
            toml_body.contains("azure-container-apps"),
            "deploy.toml must record type = azure-container-apps, got:\n{toml_body}"
        );

        // The AWS-Lambda/CDK path must NOT have run: no deploy/ dir, no CDK package.json.
        assert!(
            !dir.join("deploy").exists(),
            "azure init must NOT create the CDK deploy/ directory"
        );
        assert!(
            !dir.join("deploy/package.json").exists(),
            "azure init must NOT create a CDK package.json"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `deploy init` and an existing deployment's identity (debug session
/// `cargo-pmcp-deploy-targets`, findings #3/A4 and the #4 provenance record).
#[cfg(test)]
mod deploy_identity_init_tests {
    use super::*;
    use crate::deployment::scaffold_provenance::{content_digest, recorded_stack_ts_digest};

    /// The reporter's crate shape: one package named `*-lambda`.
    const PACKAGE_CARGO_TOML: &str =
        "[package]\nname = \"forecast-coach-lambda\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

    /// A deploy.toml an operator has tuned: custom name, region, sizing,
    /// environment, IAM, and a comment.
    const EXISTING: &str = "\
# hand-tuned for the forecast-coach private deployment
[target]
type = \"aws-lambda\"
version = \"1.0.0\"

[aws]
region = \"eu-west-2\"

[server]
name = \"acme-forecast\"
memory_mb = 1769
timeout_seconds = 60

[environment]
MODEL_URL = \"s3://models/forecast\"
RUST_LOG = \"debug\"

[[iam.tables]]
name = \"Forecasts\"
actions = [\"read\"]
";

    fn project() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("Cargo.toml"), PACKAGE_CARGO_TOML).expect("Cargo.toml");
        tmp
    }

    fn init(root: &std::path::Path, target: &str) -> InitCommand {
        InitCommand::new(root.to_path_buf())
            .with_region("us-east-1")
            .with_credentials_check(false)
            .with_target_type(target)
    }

    fn write_deploy_toml(root: &std::path::Path, text: &str) {
        std::fs::create_dir_all(root.join(".pmcp")).expect("mkdir .pmcp");
        std::fs::write(root.join(".pmcp/deploy.toml"), text).expect("write deploy.toml");
    }

    fn read_deploy_toml(root: &std::path::Path) -> String {
        std::fs::read_to_string(root.join(".pmcp/deploy.toml")).expect("read deploy.toml")
    }

    /// #3 / A4, the reported case: re-running `deploy init` reset
    /// `[server] name` to the package name and dropped every other section.
    /// It must keep the file, byte for byte.
    #[test]
    fn reinit_keeps_an_existing_deploy_toml_byte_for_byte() {
        let tmp = project();
        write_deploy_toml(tmp.path(), EXISTING);

        let config = init(tmp.path(), "aws-lambda")
            .resolve_deploy_config()
            .expect("re-init succeeds");

        assert_eq!(read_deploy_toml(tmp.path()), EXISTING);
        assert_eq!(config.server.name, "acme-forecast");
        assert_eq!(config.aws().region, "eu-west-2");
        assert_eq!(config.server.memory_mb, Some(1769));
        assert_eq!(
            config.environment.get("MODEL_URL").map(String::as_str),
            Some("s3://models/forecast")
        );
        assert_eq!(config.iam.tables.len(), 1);
    }

    /// `--name` renames the server on an existing deploy.toml and changes
    /// nothing else.
    #[test]
    fn reinit_with_name_renames_and_keeps_everything_else() {
        let tmp = project();
        write_deploy_toml(tmp.path(), EXISTING);

        let config = init(tmp.path(), "aws-lambda")
            .with_server_name("acme")
            .resolve_deploy_config()
            .expect("rename succeeds");

        assert_eq!(config.server.name, "acme");
        assert_eq!(
            read_deploy_toml(tmp.path()),
            EXISTING.replace("name = \"acme-forecast\"", "name = \"acme\"")
        );
    }

    #[test]
    fn reinit_rejects_an_invalid_name_and_changes_nothing() {
        let tmp = project();
        write_deploy_toml(tmp.path(), EXISTING);

        let err = init(tmp.path(), "aws-lambda")
            .with_server_name("acme forecast")
            .resolve_deploy_config()
            .expect_err("an invalid name must be refused");

        assert!(err.to_string().contains("--name"), "{err:#}");
        assert_eq!(read_deploy_toml(tmp.path()), EXISTING);
    }

    /// #3: a NEW deploy.toml defaults the name to the package name with one
    /// trailing `-lambda` removed.
    #[test]
    fn fresh_init_strips_a_trailing_lambda_from_the_package_name() {
        let tmp = project();
        let config = init(tmp.path(), "aws-lambda")
            .resolve_deploy_config()
            .expect("fresh init succeeds");
        assert_eq!(config.server.name, "forecast-coach");
        assert!(read_deploy_toml(tmp.path()).contains("name = \"forecast-coach\""));
    }

    #[test]
    fn fresh_init_with_name_uses_it() {
        let tmp = project();
        let config = init(tmp.path(), "aws-lambda")
            .with_server_name("acme")
            .resolve_deploy_config()
            .expect("fresh init succeeds");
        assert_eq!(config.server.name, "acme");
    }

    /// The pmcp-run path hands `InitCommand` the name it already resolved: it
    /// names a NEW deploy.toml (even one the `--name` rule would reject,
    /// such as a package default with an underscore) and never renames an
    /// existing one.
    #[test]
    fn a_caller_resolved_default_name_never_renames_or_validates() {
        let fresh = project();
        let config = init(fresh.path(), "pmcp-run")
            .with_default_server_name("my_server")
            .resolve_deploy_config()
            .expect("fresh init succeeds");
        assert_eq!(config.server.name, "my_server");

        let kept = project();
        write_deploy_toml(kept.path(), EXISTING);
        let config = init(kept.path(), "aws-lambda")
            .with_default_server_name("something-else")
            .resolve_deploy_config()
            .expect("re-init succeeds");
        assert_eq!(config.server.name, "acme-forecast");
        assert_eq!(read_deploy_toml(kept.path()), EXISTING);
    }

    /// An explicit target type that differs from the kept file updates only
    /// `[target] type`.
    #[test]
    fn reinit_for_another_target_updates_only_the_type() {
        let tmp = project();
        write_deploy_toml(tmp.path(), EXISTING);

        let config = init(tmp.path(), "pmcp-run")
            .resolve_deploy_config()
            .expect("re-init succeeds");

        assert_eq!(config.target.target_type, "pmcp-run");
        assert_eq!(
            read_deploy_toml(tmp.path()),
            EXISTING.replace("type = \"aws-lambda\"", "type = \"pmcp-run\"")
        );
    }

    /// "Only add missing target sections": a kept deploy.toml without
    /// `[aws]` gets one (the aws-lambda deploy path needs it), and keeps the
    /// rest, including sections another target uses.
    #[test]
    fn reinit_adds_a_missing_aws_section_and_keeps_the_rest() {
        let tmp = project();
        let cloud_run = "[target]\ntype = \"google-cloud-run\"\nversion = \"1.0.0\"\n\n\
                         [gcp]\nproject_id = \"acme-prod\"\nregion = \"europe-west2\"\n\n\
                         [server]\nname = \"acme-forecast\"\n\n[environment]\nRUST_LOG = \"info\"\n";
        write_deploy_toml(tmp.path(), cloud_run);

        let config = init(tmp.path(), "aws-lambda")
            .resolve_deploy_config()
            .expect("re-init succeeds");

        let text = read_deploy_toml(tmp.path());
        assert!(text.contains("project_id = \"acme-prod\""), "{text}");
        assert!(
            text.ends_with("\n\n[aws]\nregion = \"us-east-1\"\n"),
            "{text}"
        );
        assert_eq!(config.server.name, "acme-forecast");
        assert_eq!(config.aws().region, "us-east-1");
        assert_eq!(config.target.target_type, "aws-lambda");
    }

    /// Flags that would change a kept `[auth]` are refused rather than
    /// silently ignored (the scaffold would otherwise disagree with the
    /// config) or silently applied (overwriting the operator's section).
    #[test]
    fn reinit_refuses_oauth_flags_that_contradict_the_kept_auth() {
        let tmp = project();
        write_deploy_toml(tmp.path(), EXISTING);

        let err = init(tmp.path(), "aws-lambda")
            .with_oauth_provider("cognito")
            .resolve_deploy_config()
            .expect_err("must refuse");

        assert!(format!("{err:#}").contains("[auth]"), "{err:#}");
        assert_eq!(read_deploy_toml(tmp.path()), EXISTING);
    }

    /// Re-init without OAuth flags on a project whose kept deploy.toml has
    /// Cognito OAuth scaffolds the OAuth stack again, from the kept settings,
    /// instead of replacing it with the plain one.
    #[test]
    fn kept_cognito_auth_drives_the_oauth_scaffold() {
        let tmp = project();
        let with_auth = format!(
            "{EXISTING}\n[auth]\nenabled = true\nprovider = \"cognito\"\n\n\
             [auth.cognito]\nuser_pool_name = \"acme-users\"\nsocial_providers = [\"github\"]\n"
        );
        write_deploy_toml(tmp.path(), &with_auth);
        let cmd = init(tmp.path(), "aws-lambda");
        let config = cmd.resolve_deploy_config().expect("re-init succeeds");

        let effective = cmd.with_effective_oauth(&config);

        assert_eq!(effective.oauth_options.provider.as_deref(), Some("cognito"));
        assert_eq!(
            effective.oauth_options.cognito_pool_name.as_deref(),
            Some("acme-users")
        );
        assert_eq!(
            effective.oauth_options.social_providers,
            vec!["github".to_string()]
        );
    }

    /// Azure goes through the same config step (`init_container_target`).
    #[test]
    fn azure_reinit_keeps_the_existing_server_name() {
        let tmp = project();
        write_deploy_toml(
            tmp.path(),
            &EXISTING.replace("type = \"aws-lambda\"", "type = \"azure-container-apps\""),
        );
        let config = init(tmp.path(), "azure-container-apps")
            .resolve_deploy_config()
            .expect("re-init succeeds");
        assert_eq!(config.server.name, "acme-forecast");
    }

    /// #4: init records the stack.ts it writes, so a later rename still sees
    /// an unmodified scaffold.
    #[test]
    fn init_records_the_scaffold_stack_ts() {
        let tmp = project();
        let deploy_dir = tmp.path().join("deploy");
        init(tmp.path(), "aws-lambda")
            .create_stack_ts(&deploy_dir, "acme")
            .expect("write stack.ts");
        let written =
            std::fs::read_to_string(deploy_dir.join("lib/stack.ts")).expect("read stack.ts");
        assert_eq!(
            recorded_stack_ts_digest(tmp.path()),
            Some(content_digest(&written))
        );
    }

    /// #407, the `npx cdk` half: every log group the scaffolds declare (plain
    /// aws-lambda, pmcp-run, and the three of the Cognito variant) is
    /// destroyed with the stack. CDK's own default for `logs.LogGroup` is
    /// RETAIN, which would leave the group behind on every destroy.
    #[test]
    fn every_scaffold_log_group_is_destroyed_with_the_stack() {
        let tmp = project();
        let deploy_dir = tmp.path().join("deploy");
        let cmd = init(tmp.path(), "aws-lambda");
        cmd.create_oauth_stack_ts(&deploy_dir, "acme")
            .expect("oauth");
        let oauth = std::fs::read_to_string(deploy_dir.join("lib/stack.ts")).expect("read");
        let (iam, meta) = (
            crate::deployment::config::IamConfig::default(),
            crate::deployment::config::MetadataConfig::default(),
        );
        let renders = [
            (
                "aws-lambda",
                render_stack_ts_for_deploy("aws-lambda", "acme", &iam, &meta),
            ),
            (
                "pmcp-run",
                render_stack_ts_for_deploy("pmcp-run", "acme", &iam, &meta),
            ),
            ("cognito", oauth),
        ];
        for (name, stack_ts) in renders {
            let groups: Vec<&str> = stack_ts.split("new logs.LogGroup(").skip(1).collect();
            assert!(!groups.is_empty(), "{name}: no log group declared");
            for group in groups {
                let block = &group[..group.find("});").expect("block end")];
                assert!(
                    block.contains("removalPolicy: cdk.RemovalPolicy.DESTROY,"),
                    "{name}: {block}"
                );
            }
        }
    }

    /// #409: init records the app.ts it writes beside stack.ts.
    #[test]
    fn init_records_the_scaffold_app_ts() {
        let tmp = project();
        let deploy_dir = tmp.path().join("deploy");
        init(tmp.path(), "aws-lambda")
            .create_app_ts(&deploy_dir, "acme")
            .expect("write app.ts");
        let written = std::fs::read_to_string(deploy_dir.join("bin/app.ts")).expect("read app.ts");
        let record: toml::Table = toml::from_str(
            &std::fs::read_to_string(tmp.path().join("deploy/.pmcp-scaffold.toml"))
                .expect("a record must exist"),
        )
        .expect("parse record");
        assert_eq!(
            record["files"]["bin/app.ts"].as_str(),
            Some(content_digest(&written).as_str())
        );
    }

    /// The Cognito stack.ts is not what a deploy regenerates, so it must never
    /// be recorded as an unmodified scaffold (a deploy would replace it).
    #[test]
    fn oauth_init_leaves_the_stack_ts_unrecorded() {
        let tmp = project();
        let deploy_dir = tmp.path().join("deploy");
        let cmd = init(tmp.path(), "aws-lambda");
        cmd.create_stack_ts(&deploy_dir, "acme").expect("plain");
        cmd.create_oauth_stack_ts(&deploy_dir, "acme")
            .expect("oauth");
        assert_eq!(recorded_stack_ts_digest(tmp.path()), None);
    }

    /// With the stripped default, the root package `forecast-coach-lambda` IS
    /// the `<server>-lambda` package for server `forecast-coach`: init must
    /// not scaffold a second package of the same name inside it.
    #[test]
    fn init_does_not_create_a_wrapper_named_like_the_root_package() {
        let tmp = project();
        init(tmp.path(), "aws-lambda")
            .create_lambda_wrapper("forecast-coach")
            .expect("the root package is the wrapper");
        assert!(!tmp.path().join("forecast-coach-lambda").exists());
    }

    /// Identity headers reach the server only from pmcp.run's proxy.
    #[test]
    fn lambda_wrapper_drops_identity_headers_except_behind_pmcp_run() {
        for (target, trusted) in [("aws-lambda", false), ("pmcp-run", true)] {
            let tmp = tempfile::tempdir().expect("tempdir");
            std::fs::write(
                tmp.path().join("Cargo.toml"),
                "[package]\nname = \"acme\"\nversion = \"0.1.0\"\n[workspace]\n[workspace.dependencies]\npmcp = \"2.27\"\n",
            )
            .expect("workspace manifest");
            std::fs::create_dir(tmp.path().join("src")).expect("src");
            std::fs::write(tmp.path().join("src/lib.rs"), "").expect("lib.rs");
            init(tmp.path(), target)
                .create_lambda_wrapper("acme")
                .expect("wrapper");
            let main = std::fs::read_to_string(tmp.path().join("acme-lambda/src/main.rs"))
                .expect("main.rs");
            assert_eq!(main.contains(r#"starts_with("x-pmcp-")"#), !trusted);
            assert_eq!(
                main.contains("with_trusted_proxy_identity_headers"),
                trusted
            );
        }
    }

    #[test]
    fn app_ts_scaffold_name_round_trips_and_rejects_edits() {
        for name in ["acme", "forecast-coach-lambda", "a"] {
            assert_eq!(
                app_ts_scaffold_name(&render_app_ts(name)).as_deref(),
                Some(name)
            );
        }
        let edited = render_app_ts("acme").replace("us-east-1", "eu-west-2");
        assert_eq!(app_ts_scaffold_name(&edited), None);
        assert_eq!(app_ts_scaffold_name("const serverName = 'x"), None);
        assert_eq!(app_ts_scaffold_name(""), None);
    }
}
