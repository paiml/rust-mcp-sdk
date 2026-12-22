//! `cargo pmcp configure show [<name>]` — inspect resolved or raw target config.
//!
//! Default: each field with the source of its value (environment > target).
//! `--raw`: prints only the stored target block.

use anyhow::{bail, Context, Result};
use clap::Args;

use crate::commands::configure::config::TargetEntry;
use crate::commands::configure::resolver::{describe, explicit_for, ResolvedField, TargetSource};
use crate::commands::configure::settings::TargetSettings;
use crate::commands::GlobalFlags;

/// Arguments for `cargo pmcp configure show`.
#[derive(Debug, Args)]
pub struct ShowArgs {
    /// Target name. If omitted, uses the active target (.pmcp/active-target).
    pub name: Option<String>,

    /// Show only the stored target block (no precedence merge, no source attribution).
    #[arg(long)]
    pub raw: bool,
}

/// Execute `cargo pmcp configure show`.
pub fn execute(args: ShowArgs, _gf: &GlobalFlags) -> Result<()> {
    let settings = TargetSettings::load()?;
    let name = match args.name {
        Some(n) => n,
        None => active_or_fail(&settings)?,
    };

    let entry = settings.config.targets.get(&name).with_context(|| {
        format!(
            "target '{}' not found in {} — run `cargo pmcp configure add {}`",
            name, settings.origin, name
        )
    })?;

    if args.raw {
        print_raw(&name, entry)
    } else {
        print_with_sources(&name, &settings)
    }
}

/// The active target when no `<name>` was given: `PMCP_TARGET`, else the marker.
fn active_or_fail(settings: &TargetSettings) -> Result<String> {
    match explicit_for(None, settings)? {
        Some((name, _)) => Ok(name),
        None => bail!(
            "no `<name>` provided and no active target set.\n  \
             Either run `cargo pmcp configure use <name>` first, or pass a name: `cargo pmcp configure show <name>`.\n  \
             (settings: {})",
            settings.origin
        ),
    }
}

/// Print the stored target block as TOML — same format the user would write
/// into config.toml. No precedence merge; no source attribution.
fn print_raw(name: &str, entry: &TargetEntry) -> Result<()> {
    // Use owned TargetEntry::clone so the wrapper map can serialize without borrowed-ref complications.
    let mut inner = std::collections::BTreeMap::new();
    inner.insert(name.to_string(), entry.clone());
    let mut top = std::collections::BTreeMap::new();
    top.insert("targets", inner);
    let s = toml::to_string_pretty(&top)?;
    // Data → stdout per Phase 74 D-11.
    println!("{}", s);
    Ok(())
}

/// Print every field with the source of its value, in the banner's order.
fn print_with_sources(name: &str, settings: &TargetSettings) -> Result<()> {
    let target = describe(name, TargetSource::Target, settings, None)?;
    println!("→ Target: {} ({})", name, target.kind);
    println!("  defined in  = {}", settings.origin);
    print_field("api_url    ", target.api_url());
    print_field("aws_profile", target.aws_profile());
    print_field("region     ", target.region());
    for (label, field) in [
        ("account_id ", target.account_id()),
        ("gcp_project", target.gcp_project()),
        ("api_token_env", target.api_token_env()),
    ] {
        if field.is_some() {
            print_field(label, field);
        }
    }
    if let Ok(deployment) = target.deployment() {
        println!("  login       = {}", deployment.login_state());
    }
    Ok(())
}

/// Format a resolved field with its source label. `<unset>` when None.
fn print_field(label: &str, field: Option<&ResolvedField>) {
    match field {
        Some(f) => {
            println!("  {} = {}  (source: {})", label, f.value, f.source.label());
        },
        None => println!("  {} = <unset>", label),
    }
}

