//! Upload test scenarios to pmcp.run

use anyhow::{Context, Result};
use colored::Colorize;
use std::path::PathBuf;

use crate::commands::GlobalFlags;
use crate::deployment::targets::pmcp_run::{auth, graphql};

/// Upload test scenarios to pmcp.run for scheduled testing
pub async fn execute(
    server_id: String,
    paths: Vec<PathBuf>,
    name: Option<String>,
    description: Option<String>,
    global_flags: &GlobalFlags,
) -> Result<()> {
    // Phase 77 banner — emit before any AWS/pmcp.run upload call. Idempotent (OnceLock-guarded).
    let project_root =
        crate::commands::configure::workspace::find_workspace_root().unwrap_or_else(|_| {
            std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
        });
    if let Ok(Some(resolved)) =
        crate::commands::configure::resolver::resolve_target(None, None, &project_root, None)
    {
        let _ = crate::commands::configure::banner::emit_resolved_banner_once(
            &resolved,
            global_flags.quiet,
        );
    }

    if global_flags.should_output() {
        println!(
            "\n{}",
            "Uploading test scenarios to pmcp.run".bright_cyan().bold()
        );
        println!(
            "{}",
            "─────────────────────────────────────────".bright_cyan()
        );
    }

    // Choose the files BEFORE asking for credentials: the pmcp.run runner has
    // no browser, so a scenario that requires UI is never uploaded.
    let scenario_files = select_uploads(paths, global_flags)?;

    // Get credentials
    let credentials = auth::get_credentials().await?;

    if global_flags.should_output() {
        println!(
            "  {} Found {} scenario file(s)",
            "→".blue(),
            scenario_files.len()
        );
        println!("  {} Server ID: {}", "→".blue(), server_id);
    }

    let mut uploaded = 0;
    let mut failed = 0;

    for file_path in scenario_files {
        let scenario_name = name
            .clone()
            .unwrap_or_else(|| file_stem_or_unnamed(&file_path));

        if global_flags.should_output() {
            println!("\n  Uploading: {}", file_path.display());
        }

        if upload_one_scenario(
            &credentials.access_token,
            &server_id,
            &scenario_name,
            description.as_deref(),
            &file_path,
            global_flags,
        )
        .await?
        {
            uploaded += 1;
        } else {
            failed += 1;
        }
    }

    if global_flags.should_output() {
        println!();
        println!(
            "{}",
            "═════════════════════════════════════════".bright_cyan()
        );

        if failed == 0 {
            println!(
                "{} Uploaded {} scenario(s) successfully!",
                "✓".green().bold(),
                uploaded
            );
            println!();
            println!("{}", "Next steps:".bright_white().bold());
            println!(
                "  - View scenarios at: https://pmcp.run/servers/{}",
                server_id
            );
            println!("  - Configure scheduled testing in the dashboard");
            println!(
                "  - Or run tests manually: cargo pmcp test remote --server {}",
                server_id
            );
        } else {
            println!(
                "{} Uploaded {} scenario(s), {} failed",
                "⚠".yellow().bold(),
                uploaded,
                failed
            );
        }

        println!(
            "{}",
            "═════════════════════════════════════════".bright_cyan()
        );
    }

    if failed > 0 && uploaded == 0 {
        anyhow::bail!("All scenario uploads failed");
    }

    Ok(())
}

/// Walk the input paths and collect .yaml/.yml files (directory-recursive
/// one level only; single-file inputs accepted verbatim). Bails on missing
/// paths.
fn collect_scenario_files(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let mut scenario_files: Vec<PathBuf> = Vec::new();

    for path in paths {
        if path.is_dir() {
            collect_yaml_files_from_dir(&path, &mut scenario_files)?;
        } else if path.exists() {
            scenario_files.push(path);
        } else {
            anyhow::bail!("Path does not exist: {}", path.display());
        }
    }

    Ok(scenario_files)
}

/// Collect the scenario files under `paths`, print one warning per file that
/// is skipped (when output is on), and fail when nothing is left to upload.
fn select_uploads(paths: Vec<PathBuf>, global_flags: &GlobalFlags) -> Result<Vec<PathBuf>> {
    let (uploadable, skipped) = partition_uploadable(collect_scenario_files(paths)?);
    if global_flags.should_output() {
        for (file, reason) in &skipped {
            println!("  {} Skipping {}: {}", "⚠".yellow(), file.display(), reason);
        }
    }
    require_uploadable(&uploadable, skipped.len())?;
    Ok(uploadable)
}

/// Split scenario files into those the pmcp.run runner can run and those it
/// cannot, with the reason for each skipped file.
///
/// The cloud runner has no browser (Research Pitfall 12). A file that parses
/// and `requires_ui()` is skipped, naming its first UI step. A file that does
/// not parse is skipped only when its name ends in `.visual.yaml` or
/// `.visual.yml`, the same name rule `cargo pmcp test run` routes by; any
/// other unparseable file is kept, so the server validates it as before.
fn partition_uploadable(files: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<(PathBuf, String)>) {
    let mut uploadable = Vec::new();
    let mut skipped = Vec::new();
    for file in files {
        match skip_reason(&file) {
            Some(reason) => skipped.push((file, reason)),
            None => uploadable.push(file),
        }
    }
    (uploadable, skipped)
}

/// Why `file` must not be uploaded, or `None` when it may be.
fn skip_reason(file: &std::path::Path) -> Option<String> {
    match mcp_tester::TestScenario::from_file(file) {
        Ok(scenario) => scenario.requires_ui().then(|| {
            let (op_type, step) = scenario.first_ui_step().unwrap_or(("a UI step", "?"));
            format!(
                "requires a browser ({op_type} at step '{step}'); run it locally with cargo pmcp \
                 test run"
            )
        }),
        Err(e) => has_visual_name(file)
            .then(|| format!("named as a visual scenario and does not parse ({e:#})")),
    }
}

