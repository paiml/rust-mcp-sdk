//! Which target this invocation uses, decided once.
//!
//! `main` works out what the command [`Need`]s, calls [`resolve`], and hands the
//! result to the command in `GlobalFlags`. Nothing else looks up a target or an
//! endpoint.
//!
//! Selection: `PMCP_TARGET` > `--target` > `.pmcp/active-target` > the only
//! target of the needed type. Names come from one settings file only (see
//! [`crate::commands::configure::settings`]).
//!
//! `AWS_PROFILE` and `AWS_REGION` keep their own rule: a value already in the
//! environment wins over the target's, and the banner says so. The endpoint does
//! not work that way: an environment URL that disagrees with the selected target
//! is refused.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};

use crate::commands::configure::config::TargetEntry;
use crate::commands::configure::name_validation::is_target_type;
use crate::commands::configure::settings::{SettingsOrigin, TargetSettings};
use crate::deployment::config::DeployConfig;
use crate::deployment::targets::pmcp_run::endpoint_key::{normalize_api_url, same_endpoint};
use crate::deployment::targets::pmcp_run::session::Deployment;

/// The type tag of a pmcp.run target.
pub const PMCP_RUN: &str = "pmcp-run";

/// The public pmcp.run service, used only when no pmcp.run target is defined.
pub const PUBLIC_API_URL: &str = "https://api.pmcp.run";

/// Variables that name a deployment's base URL, highest first.
const API_URL_VARS: &[&str] = &["PMCP_API_URL", "PMCP_RUN_API_URL"];

/// What a command needs from target selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// The command does not use a target.
    Nothing,
    /// The command uses the named target, whatever its type, if one is named.
    Named,
    /// The command needs a target of one type.
    Type(TypeNeed),
}

/// A needed type and why it is needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeNeed {
    /// The type tag.
    pub kind: String,
    /// What asks for it, for the error message (`--target-type`, a command, …).
    pub because: String,
    /// A second source a named target must also agree with.
    pub also: Option<(String, String)>,
    /// Ignore a marker that names a target of another type (`deploy init
    /// --target-type`, which sets the type).
    pub ignore_other_marker: bool,
}

impl Need {
    /// A target of type `kind`, required by `because`.
    pub fn of_type(kind: &str, because: &str) -> Self {
        Self::Type(TypeNeed {
            kind: kind.to_string(),
            because: because.to_string(),
            also: None,
            ignore_other_marker: false,
        })
    }

    /// A pmcp.run deployment, required by `because`.
    pub fn pmcp_run(because: &str) -> Self {
        Self::of_type(PMCP_RUN, because)
    }
}

/// Where a resolved value came from. Used for banner attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetSource {
    /// An environment variable (`PMCP_TARGET`, `AWS_REGION`, …).
    Env,
    /// The `--target` flag.
    Flag,
    /// The `.pmcp/active-target` marker.
    WorkspaceMarker,
    /// The only defined target of the needed type.
    OnlyTarget,
    /// A field of the target's settings entry.
    Target,
    /// A field of `.pmcp/deploy.toml`.
    DeployToml,
    /// The built-in default.
    Default,
}

impl TargetSource {
    /// Name shown by `configure show`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Env => "env",
            Self::Flag => "flag",
            Self::WorkspaceMarker => "workspace_marker",
            Self::OnlyTarget => "only_target",
            Self::Target => "target",
            Self::DeployToml => "deploy.toml",
            Self::Default => "default",
        }
    }
}

/// A single resolved field with its source attribution.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ResolvedField {
    /// The resolved value (verbatim from the source).
    pub value: String,
    /// Where the value came from (env / flag / target / deploy.toml).
    pub source: TargetSource,
    /// Target value, if any, when source != Target. `None` when source == Target
    /// or when the target had no value for this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadowed_target_value: Option<String>,
}

impl ResolvedField {
    /// Returns the shadowed target value only when this field is a *real* override —
    /// i.e. source != Target AND the target's value differs from the resolved value.
    /// `None` for source==Target, no-shadow, and benign same-value shadows.
    /// The banner uses this single call to decide whether to warn and what to print.
    pub fn shadowing_target_value(&self) -> Option<&str> {
        self.shadowed_target_value
            .as_deref()
            .filter(|tv| *tv != self.value.as_str())
    }
}

/// (banner field, environment variable) pairs where the environment wins over
/// the target. The banner warns about each override.
pub const BANNER_FIELD_ENV_BINDINGS: &[(&str, &str)] =
    &[("aws_profile", "AWS_PROFILE"), ("region", "AWS_REGION")];