// =============================
// Unit tests
// =============================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::configure::config::{
        CloudflareWorkersEntry, PmcpRunEntry, TargetConfigV1, TargetEntry,
    };
    use crate::commands::configure::test_env::Sandbox;
    use serial_test::serial;

    /// Run `f` with HOME and CWD overridden to fresh tempdirs (with a Cargo.toml
    /// in CWD so `find_workspace_root` succeeds when invoked). Restores both after.
    /// Use `#[serial]` on tests using this helper.
    fn run_in_isolated_home<F, R>(f: F) -> R
    where
        F: FnOnce(&std::path::Path) -> R,
    {
        let home_tmp = tempfile::tempdir().unwrap();
        let ws_tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            ws_tmp.path().join("Cargo.toml"),
            "[package]\nname=\"x\"\nversion=\"0.0.0\"\n",
        )
        .unwrap();
        let saved_home = std::env::var_os("HOME");
        let saved_cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        let saved_target = std::env::var_os("PMCP_TARGET");
        std::env::set_var("HOME", home_tmp.path());
        std::env::remove_var("PMCP_TARGET");
        std::env::set_current_dir(ws_tmp.path()).unwrap();

        let r = f(home_tmp.path());

        let _ = std::env::set_current_dir(&saved_cwd);
        match saved_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match saved_target {
            Some(v) => std::env::set_var("PMCP_TARGET", v),
            None => std::env::remove_var("PMCP_TARGET"),
        }
        r
    }

    fn write_target(home: &std::path::Path, name: &str) {
        let path = home.join(".pmcp").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut cfg = TargetConfigV1::read(&path).unwrap_or_else(|_| TargetConfigV1::empty());
        cfg.targets.insert(
            name.into(),
            TargetEntry::PmcpRun(PmcpRunEntry {
                api_url: Some("https://x".into()),
                aws_profile: Some("dev".into()),
                region: Some("us-west-2".into()),
            }),
        );
        cfg.write_atomic(&path).unwrap();
    }

    #[test]
    #[serial]
    fn show_with_explicit_name_succeeds() {
        run_in_isolated_home(|home| {
            write_target(home, "dev");
            let gf = GlobalFlags::default();
            execute(
                ShowArgs {
                    name: Some("dev".into()),
                    raw: false,
                },
                &gf,
            )
            .unwrap();
        });
    }

    #[test]
    #[serial]
    fn show_unknown_target_errors() {
        run_in_isolated_home(|home| {
            write_target(home, "dev");
            let gf = GlobalFlags::default();
            let err = execute(
                ShowArgs {
                    name: Some("nonexistent".into()),
                    raw: false,
                },
                &gf,
            )
            .unwrap_err();
            assert!(err.to_string().contains("not found"), "got: {err}");
        });
    }

    #[test]
    #[serial]
    fn show_no_arg_no_active_errors() {
        run_in_isolated_home(|home| {
            write_target(home, "dev");
            // No active marker, no PMCP_TARGET env (cleared by helper).
            let gf = GlobalFlags::default();
            let err = execute(
                ShowArgs {
                    name: None,
                    raw: false,
                },
                &gf,
            )
            .unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("no") && msg.contains("active"), "got: {err}");
        });
    }

    #[test]
    #[serial]
    fn show_raw_succeeds() {
        run_in_isolated_home(|home| {
            write_target(home, "dev");
            let gf = GlobalFlags::default();
            execute(
                ShowArgs {
                    name: Some("dev".into()),
                    raw: true,
                },
                &gf,
            )
            .unwrap();
        });
    }

    #[test]
    #[serial]
    fn cloudflare_fields_are_shown_and_there_is_no_login() {
        let sb = Sandbox::new();
        let mut config = TargetConfigV1::empty();
        config.targets.insert(
            "edge".into(),
            TargetEntry::CloudflareWorkers(CloudflareWorkersEntry {
                account_id: "A".into(),
                api_token_env: "T".into(),
            }),
        );
        sb.write_global_config(&config);
        let settings = TargetSettings::load().unwrap();
        let target = describe("edge", TargetSource::Target, &settings, None).unwrap();
        assert_eq!(target.account_id().unwrap().value, "A");
        assert_eq!(target.api_token_env().unwrap().value, "T");
        assert!(target.api_url().is_none());
        assert!(target.deployment().is_err());
    }

    #[test]
    #[serial]
    fn show_default_uses_resolver_sources() {
        // Plan 06 enrichment: `configure show <name>` default form must call the resolver
        // and label fields with their real sources (env / target / etc) — not the Plan 05
        // placeholder `(source: target)`.
        run_in_isolated_home(|home| {
            let path = home.join(".pmcp").join("config.toml");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut cfg = TargetConfigV1::empty();
            cfg.targets.insert(
                "dev".into(),
                TargetEntry::PmcpRun(PmcpRunEntry {
                    api_url: Some("https://x".into()),
                    aws_profile: Some("p".into()),
                    region: Some("us-west-2".into()),
                }),
            );
            cfg.write_atomic(&path).unwrap();
            let gf = GlobalFlags::default();
            // execute prints to stdout in real run; here we only verify it does not error.
            execute(
                ShowArgs {
                    name: Some("dev".into()),
                    raw: false,
                },
                &gf,
            )
            .unwrap();
        });
    }
}