/// True when the file name ends in `.visual.yaml` or `.visual.yml`.
fn has_visual_name(file: &std::path::Path) -> bool {
    file.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".visual.yaml") || n.ends_with(".visual.yml"))
}

/// Fail when nothing is left to upload.
fn require_uploadable(uploadable: &[PathBuf], skipped: usize) -> Result<()> {
    if !uploadable.is_empty() {
        return Ok(());
    }
    if skipped > 0 {
        anyhow::bail!("No uploadable scenario files ({skipped} visual scenario file(s) skipped)");
    }
    anyhow::bail!("No scenario files found")
}

/// Push .yaml/.yml files from a directory into `out` (non-recursive).
fn collect_yaml_files_from_dir(dir: &std::path::Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_path = entry.path();
        let ext = file_path.extension().and_then(|s| s.to_str());
        if ext == Some("yaml") || ext == Some("yml") {
            out.push(file_path);
        }
    }
    Ok(())
}

/// Return the file stem of `path` as a String, or "unnamed" if not UTF-8.
fn file_stem_or_unnamed(path: &std::path::Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unnamed")
        .to_string()
}

/// Read, call graphql::upload_test_scenario, and log success/failure. Returns
/// true on success.
async fn upload_one_scenario(
    access_token: &str,
    server_id: &str,
    scenario_name: &str,
    description: Option<&str>,
    file_path: &std::path::Path,
    global_flags: &GlobalFlags,
) -> Result<bool> {
    let content = std::fs::read_to_string(file_path)
        .with_context(|| format!("Failed to read scenario file: {}", file_path.display()))?;

    let format = if file_path.extension().and_then(|s| s.to_str()) == Some("json") {
        "json"
    } else {
        "yaml"
    };

    match graphql::upload_test_scenario(
        access_token,
        server_id,
        scenario_name,
        description,
        &content,
        format,
    )
    .await
    {
        Ok(result) => {
            if global_flags.should_output() {
                println!(
                    "    {} Uploaded as '{}' (v{})",
                    "✓".green(),
                    scenario_name,
                    result.version
                );
            }
            Ok(true)
        },
        Err(e) => {
            println!("    {} Failed: {}", "✗".red(), e);
            Ok(false)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY: &str =
        "name: legacy\nsteps:\n  - name: list\n    operation: { type: list_tools }\n";

    fn w6_w8_text() -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("examples/fixtures/visual/shortlist-w6-w8.visual.yaml");
        std::fs::read_to_string(path).expect("read the W6-W8 scenario")
    }

    fn write(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write a scenario file");
        path
    }

    #[test]
    fn upload_visual_partition_skips_ui_files() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = write(dir.path(), "legacy.yaml", LEGACY);
        // A plain name: it is skipped because it parses and requires UI.
        let visual = write(dir.path(), "shortlist.yaml", &w6_w8_text());
        let (uploadable, skipped) = partition_uploadable(vec![legacy.clone(), visual.clone()]);
        assert_eq!(uploadable, vec![legacy]);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, visual);
    }

    #[test]
    fn upload_visual_reason_names_first_ui_step() {
        let dir = tempfile::tempdir().unwrap();
        let visual = write(dir.path(), "w6.visual.yaml", &w6_w8_text());
        let (uploadable, skipped) = partition_uploadable(vec![visual]);
        assert!(uploadable.is_empty());
        assert_eq!(
            skipped[0].1,
            "requires a browser (ui_open at step 'Show the shortlist'); run it locally with \
             cargo pmcp test run"
        );
    }

    #[test]
    fn upload_visual_unparseable_file_stays_uploadable() {
        let dir = tempfile::tempdir().unwrap();
        let broken = write(dir.path(), "broken.yaml", "name: [unclosed\n");
        assert!(mcp_tester::TestScenario::from_file(&broken).is_err());
        let (uploadable, skipped) = partition_uploadable(vec![broken.clone()]);
        assert_eq!(uploadable, vec![broken]);
        assert!(skipped.is_empty());
    }

    #[test]
    fn upload_visual_malformed_visual_name_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let yaml = write(dir.path(), "broken.visual.yaml", "name: [unclosed\n");
        let yml = write(dir.path(), "broken.visual.yml", "name: [unclosed\n");
        let (uploadable, skipped) = partition_uploadable(vec![yaml.clone(), yml.clone()]);
        assert!(uploadable.is_empty());
        assert_eq!(skipped.len(), 2);
        for ((file, reason), expected) in skipped.iter().zip([yaml, yml]) {
            assert_eq!(*file, expected);
            assert!(
                reason.starts_with("named as a visual scenario and does not parse (")
                    && reason.ends_with(')'),
                "{reason}"
            );
        }
    }

    #[test]
    fn upload_visual_all_visual_input_bails_before_credentials() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "w6.visual.yaml", &w6_w8_text());
        write(dir.path(), "broken.visual.yaml", "name: [unclosed\n");
        let files = collect_scenario_files(vec![dir.path().to_path_buf()]).unwrap();
        let (uploadable, skipped) = partition_uploadable(files);
        let err = require_uploadable(&uploadable, skipped.len()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "No uploadable scenario files (2 visual scenario file(s) skipped)"
        );
        assert_eq!(
            require_uploadable(&[], 0).unwrap_err().to_string(),
            "No scenario files found"
        );
    }
}