/// The target this invocation uses.
#[derive(Debug, Clone)]
pub struct ResolvedTarget {
    /// Target name; `None` when no target is defined and the public pmcp.run
    /// service (or an environment URL) is used.
    pub name: Option<String>,
    /// Target type tag.
    pub kind: String,
    /// Resolved scalar fields keyed by their settings-file name.
    pub fields: BTreeMap<String, ResolvedField>,
    /// How the name was selected.
    pub name_source: Option<TargetSource>,
    /// The settings file that defines the target.
    pub origin: Option<SettingsOrigin>,
    /// The marker file that applies here and the name in it, if any.
    pub marker: Option<(PathBuf, String)>,
}

impl ResolvedTarget {
    /// The pmcp.run deployment this target points at.
    ///
    /// # Errors
    ///
    /// When the target is not a pmcp.run target.
    pub fn deployment(&self) -> Result<Deployment> {
        match self.api_url() {
            Some(url) if self.kind == PMCP_RUN => Deployment::new(self.name.clone(), &url.value),
            _ => bail!("'{}' is not a {PMCP_RUN} target", self.label()),
        }
    }

    /// Name for messages.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("(no target)")
    }

    /// Returns the resolved `api_url` field (if any) with source attribution.
    pub fn api_url(&self) -> Option<&ResolvedField> {
        self.fields.get("api_url")
    }
    /// Returns the resolved `aws_profile` field (if any) with source attribution.
    pub fn aws_profile(&self) -> Option<&ResolvedField> {
        self.fields.get("aws_profile")
    }
    /// Returns the resolved `region` field (if any) with source attribution.
    pub fn region(&self) -> Option<&ResolvedField> {
        self.fields.get("region")
    }
    /// Returns the resolved `account_id` field (if any) with source attribution.
    pub fn account_id(&self) -> Option<&ResolvedField> {
        self.fields.get("account_id")
    }
    /// Returns the resolved `gcp_project` field (if any) with source attribution.
    pub fn gcp_project(&self) -> Option<&ResolvedField> {
        self.fields.get("gcp_project")
    }
    /// Returns the resolved `api_token_env` field (if any) with source attribution.
    pub fn api_token_env(&self) -> Option<&ResolvedField> {
        self.fields.get("api_token_env")
    }
}

/// An environment variable's trimmed value, unless it is unset or blank.
pub fn nonempty_env(key: &str) -> Option<String> {
    nonblank(std::env::var(key).ok().as_deref()).map(str::to_string)
}

fn nonblank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// The explicitly named target: `PMCP_TARGET`, else `--target`, else the marker.
pub fn explicit_name(
    env: Option<&str>,
    flag: Option<&str>,
    marker: Option<&str>,
) -> Option<(String, TargetSource)> {
    [
        (env, TargetSource::Env),
        (flag, TargetSource::Flag),
        (marker, TargetSource::WorkspaceMarker),
    ]
    .into_iter()
    .find_map(|(value, source)| nonblank(value).map(|v| (v.to_string(), source)))
}

/// Choose a target from `targets` (name to type).
///
/// `Ok(None)` means nothing was named and no target of the needed type exists.
///
/// # Errors
///
/// A name that is unknown, reserved or of the wrong type, and a choice between
/// several targets that nobody made.
pub fn select(
    explicit: Option<(String, TargetSource)>,
    targets: &BTreeMap<String, String>,
    need: &Need,
) -> Result<Option<(String, TargetSource)>> {
    match (explicit, need) {
        (_, Need::Nothing) | (None, Need::Named) => Ok(None),
        (Some((name, source)), Need::Named) => {
            known_type(&name, source, targets)?;
            Ok(Some((name, source)))
        },
        (Some((name, source)), Need::Type(needed)) => {
            let kind = known_type(&name, source, targets)?;
            let foreign = kind != needed.kind;
            let ignorable = needed.ignore_other_marker || !can_be_defined(&needed.kind);
            if foreign && ignorable && source == TargetSource::WorkspaceMarker {
                return only_target(targets, needed);
            }
            check_need(&name, kind, needed)
                .with_context(|| format!("'{name}' was selected by {}", source_label(source)))?;
            Ok(Some((name, source)))
        },
        (None, Need::Type(needed)) => only_target(targets, needed),
    }
}

/// Whether `configure add` can define a target of this type. Without that no
/// target can ever match, so a marker for another type must not block it.
fn can_be_defined(kind: &str) -> bool {
    kind != "azure-container-apps"
}

fn check_need(name: &str, kind: &str, needed: &TypeNeed) -> Result<()> {
    check_type(name, kind, &needed.kind, &needed.because)?;
    match &needed.also {
        Some((also, because)) => check_type(name, kind, also, because),
        None => Ok(()),
    }
}

/// The type of the named target, refusing reserved and unknown names.
fn known_type<'a>(
    name: &str,
    source: TargetSource,
    targets: &'a BTreeMap<String, String>,
) -> Result<&'a str> {
    match targets.get(name) {
        Some(_) if is_target_type(name) => bail!(rename_hint(name)),
        Some(kind) => Ok(kind),
        None if is_target_type(name) => bail!(type_name_message(name, targets)),
        None => bail!(
            "target '{name}' (from {}) is not defined. Defined targets: {}",
            source_label(source),
            names_or_hint(targets)
        ),
    }
}

