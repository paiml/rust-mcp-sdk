//! Test-only isolation for code that reads `HOME`, the current directory and
//! the target-related environment variables.
//!
//! Use it in `#[serial]` tests: all three are process-wide.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::commands::configure::config::{PmcpRunEntry, TargetConfigV1, TargetEntry};
use crate::commands::configure::settings::project_file;

/// Every variable that can change which target or endpoint is used.
const ISOLATED_VARS: &[&str] = &[
    "HOME",
    "PMCP_TARGET",
    "PMCP_API_URL",
    "PMCP_RUN_API_URL",
    "PMCP_RUN_GRAPHQL_URL",
    "PMCP_RUN_COGNITO_CLIENT_ID",
    "PMCP_RUN_COGNITO_DOMAIN",
    "PMCP_ACCESS_TOKEN",
    "PMCP_ID_TOKEN",
    "PMCP_CLIENT_ID",
    "PMCP_CLIENT_SECRET",
    "AWS_PROFILE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "GOOGLE_CLOUD_PROJECT",
];

/// A temporary home and workspace. Everything is restored on drop, including
/// when a test panics.
pub struct Sandbox {
    home: tempfile::TempDir,
    workspace: tempfile::TempDir,
    saved_vars: Vec<(&'static str, Option<OsString>)>,
    saved_cwd: PathBuf,
}

impl Sandbox {
    /// Enter a fresh sandbox; the workspace holds a minimal `Cargo.toml`.
    pub fn new() -> Self {
        let home = tempfile::tempdir().expect("home tempdir");
        let workspace = tempfile::tempdir().expect("workspace tempdir");
        std::fs::write(
            workspace.path().join("Cargo.toml"),
            "[package]\nname=\"x\"\nversion=\"0.0.0\"\n",
        )
        .expect("Cargo.toml");

        let saved_vars = ISOLATED_VARS
            .iter()
            .map(|k| (*k, std::env::var_os(k)))
            .collect();
        let saved_cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        for key in ISOLATED_VARS {
            std::env::remove_var(key);
        }
        std::env::set_var("HOME", home.path());
        std::env::set_current_dir(workspace.path()).expect("enter workspace");
        Self {
            home,
            workspace,
            saved_vars,
            saved_cwd,
        }
    }

    /// The temporary home directory.
    pub fn home(&self) -> &Path {
        self.home.path()
    }

    /// The temporary workspace, which is also the current directory.
    pub fn workspace(&self) -> &Path {
        self.workspace.path()
    }

    /// Define pmcp-run targets `(name, api_url)` in the global file.
    pub fn write_global(&self, targets: &[(&str, &str)]) {
        self.write_global_config(&pmcp_run_config(targets));
    }

    /// Write `config` as the global file.
    pub fn write_global_config(&self, config: &TargetConfigV1) {
        config
            .write_atomic(&self.home().join(".pmcp").join("config.toml"))
            .expect("global config");
    }

    /// Define pmcp-run targets `(name, api_url)` in the project file.
    pub fn write_project(&self, targets: &[(&str, &str)]) {
        pmcp_run_config(targets)
            .write_project_file(&project_file(self.workspace()))
            .expect("project config");
    }

    /// Write the workspace's active-target marker.
    pub fn write_marker(&self, name: &str) {
        let dir = self.workspace().join(".pmcp");
        std::fs::create_dir_all(&dir).expect(".pmcp");
        std::fs::write(dir.join("active-target"), format!("{name}\n")).expect("marker");
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.saved_cwd);
        for (key, value) in &self.saved_vars {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// A settings file with one pmcp-run target per `(name, api_url)`.
pub fn pmcp_run_config(targets: &[(&str, &str)]) -> TargetConfigV1 {
    let mut config = TargetConfigV1::empty();
    for (name, api_url) in targets {
        config.targets.insert(
            (*name).to_string(),
            TargetEntry::PmcpRun(PmcpRunEntry {
                api_url: Some((*api_url).to_string()),
                aws_profile: None,
                region: None,
            }),
        );
    }
    config
}
