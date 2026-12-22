pub mod add;
pub mod agent;
pub mod app;
pub mod auth;
pub mod auth_cmd;
pub mod configure;
pub mod connect;
pub mod deploy;
pub mod dev;
pub mod doctor;
pub mod flags;
pub mod landing;
pub mod loadtest;
pub mod new;
pub mod package;
pub mod pentest;
pub mod preview;
pub mod schema;
pub mod secret;
pub mod team;
pub mod test;
pub mod validate;
pub mod workbook;

use crate::deployment::targets::pmcp_run::session::{Deployment, Session};

/// Global CLI flags shared across all commands.
///
/// Constructed in `main()` from top-level CLI args and passed to every
/// command handler. The `no_color` field reflects the *resolved* value
/// (CLI flag OR `NO_COLOR` env OR non-TTY), so downstream code can use
/// it directly without re-checking the environment.
///
/// The `quiet` field reflects the *resolved* value after verbose-wins-over-quiet
/// precedence: if both `--verbose` and `--quiet` are passed, quiet is disabled.
#[derive(Clone, Debug, Default)]
pub struct GlobalFlags {
    /// Enable verbose output for debugging.
    ///
    /// Used to resolve quiet precedence (verbose wins over quiet) and by
    /// individual commands for detailed diagnostic output.
    pub verbose: bool,
    /// Suppress colored output (resolved: flag, env, or non-TTY).
    pub no_color: bool,
    /// Suppress all non-error output.
    ///
    /// When active, only error messages (from `anyhow::bail!`, `eprintln!("Error: ...")`)
    /// and explicitly requested output (schema export, test results, secret values) are shown.
    /// All informational, decorative, success, warning, and progress output is suppressed.
    pub quiet: bool,
    /// The target `main` resolved for this command, if it uses one. Commands
    /// read it from here and never look a target or endpoint up themselves.
    pub target: Option<std::sync::Arc<configure::resolver::ResolvedTarget>>,
}

impl GlobalFlags {
    /// Returns true if decorative output should be shown (i.e. not in quiet mode).
    pub fn should_output(&self) -> bool {
        !self.quiet
    }

    /// `subcommand` spelled so that it selects the same target again.
    pub fn command(&self, subcommand: &str) -> String {
        let name = self.target.as_ref().and_then(|t| t.name.as_deref());
        name.map_or_else(
            || format!("cargo pmcp {subcommand}"),
            |name| format!("cargo pmcp {subcommand} --target {name}"),
        )
    }

    /// The pmcp.run deployment selected for this command.
    ///
    /// # Errors
    ///
    /// When no target was resolved, or it is not a pmcp.run target.
    pub fn deployment(&self) -> anyhow::Result<Deployment> {
        self.target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no pmcp.run target was resolved for this command"))?
            .deployment()
    }

    /// An authenticated session on the selected pmcp.run deployment.
    ///
    /// # Errors
    ///
    /// When there is no deployment, or no usable login for it.
    pub async fn pmcp_session(&self) -> anyhow::Result<Session> {
        self.deployment()?.session().await
    }
}