fn check_type(name: &str, kind: &str, needed: &str, because: &str) -> Result<()> {
    if kind != needed {
        bail!("target '{name}' has type {kind}, but {because} needs {needed}");
    }
    Ok(())
}

/// The implicit choice: the one target of the needed type.
fn only_target(
    targets: &BTreeMap<String, String>,
    needed: &TypeNeed,
) -> Result<Option<(String, TargetSource)>> {
    let names: Vec<&str> = targets
        .iter()
        .filter(|(_, kind)| **kind == needed.kind)
        .map(|(name, _)| name.as_str())
        .collect();
    match names.as_slice() {
        [] => Ok(None),
        [name] if is_target_type(name) => bail!(rename_hint(name)),
        [name] => {
            check_need(name, &needed.kind, needed)?;
            Ok(Some(((*name).to_string(), TargetSource::OnlyTarget)))
        },
        several => bail!(
            "several {} targets are defined and none is selected: {}. \
             Use `--target <name>`, `cargo pmcp configure use <name>`, or PMCP_TARGET",
            needed.kind,
            several.join(", ")
        ),
    }
}

fn source_label(source: TargetSource) -> &'static str {
    match source {
        TargetSource::Env => "PMCP_TARGET",
        TargetSource::Flag => "--target",
        TargetSource::WorkspaceMarker => ".pmcp/active-target",
        TargetSource::OnlyTarget
        | TargetSource::Target
        | TargetSource::DeployToml
        | TargetSource::Default => "settings",
    }
}

/// How to fix a target whose name is a type name.
pub fn rename_hint(name: &str) -> String {
    format!(
        "target '{name}' has the name of a target type, which is reserved. \
         Rename its `[targets.{name}]` section in the settings file"
    )
}

fn names_or_hint(targets: &BTreeMap<String, String>) -> String {
    let names: Vec<&str> = targets
        .keys()
        .map(String::as_str)
        .filter(|name| !is_target_type(name))
        .collect();
    if names.is_empty() {
        "none (add one with `cargo pmcp configure add <name>`)".to_string()
    } else {
        names.join(", ")
    }
}

fn type_name_message(name: &str, targets: &BTreeMap<String, String>) -> String {
    format!(
        "`{name}` is a target type. Use `--target-type {name}`, or `--target <name>` with one of: {}",
        names_or_hint(targets)
    )
}

/// Name to type, for [`select`].
fn target_types(settings: &TargetSettings) -> BTreeMap<String, String> {
    settings
        .config
        .targets
        .iter()
        .map(|(name, entry)| (name.clone(), entry.type_tag().to_string()))
        .collect()
}

/// Refuse a type name on `--target`, even when `PMCP_TARGET` would win or the
/// command uses no target.
///
/// # Errors
///
/// When `flag` is a target type.
pub fn check_flag(flag: Option<&str>, settings: &TargetSettings) -> Result<()> {
    match nonblank(flag) {
        Some(name) if is_target_type(name) => {
            let targets = target_types(settings);
            if targets.contains_key(name) {
                bail!(rename_hint(name));
            }
            bail!(type_name_message(name, &targets))
        },
        _ => Ok(()),
    }
}

/// The explicitly named target for this process, before any type check.
///
/// # Errors
///
/// When the marker file cannot be read.
pub fn explicit_for(
    flag: Option<&str>,
    settings: &TargetSettings,
) -> Result<Option<(String, TargetSource)>> {
    Ok(explicit_name(
        nonempty_env("PMCP_TARGET").as_deref(),
        flag,
        settings.active_marker()?.as_deref(),
    ))
}

/// Resolve the target for this invocation.
///
/// `Ok(None)` when the command uses no target, or needs a type other than
/// pmcp-run and none is defined. `deploy_config` supplies region, account and
/// project values the target leaves out.
///
/// # Errors
///
/// Any selection error (see [`select`]), a pmcp.run target without a usable
/// `api_url`, and an endpoint variable that disagrees with the target.
pub fn resolve(
    need: &Need,
    flag: Option<&str>,
    settings: &TargetSettings,
    deploy_config: Option<&DeployConfig>,
) -> Result<Option<ResolvedTarget>> {
    check_flag(flag, settings)?;
    let explicit = match need {
        Need::Nothing => None,
        _ => explicit_for(flag, settings)?,
    };
    let selected = select(explicit, &target_types(settings), need)
        .with_context(|| format!("Settings file: {}", settings.origin))?;
    match (selected, need) {
        (Some((name, source)), _) => {
            let resolved = describe(&name, source, settings, deploy_config)?;
            check_endpoint(&resolved)?;
            Ok(Some(resolved))
        },
        (None, Need::Type(needed)) if needed.kind == PMCP_RUN => Ok(Some(without_target()?)),
        (None, _) => Ok(None),
    }
}

