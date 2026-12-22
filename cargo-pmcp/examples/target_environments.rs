//! Two pmcp.run environments, dev and prod, used side by side.
//!
//! ```text
//! cargo run -p cargo-pmcp --example target_environments
//! ```
//!
//! Writes a project's `.pmcp/targets.toml` in a temporary directory, reads it
//! back, and shows that each environment keeps its login in its own file. That
//! is why switching between them needs no new login. It contacts no server and
//! does not touch your `~/.pmcp`.

use anyhow::Result;
use cargo_pmcp::test_support::configure_config::{PmcpRunEntry, TargetConfigV1, TargetEntry};
use cargo_pmcp::test_support::endpoint_key::{endpoint_key, normalize_api_url};

fn main() -> Result<()> {
    let project = tempfile::tempdir()?;
    let file = project.path().join(".pmcp").join("targets.toml");

    let mut config = TargetConfigV1::empty();
    for (name, api_url) in [
        ("dev", "https://dev.pmcp.example.com/"),
        ("prod", "https://prod.pmcp.example.com"),
    ] {
        let entry = PmcpRunEntry {
            api_url: Some(normalize_api_url(api_url)?),
            aws_profile: None,
            region: None,
        };
        config
            .targets
            .insert(name.to_string(), TargetEntry::PmcpRun(entry));
    }
    config.write_project_file(&file)?;
    println!(".pmcp/targets.toml, committed with the project:\n");
    println!("{}", std::fs::read_to_string(&file)?);

    println!("Each environment keeps its own login:\n");
    let mut keys = Vec::new();
    for (name, entry) in &TargetConfigV1::read(&file)?.targets {
        let TargetEntry::PmcpRun(target) = entry else {
            unreachable!("only pmcp-run targets were written");
        };
        let key = endpoint_key(target.api_url.as_deref().unwrap_or_default());
        println!("  {name:<5} ~/.pmcp/sessions/{key}.toml");
        keys.push(key);
    }
    assert_ne!(keys[0], keys[1], "two environments never share a login");

    println!(
        "
Log in once to each:

  cargo pmcp deploy login --target dev
  cargo pmcp deploy login --target prod

Then switch for the workspace, or for one command:

  cargo pmcp configure use dev
  cargo pmcp deploy
  cargo pmcp deploy --target prod"
    );
    Ok(())
}
