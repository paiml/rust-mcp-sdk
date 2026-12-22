//! `cargo pmcp configure` — manage named deployment targets.
//!
//! Modeled on `aws configure`. Each named target carries the type (`pmcp-run`,
//! `aws-lambda`, `google-cloud-run`, `cloudflare-workers`), AWS profile, region,
//! and target-type-specific fields. A workspace selects one target as "active"
//! via `.pmcp/active-target` (single-line marker file).
//!
//! Selection order: `PMCP_TARGET` env > `--target` flag > `.pmcp/active-target` >
//! the only target of the type the command needs (see [`resolver`]).
//!
//! Targets live in the project's `.pmcp/targets.toml` when it has one, otherwise in
//! `~/.pmcp/config.toml`; the two are never merged (see [`settings`]).
//! References-only secrets policy (REQ-77-07): no raw credentials persisted.

pub mod add;
pub mod banner;
pub mod config;
pub mod list;
pub mod name_validation;
pub mod resolver;
pub mod settings;
pub mod show;
#[cfg(test)]
pub mod test_env;
pub mod use_cmd;
pub mod workspace;

use anyhow::Result;
use clap::Subcommand;

use super::GlobalFlags;

/// `cargo pmcp configure <subcommand>`
#[derive(Debug, Subcommand)]
pub enum ConfigureCommand {
    /// Define a new named target (in the project's .pmcp/targets.toml or ~/.pmcp/config.toml)
    Add(add::AddArgs),
    /// Activate a target for the current workspace (writes .pmcp/active-target)
    #[command(name = "use")]
    Use(use_cmd::UseArgs),
    /// List all defined targets, marking the active one with `*`
    List(list::ListArgs),
    /// Show resolved configuration for a target with per-field source attribution
    Show(show::ShowArgs),
}

impl ConfigureCommand {
    /// Dispatch the subcommand to its handler.
    pub fn execute(self, global_flags: &GlobalFlags) -> Result<()> {
        match self {
            ConfigureCommand::Add(args) => add::execute(args, global_flags),
            ConfigureCommand::Use(args) => use_cmd::execute(args, global_flags),
            ConfigureCommand::List(args) => list::execute(args, global_flags),
            ConfigureCommand::Show(args) => show::execute(args, global_flags),
        }
    }
}