/// A defined target with its fields merged, without any selection.
///
/// # Errors
///
/// When `name` is not defined in `settings`.
pub fn describe(
    name: &str,
    source: TargetSource,
    settings: &TargetSettings,
    deploy_config: Option<&DeployConfig>,
) -> Result<ResolvedTarget> {
    let entry = settings
        .config
        .targets
        .get(name)
        .with_context(|| format!("target '{name}' not found in {}", settings.origin))?;
    let marker = match (&settings.marker_root, settings.active_marker()?) {
        (Some(root), Some(active)) => Some((root.join(".pmcp").join("active-target"), active)),
        _ => None,
    };
    Ok(ResolvedTarget {
        name: Some(name.to_string()),
        kind: entry.type_tag().to_string(),
        fields: merge_fields(entry, deploy_config),
        name_source: Some(source),
        origin: Some(settings.origin.clone()),
        marker,
    })
}

/// The pmcp.run service when no pmcp.run target is defined.
fn without_target() -> Result<ResolvedTarget> {
    let from_env = API_URL_VARS.iter().find_map(|key| nonempty_env(key));
    let source = if from_env.is_some() {
        TargetSource::Env
    } else {
        TargetSource::Default
    };
    let value = normalize_api_url(from_env.as_deref().unwrap_or(PUBLIC_API_URL))?;
    let api_url = ResolvedField {
        value,
        source,
        shadowed_target_value: None,
    };
    Ok(ResolvedTarget {
        name: None,
        kind: PMCP_RUN.to_string(),
        fields: BTreeMap::from([("api_url".to_string(), api_url)]),
        name_source: None,
        origin: None,
        marker: None,
    })
}

/// A pmcp.run target must have an `api_url`, and no variable may contradict it.
fn check_endpoint(resolved: &ResolvedTarget) -> Result<()> {
    if resolved.kind != PMCP_RUN {
        return Ok(());
    }
    let name = resolved.label();
    let Some(api_url) = resolved.api_url().map(|f| f.value.as_str()) else {
        bail!(
            "target '{name}' has no api_url. Add `api_url = \"https://…\"` to its \
             `[targets.{name}]` section in the settings file"
        );
    };
    normalize_api_url(api_url).with_context(|| format!("target '{name}'"))?;
    for key in API_URL_VARS {
        if let Some(value) = nonempty_env(key).filter(|v| !same_endpoint(v, api_url)) {
            bail!(
                "{key} is {value}, but the selected target '{name}' is {api_url}. \
                 Select the target you mean with `--target <name>`, or drop {key} for this command"
            );
        }
    }
    Ok(())
}

/// Merge each field: environment > target > `.pmcp/deploy.toml`.
fn merge_fields(
    entry: &TargetEntry,
    deploy: Option<&DeployConfig>,
) -> BTreeMap<String, ResolvedField> {
    let aws = deploy.and_then(|d| d.aws.as_ref());
    let gcp = deploy.and_then(|d| d.gcp.as_ref());
    let region = aws
        .map(|a| a.region.clone())
        .or_else(|| gcp.map(|g| g.region.clone()));
    let env_region = nonempty_env("AWS_REGION").or_else(|| nonempty_env("AWS_DEFAULT_REGION"));

    [
        ("api_url", None, entry.api_url().cloned(), None),
        (
            "aws_profile",
            nonempty_env("AWS_PROFILE"),
            entry.aws_profile().cloned(),
            None,
        ),
        ("region", env_region, entry.region().cloned(), region),
        (
            "account_id",
            None,
            entry.account_id().cloned(),
            aws.and_then(|a| a.account_id.clone()),
        ),
        (
            "gcp_project",
            nonempty_env("GOOGLE_CLOUD_PROJECT"),
            entry.gcp_project().cloned(),
            gcp.map(|g| g.project_id.clone()),
        ),
        ("api_token_env", None, entry.api_token_env().cloned(), None),
    ]
    .into_iter()
    .filter_map(|(key, env, target, deploy)| {
        pick_first(env, target, deploy).map(|field| (key.to_string(), field))
    })
    .collect()
}

/// The first non-empty value of environment, target and deploy.toml.
fn pick_first(
    env: Option<String>,
    target: Option<String>,
    deploy: Option<String>,
) -> Option<ResolvedField> {
    let present = |v: Option<String>| v.filter(|s| !s.is_empty());
    let target = present(target);
    let (value, source) = present(env)
        .map(|v| (v, TargetSource::Env))
        .or_else(|| target.clone().map(|v| (v, TargetSource::Target)))
        .or_else(|| present(deploy).map(|v| (v, TargetSource::DeployToml)))?;
    Some(ResolvedField {
        value,
        source,
        shadowed_target_value: target.filter(|_| source != TargetSource::Target),
    })
}

