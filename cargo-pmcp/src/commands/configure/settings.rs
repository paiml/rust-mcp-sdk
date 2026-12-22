//! Which settings file defines the targets for this invocation.
//!
//! There are two levels:
//!
//! - **Project:** `.pmcp/targets.toml` in the start directory or its nearest
//!   ancestor that has one. It is meant to be committed and holds no secrets.
//! - **Global:** `~/.pmcp/config.toml`.
//!
//! They are never merged. When a project file is found, only its targets are
//! selectable, so teams sharing one OS account cannot reach each other's
//! environments through a typo.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::commands::configure::config::{default_user_config_path, TargetConfigV1};
use crate::commands::configure::use_cmd::read_active_marker;
use crate::commands::configure::workspace::find_workspace_root_from;

/// File name of the project settings, inside the project's `.pmcp` directory.
pub const PROJECT_TARGETS_FILE: &str = "targets.toml";

/// Which level a settings file belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsLevel {
    /// `<project>/.pmcp/targets.toml`.
    Project,
    /// `~/.pmcp/config.toml`.
    Global,
}

impl std::fmt::Display for SettingsLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Project => "project",
            Self::Global => "global",
        })
    }
}

/// The file a target was defined in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsOrigin {
    /// Project or global.
    pub level: SettingsLevel,
    /// Absolute path of the file.
    pub path: PathBuf,
}

impl std::fmt::Display for SettingsOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.path.display(), self.level)
    }
}

/// The one settings file that applies, and the targets it defines.
#[derive(Debug, Clone)]
pub struct TargetSettings {
    /// Where the targets come from.
    pub origin: SettingsOrigin,
    /// The parsed file; empty when the global file does not exist.
    pub config: TargetConfigV1,
    /// Directory whose `.pmcp/active-target` applies, if there is one.
    pub marker_root: Option<PathBuf>,
}

impl TargetSettings {
    /// Load the settings that apply to the current directory.
    pub fn load() -> Result<Self> {
        let cwd = std::env::current_dir().context("Failed to get current directory")?;
        Self::load_from(&cwd)
    }

    /// Load the settings that apply to `start`.
    ///
    /// `start` is made absolute first: a relative path has no ancestors above
    /// the current directory, so the project's file would be missed.
    pub fn load_from(start: &Path) -> Result<Self> {
        let start = &start
            .canonicalize()
            .with_context(|| format!("Could not open {}", start.display()))?;
        if let Some(root) = find_project_root(start) {
            let path = project_file(&root);
            return Ok(Self {
                config: TargetConfigV1::read(&path)?,
                origin: SettingsOrigin {
                    level: SettingsLevel::Project,
                    path,
                },
                marker_root: Some(root),
            });
        }
        let path = default_user_config_path();
        Ok(Self {
            config: TargetConfigV1::read(&path)?,
            origin: SettingsOrigin {
                level: SettingsLevel::Global,
                path,
            },
            marker_root: find_workspace_root_from(start).ok(),
        })
    }

    /// The target named by `.pmcp/active-target`, if any.
    pub fn active_marker(&self) -> Result<Option<String>> {
        self.marker_root
            .as_deref()
            .map_or(Ok(None), read_active_marker)
    }
}

/// Path of the project settings file under `root`.
pub fn project_file(root: &Path) -> PathBuf {
    root.join(".pmcp").join(PROJECT_TARGETS_FILE)
}

/// Nearest ancestor-or-self of `start` that holds `.pmcp/targets.toml`.
///
/// The home directory is skipped: `~/.pmcp` is the global level, and treating
/// it as a project would hide every global target for the whole account.
pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    let home = dirs::home_dir().map(|h| canonical(&h));
    start
        .ancestors()
        .filter(|dir| home.as_deref() != Some(canonical(dir).as_path()))
        .find(|dir| project_file(dir).is_file())
        .map(Path::to_path_buf)
}

/// `path` with symlinks resolved, or unchanged when that is not possible.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// True when `dir` is the user's home directory.
pub fn is_home(dir: &Path) -> bool {
    dirs::home_dir().is_some_and(|h| canonical(&h) == canonical(dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::configure::test_env::Sandbox;
    use serial_test::serial;

    #[test]
    #[serial]
    fn project_file_replaces_the_global_one() {
        let sb = Sandbox::new();
        sb.write_global(&[("global-only", "https://g.example.com")]);
        sb.write_project(&[("dev", "https://dev.example.com")]);

        let settings = TargetSettings::load().unwrap();
        assert_eq!(settings.origin.level, SettingsLevel::Project);
        assert_eq!(
            settings.config.targets.keys().collect::<Vec<_>>(),
            vec!["dev"]
        );
    }

    #[test]
    #[serial]
    fn a_nested_directory_finds_the_project_file_above_it() {
        let sb = Sandbox::new();
        sb.write_project(&[("dev", "https://dev.example.com")]);
        let nested = sb.workspace().join("servers").join("one");
        std::fs::create_dir_all(&nested).unwrap();

        let settings = TargetSettings::load_from(&nested).unwrap();
        assert_eq!(settings.origin.level, SettingsLevel::Project);
        assert_eq!(
            settings.marker_root.map(|p| canonical(&p)),
            Some(canonical(sb.workspace()))
        );
    }

    #[test]
    #[serial]
    fn a_secrets_config_alone_does_not_hide_global_targets() {
        let sb = Sandbox::new();
        sb.write_global(&[("dev", "https://g.example.com")]);
        std::fs::create_dir_all(sb.workspace().join(".pmcp")).unwrap();
        std::fs::write(
            sb.workspace().join(".pmcp/config.toml"),
            "provider = \"local\"\n",
        )
        .unwrap();

        let settings = TargetSettings::load().unwrap();
        assert_eq!(settings.origin.level, SettingsLevel::Global);
        assert_eq!(
            settings.config.targets.keys().collect::<Vec<_>>(),
            vec!["dev"]
        );
    }

    #[test]
    #[serial]
    fn a_targets_file_in_the_home_directory_is_not_a_project() {
        let sb = Sandbox::new();
        std::fs::create_dir_all(sb.home().join(".pmcp")).unwrap();
        std::fs::write(project_file(sb.home()), "schema_version = 1\n").unwrap();
        assert!(find_project_root(sb.home()).is_none());
    }
}