/// Set `AWS_PROFILE` and `AWS_REGION` from the target, for the AWS SDK and for
/// child processes. A value already in the environment stays.
///
/// Call this only from `main`, before any AWS client is built: the SDK caches
/// its credential provider at first use.
pub fn inject_resolved_env_into_process(resolved: &ResolvedTarget) {
    for (key, field) in [
        ("AWS_PROFILE", resolved.aws_profile()),
        ("AWS_REGION", resolved.region()),
    ] {
        if let Some(f) = field.filter(|f| f.source == TargetSource::Target) {
            std::env::set_var(key, &f.value);
        }
    }
}

impl TargetEntry {
    /// Extracts the api_url scalar (only PmcpRun has one).
    pub fn api_url(&self) -> Option<&String> {
        match self {
            TargetEntry::PmcpRun(e) => e.api_url.as_ref(),
            _ => None,
        }
    }
    /// Extracts the aws_profile scalar (PmcpRun + AwsLambda).
    pub fn aws_profile(&self) -> Option<&String> {
        match self {
            TargetEntry::PmcpRun(e) => e.aws_profile.as_ref(),
            TargetEntry::AwsLambda(e) => e.aws_profile.as_ref(),
            _ => None,
        }
    }
    /// Extracts the region scalar (PmcpRun + AwsLambda + GoogleCloudRun).
    pub fn region(&self) -> Option<&String> {
        match self {
            TargetEntry::PmcpRun(e) => e.region.as_ref(),
            TargetEntry::AwsLambda(e) => e.region.as_ref(),
            TargetEntry::GoogleCloudRun(e) => e.region.as_ref(),
            TargetEntry::CloudflareWorkers(_) => None,
        }
    }
    /// Extracts the account_id scalar (AwsLambda + CloudflareWorkers).
    pub fn account_id(&self) -> Option<&String> {
        match self {
            TargetEntry::AwsLambda(e) => e.account_id.as_ref(),
            TargetEntry::CloudflareWorkers(e) => Some(&e.account_id),
            _ => None,
        }
    }
    /// Extracts the gcp_project scalar (GoogleCloudRun).
    pub fn gcp_project(&self) -> Option<&String> {
        match self {
            TargetEntry::GoogleCloudRun(e) => e.gcp_project.as_ref(),
            _ => None,
        }
    }
    /// Extracts the api_token_env scalar: a variable NAME, never a token.
    pub fn api_token_env(&self) -> Option<&String> {
        match self {
            TargetEntry::CloudflareWorkers(e) => Some(&e.api_token_env),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::configure::config::{
        AwsLambdaEntry, GoogleCloudRunEntry, PmcpRunEntry, TargetConfigV1,
    };
    use crate::commands::configure::test_env::Sandbox;
    use serial_test::serial;

    /// Synthesize a minimal DeployConfig from a TOML literal. Only `aws.region` /
    /// `aws.account_id` matter for the resolver path.
    fn make_test_deploy_config_with_region(
        region: &str,
    ) -> crate::deployment::config::DeployConfig {
        let toml_str = format!(
            r#"
[target]
type = "aws-lambda"
version = "1.0"

[aws]
region = "{}"

[server]
name = "test"
memory_mb = 128
timeout_seconds = 30

[environment]

[auth]
enabled = false
provider = "none"

[observability]
log_retention_days = 7
enable_xray = false
create_dashboard = false
"#,
            region
        );
        let mut cfg: crate::deployment::config::DeployConfig =
            toml::from_str(&toml_str).expect("deploy.toml literal must parse for tests");
        cfg.project_root = std::path::PathBuf::from("/tmp");
        cfg
    }

    /// Synthesizes a google-cloud-run deploy.toml carrying `[gcp]` (and no
    /// `[aws]`) for testing the n51-follow-up #3 gcp source paths.
    fn make_test_deploy_config_with_gcp(
        project_id: &str,
        region: &str,
    ) -> crate::deployment::config::DeployConfig {
        let toml_str = format!(
            r#"
[target]
type = "google-cloud-run"
version = "1.0"

[gcp]
project_id = "{}"
region = "{}"

[server]
name = "test-svc"

[environment]

[auth]
enabled = false
provider = "none"

[observability]
log_retention_days = 7
enable_xray = false
create_dashboard = false
"#,
            project_id, region
        );
        let mut cfg: crate::deployment::config::DeployConfig =
            toml::from_str(&toml_str).expect("GCR deploy.toml literal must parse for tests");
        cfg.project_root = std::path::PathBuf::from("/tmp");
        cfg
    }

    const DEV: &str = "https://dev.example.com";
    const PROD: &str = "https://prod.example.com";

    fn resolve_here(need: &Need, flag: Option<&str>) -> Result<Option<ResolvedTarget>> {
        resolve(need, flag, &TargetSettings::load()?, None)
    }

    fn pmcp() -> Need {
        Need::pmcp_run("this command")
    }

    #[track_caller]
    fn refused(result: Result<Option<ResolvedTarget>>, expected: &[&str]) {
        let message = format!("{:#}", result.expect_err("must be refused"));
        for text in expected {
            assert!(message.contains(text), "missing {text:?} in: {message}");
        }
    }

    /// Global settings with one target of each of two types.
    fn mixed(sb: &Sandbox) {
        let mut config = TargetConfigV1::empty();
        config.targets.insert(
            "dev".into(),
            TargetEntry::PmcpRun(PmcpRunEntry {
                api_url: Some(DEV.into()),
                aws_profile: Some("dev-profile".into()),
                region: Some("us-west-2".into()),
            }),
        );
        config.targets.insert(
            "customer".into(),
            TargetEntry::AwsLambda(AwsLambdaEntry {
                aws_profile: Some("customer-profile".into()),
                region: None,
                account_id: None,
            }),
        );
        sb.write_global_config(&config);
    }

    #[test]
    #[serial]
    fn precedence_is_env_then_flag_then_marker() {
        let sb = Sandbox::new();
        sb.write_global(&[("a", DEV), ("b", PROD), ("c", "https://c.example.com")]);
        sb.write_marker("a");
        let name = |flag| resolve_here(&pmcp(), flag).unwrap().unwrap();
        assert_eq!(name(None).name.as_deref(), Some("a"));
        assert_eq!(name(None).name_source, Some(TargetSource::WorkspaceMarker));
        assert_eq!(name(Some("b")).name.as_deref(), Some("b"));
        std::env::set_var("PMCP_TARGET", "c");
        assert_eq!(name(Some("b")).name.as_deref(), Some("c"));
    }

    #[test]
    #[serial]
    fn only_targets_of_the_needed_type_are_counted() {
        let sb = Sandbox::new();
        mixed(&sb);
        let picked = |need: Need| resolve_here(&need, None).unwrap().and_then(|r| r.name);
        assert_eq!(picked(pmcp()).as_deref(), Some("dev"));
        assert_eq!(
            picked(Need::of_type("aws-lambda", "deploy")).as_deref(),
            Some("customer")
        );
        assert_eq!(picked(Need::of_type("google-cloud-run", "deploy")), None);
        assert_eq!(picked(Need::Named), None);
        assert_eq!(picked(Need::Nothing), None);
    }

    #[test]
    #[serial]
    fn a_named_target_of_the_wrong_type_is_refused() {
        let sb = Sandbox::new();
        mixed(&sb);
        refused(
            resolve_here(&pmcp(), Some("customer")),
            &["customer", "aws-lambda", "this command", "pmcp-run"],
        );
        sb.write_marker("customer");
        refused(resolve_here(&pmcp(), None), &["customer"]);
    }

    #[test]
    #[serial]
    fn a_named_target_must_also_agree_with_the_second_source() {
        let sb = Sandbox::new();
        mixed(&sb);
        let need = Need::Type(TypeNeed {
            kind: "aws-lambda".into(),
            because: "--target-type".into(),
            also: Some((PMCP_RUN.into(), ".pmcp/deploy.toml".into())),
            ignore_other_marker: false,
        });
        refused(
            resolve_here(&need, Some("customer")),
            &["customer", ".pmcp/deploy.toml", "pmcp-run"],
        );
    }

    #[test]
    #[serial]
    fn init_ignores_a_marker_of_another_type_but_not_a_flag() {
        let sb = Sandbox::new();
        mixed(&sb);
        sb.write_marker("dev");
        let need = Need::Type(TypeNeed {
            kind: "aws-lambda".into(),
            because: "--target-type".into(),
            also: None,
            ignore_other_marker: true,
        });
        let picked = resolve_here(&need, None).unwrap().unwrap();
        assert_eq!(picked.name.as_deref(), Some("customer"));
        refused(resolve_here(&need, Some("dev")), &["dev"]);
    }

    #[test]
    #[serial]
    fn a_marker_does_not_block_a_type_that_no_target_can_have() {
        let sb = Sandbox::new();
        mixed(&sb);
        sb.write_marker("dev");
        let need = Need::of_type("azure-container-apps", ".pmcp/deploy.toml");
        assert!(resolve_here(&need, None).unwrap().is_none());
        refused(resolve_here(&need, Some("dev")), &["dev", "pmcp-run"]);
    }

    #[test]
    #[serial]
    fn the_only_target_must_also_match_deploy_toml() {
        let sb = Sandbox::new();
        sb.write_global(&[("dev", "https://dev.example.com")]);
        let need = Need::Type(TypeNeed {
            kind: PMCP_RUN.into(),
            because: "--target-type".into(),
            also: Some(("aws-lambda".into(), ".pmcp/deploy.toml".into())),
            ignore_other_marker: false,
        });
        refused(resolve_here(&need, None), &["deploy.toml", "aws-lambda"]);
    }

    #[test]
    #[serial]
    fn a_relative_directory_finds_the_project_above_it() {
        let sb = Sandbox::new();
        sb.write_global(&[("other-team", "https://other.example.com")]);
        sb.write_project(&[("dev", "https://dev.example.com")]);
        let servers = sb.workspace().join("servers");
        std::fs::create_dir_all(servers.join("chess")).unwrap();
        std::env::set_current_dir(&servers).unwrap();
        for relative in ["chess", "../servers/chess", ".."] {
            let settings = TargetSettings::load_from(relative.as_ref()).unwrap();
            let names: Vec<_> = settings.config.targets.keys().collect();
            assert_eq!(names, ["dev"], "{relative}");
        }
    }

    #[test]
    #[serial]
    fn the_public_default_needs_an_absence_of_targets() {
        let sb = Sandbox::new();
        let url = |r: &ResolvedTarget| r.api_url().unwrap().value.clone();
        let resolved = resolve_here(&pmcp(), None).unwrap().unwrap();
        assert_eq!(
            (resolved.name.as_deref(), url(&resolved)),
            (None, PUBLIC_API_URL.into())
        );

        std::env::set_var("PMCP_API_URL", format!("{DEV}/"));
        let resolved = resolve_here(&pmcp(), None).unwrap().unwrap();
        assert_eq!(url(&resolved), DEV);
        std::env::remove_var("PMCP_API_URL");

        sb.write_global(&[("dev", DEV), ("prod", PROD)]);
        refused(resolve_here(&pmcp(), None), &["dev, prod", "--target"]);
        // An entry with a reserved name still counts as a defined target.
        sb.write_global(&[("pmcp-run", DEV)]);
        refused(resolve_here(&pmcp(), None), &["reserved", "Rename"]);
    }

    #[test]
    #[serial]
    fn an_endpoint_variable_may_only_agree() {
        let sb = Sandbox::new();
        sb.write_global(&[("dev", DEV)]);
        for key in API_URL_VARS {
            std::env::set_var(key, "HTTPS://dev.example.com/");
            assert!(resolve_here(&pmcp(), None).is_ok(), "{key} agrees");
            std::env::set_var(key, PROD);
            refused(resolve_here(&pmcp(), None), &[key, PROD, DEV, "dev"]);
            std::env::remove_var(key);
        }
    }

    #[test]
    #[serial]
    fn a_pmcp_run_target_needs_an_api_url() {
        let sb = Sandbox::new();
        let mut config = TargetConfigV1::empty();
        config
            .targets
            .insert("dev".into(), TargetEntry::PmcpRun(PmcpRunEntry::default()));
        sb.write_global_config(&config);
        refused(resolve_here(&pmcp(), None), &["dev", "api_url"]);
    }

    #[test]
    #[serial]
    fn a_type_name_is_refused_even_when_no_target_is_used() {
        let sb = Sandbox::new();
        sb.write_global(&[("dev", DEV)]);
        std::env::set_var("PMCP_TARGET", "dev");
        for need in [Need::Nothing, pmcp()] {
            refused(
                resolve_here(&need, Some("aws-lambda")),
                &[
                    "`aws-lambda` is a target type",
                    "--target-type aws-lambda",
                    "dev",
                ],
            );
        }
    }

    #[test]
    #[serial]
    fn an_unknown_name_lists_the_file_and_the_names() {
        let sb = Sandbox::new();
        sb.write_project(&[("dev", DEV)]);
        refused(
            resolve_here(&pmcp(), Some("prod")),
            &["'prod'", "--target", "dev", "targets.toml"],
        );
    }

    #[test]
    #[serial]
    fn a_target_records_its_origin_and_fields() {
        let sb = Sandbox::new();
        mixed(&sb);
        let dev = resolve_here(&pmcp(), None).unwrap().unwrap();
        assert!(dev.origin.unwrap().path.ends_with(".pmcp/config.toml"));
        let field = |name: &str| dev.fields[name].clone();
        assert_eq!(field("aws_profile").value, "dev-profile");
        assert_eq!(field("region").source, TargetSource::Target);
    }

    #[test]
    #[serial]
    fn deploy_toml_fills_in_missing_aws_fields() {
        let sb = Sandbox::new();
        mixed(&sb);
        let mut deploy = make_test_deploy_config_with_region("eu-west-1");
        deploy.aws.as_mut().unwrap().account_id = Some("999888777666".into());
        let settings = TargetSettings::load().unwrap();
        let need = Need::of_type("aws-lambda", "deploy");
        let r = resolve(&need, None, &settings, Some(&deploy))
            .unwrap()
            .unwrap();
        for (name, value) in [("region", "eu-west-1"), ("account_id", "999888777666")] {
            assert_eq!(r.fields[name].value, value);
            assert_eq!(r.fields[name].source, TargetSource::DeployToml);
        }
    }

    #[test]
    #[serial]
    fn deploy_toml_fills_in_missing_gcp_fields() {
        let sb = Sandbox::new();
        let mut config = TargetConfigV1::empty();
        config.targets.insert(
            "prod".into(),
            TargetEntry::GoogleCloudRun(GoogleCloudRunEntry::default()),
        );
        sb.write_global_config(&config);
        let deploy = make_test_deploy_config_with_gcp("prod-billing", "europe-west1");
        let settings = TargetSettings::load().unwrap();
        let need = Need::of_type("google-cloud-run", "deploy");
        let r = resolve(&need, None, &settings, Some(&deploy))
            .unwrap()
            .unwrap();
        for (name, value) in [("region", "europe-west1"), ("gcp_project", "prod-billing")] {
            assert_eq!(r.fields[name].value, value);
            assert_eq!(r.fields[name].source, TargetSource::DeployToml);
        }
    }

    #[test]
    #[serial]
    fn only_aws_variables_are_written_and_existing_ones_stay() {
        let sb = Sandbox::new();
        mixed(&sb);
        std::env::set_var("AWS_REGION", "eu-central-1");
        let dev = resolve_here(&pmcp(), None).unwrap().unwrap();
        inject_resolved_env_into_process(&dev);
        assert_eq!(nonempty_env("AWS_PROFILE").as_deref(), Some("dev-profile"));
        assert_eq!(nonempty_env("AWS_REGION").as_deref(), Some("eu-central-1"));
        assert_eq!(nonempty_env("PMCP_API_URL"), None);
        assert_eq!(
            dev.region().unwrap().shadowing_target_value(),
            Some("us-west-2")
        );
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    fn name() -> impl Strategy<Value = Option<String>> {
        proptest::option::of(prop_oneof![
            Just("a".to_string()),
            Just("b".to_string()),
            Just("unknown".to_string()),
            Just("pmcp-run".to_string()),
            Just("  ".to_string()),
        ])
    }

    fn targets() -> impl Strategy<Value = BTreeMap<String, String>> {
        proptest::collection::btree_map(
            prop_oneof![Just("a"), Just("b"), Just("c"), Just("pmcp-run")].prop_map(str::to_string),
            prop_oneof![Just("pmcp-run"), Just("aws-lambda")].prop_map(str::to_string),
            0..4,
        )
    }

    proptest! {
        #[test]
        fn selection_precedence_holds(
            env in name(), flag in name(), marker in name(), targets in targets(),
        ) {
            let given = [&env, &flag, &marker]
                .into_iter()
                .flatten()
                .map(|v| v.trim())
                .find(|v| !v.is_empty());
            let explicit = explicit_name(env.as_deref(), flag.as_deref(), marker.as_deref());
            prop_assert_eq!(explicit.as_ref().map(|(n, _)| n.as_str()), given);

            let of_type: Vec<&String> = targets
                .iter()
                .filter(|(_, kind)| *kind == PMCP_RUN)
                .map(|(name, _)| name)
                .collect();
            let selected = select(explicit, &targets, &Need::pmcp_run("test"));
            match (given, selected) {
                (Some(n), Ok(Some((got, _)))) => {
                    prop_assert_eq!(n, got.as_str());
                    prop_assert!(of_type.contains(&&got) && !is_target_type(&got));
                },
                (Some(n), Err(_)) => prop_assert!(
                    is_target_type(n) || !of_type.iter().any(|t| t.as_str() == n)
                ),
                (None, Ok(Some((got, _)))) => {
                    prop_assert_eq!(of_type, vec![&got]);
                    prop_assert!(!is_target_type(&got));
                },
                (None, Ok(None)) => prop_assert!(of_type.is_empty()),
                (None, Err(_)) => prop_assert!(
                    of_type.len() > 1 || of_type.iter().any(|n| is_target_type(n))
                ),
                (Some(n), Ok(None)) => prop_assert!(false, "{n} was dropped"),
            }
        }

        #[test]
        fn field_precedence_holds(
            env in proptest::option::of("[a-z]{0,3}"),
            target in proptest::option::of("[a-z]{0,3}"),
            deploy in proptest::option::of("[a-z]{0,3}"),
        ) {
            let expected = [&env, &target, &deploy].into_iter().flatten().find(|s| !s.is_empty());
            let got = pick_first(env.clone(), target.clone(), deploy.clone());
            prop_assert_eq!(got.as_ref().map(|f| &f.value), expected);
        }
    }
}
