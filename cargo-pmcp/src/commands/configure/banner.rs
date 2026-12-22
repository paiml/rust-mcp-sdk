//! The header that says which target a command uses.
//!
//! `main` prints it once, to stderr, before the command runs. Field order is FIXED
//! at api_url / aws_profile / region / source / defined in: operators learn to scan
//! known positions.
//!
//! `--quiet` suppresses it, except for the note that `PMCP_TARGET` overrides the
//! project's marker.

use std::io::Write;

use crate::commands::configure::resolver::{
    nonempty_env, ResolvedField, ResolvedTarget, TargetSource, BANNER_FIELD_ENV_BINDINGS,
};

/// Write the banner for `resolved`.
///
/// # Errors
///
/// When `w` fails.
pub fn emit<W: Write>(resolved: &ResolvedTarget, quiet: bool, w: &mut W) -> std::io::Result<()> {
    if let (Some(TargetSource::Env), Some(name), Some((path, marker))) =
        (resolved.name_source, &resolved.name, &resolved.marker)
    {
        if marker != name {
            writeln!(
                w,
                "note: PMCP_TARGET={name} overriding workspace marker ({})",
                path.display()
            )?;
        }
    }
    if quiet {
        return Ok(());
    }
    let Some(name) = &resolved.name else {
        writeln!(
            w,
            "→ No {} target defined; using {}",
            resolved.kind,
            display_field(resolved.api_url())
        )?;
        if let Some(url) = nonempty_env("PMCP_RUN_GRAPHQL_URL") {
            writeln!(w, "  requests go to {url} (from $PMCP_RUN_GRAPHQL_URL)")?;
        }
        return Ok(());
    };

    writeln!(w, "→ Using target: {} ({})", name, resolved.kind)?;
    // FIXED ORDER — do not alphabetize.
    writeln!(w, "  api_url     = {}", display_field(resolved.api_url()))?;
    writeln!(
        w,
        "  aws_profile = {}",
        display_field(resolved.aws_profile())
    )?;
    writeln!(w, "  region      = {}", display_field(resolved.region()))?;
    let marker = resolved.marker.as_ref().map(|(_, name)| name.as_str());
    writeln!(
        w,
        "  source      = {}",
        source_description(resolved.name_source, marker)
    )?;
    if let Some(origin) = &resolved.origin {
        writeln!(w, "  defined in  = {origin}")?;
    }
    emit_env_override_warnings(resolved, w)
}

/// Per-field warning when an env var overrode the target's value. The aggregate
/// `source` line only describes how the target *name* was picked, so without
/// these warnings a stale env var silently misroutes deploys with no
/// operator-visible signal. Suppresses warnings for benign same-value shadows.
fn emit_env_override_warnings<W: Write>(
    resolved: &ResolvedTarget,
    w: &mut W,
) -> std::io::Result<()> {
    let target_name = resolved.name.as_deref().unwrap_or("<unset>");
    for (field, env_var) in BANNER_FIELD_ENV_BINDINGS {
        let Some(f) = resolved.fields.get(*field) else {
            continue;
        };
        if !matches!(f.source, TargetSource::Env) {
            continue;
        }
        let suffix = match (
            f.shadowing_target_value(),
            f.shadowed_target_value.as_deref(),
        ) {
            (Some(tv), _) => format!("target '{target_name}' says {tv}"),
            (None, None) => format!("target '{target_name}' has no {field} field"),
            (None, Some(_)) => continue, // benign same-value shadow
        };
        writeln!(
            w,
            "  ⚠ ENV override: {field} = {} (from ${env_var}; {suffix})",
            f.value
        )?;
    }
    Ok(())
}

fn display_field(field: Option<&ResolvedField>) -> &str {
    field.map_or("<unset>", |f| f.value.as_str())
}

/// How the target was selected. `marker` is the name in `.pmcp/active-target`.
fn source_description(name_source: Option<TargetSource>, marker: Option<&str>) -> String {
    match (name_source, marker) {
        (Some(TargetSource::Env), Some(name)) => {
            format!("PMCP_TARGET env (active marker = {name})")
        },
        (Some(TargetSource::Env), None) => "PMCP_TARGET env (no active marker)".to_string(),
        (Some(TargetSource::Flag), _) => "--target flag".to_string(),
        (Some(TargetSource::WorkspaceMarker), _) => ".pmcp/active-target".to_string(),
        _ => "the only target of this type".to_string(),
    }
}

// =============================
// Unit tests
// =============================
#[cfg(test)]
mod tests {
    use super::*;

    fn make_resolved(name_source: Option<TargetSource>) -> ResolvedTarget {
        // HIGH-3: ResolvedTarget uses BTreeMap<String, ResolvedField> for fields.
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(
            "api_url".into(),
            ResolvedField {
                value: "https://x".into(),
                source: TargetSource::Target,
                shadowed_target_value: None,
            },
        );
        fields.insert(
            "aws_profile".into(),
            ResolvedField {
                value: "p".into(),
                source: TargetSource::Target,
                shadowed_target_value: None,
            },
        );
        fields.insert(
            "region".into(),
            ResolvedField {
                value: "us-west-2".into(),
                source: TargetSource::Target,
                shadowed_target_value: None,
            },
        );
        ResolvedTarget {
            name: Some("dev".into()),
            kind: "pmcp-run".into(),
            fields,
            name_source,
            origin: None,
            marker: Some((".pmcp/active-target".into(), "staging".into())),
        }
    }

    #[test]
    fn banner_field_order_fixed() {
        let resolved = make_resolved(Some(TargetSource::WorkspaceMarker));
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        let api_pos = s.find("api_url").expect("api_url");
        let aws_pos = s.find("aws_profile").expect("aws_profile");
        let region_pos = s.find("region").expect("region");
        let source_pos = s.find("source").expect("source");
        assert!(api_pos < aws_pos, "api_url must come before aws_profile");
        assert!(aws_pos < region_pos, "aws_profile must come before region");
        assert!(region_pos < source_pos, "region must come before source");
    }

    #[test]
    fn pmcp_target_note_fires_when_source_is_env_and_quiet_true() {
        let resolved = make_resolved(Some(TargetSource::Env));
        let mut buf: Vec<u8> = Vec::new();
        // quiet=true: still emit the override note via the unconditional path
        emit(&resolved, true, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("PMCP_TARGET=dev"), "got: {s}");
        assert!(s.contains("overriding workspace marker"), "got: {s}");
        // But NO body when quiet
        assert!(
            !s.contains("→ Using target"),
            "body must be suppressed under quiet; got: {s}"
        );
    }

    #[test]
    fn quiet_suppresses_banner_body_when_source_is_not_env() {
        let resolved = make_resolved(Some(TargetSource::WorkspaceMarker));
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, true, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            s.is_empty(),
            "quiet+marker should produce no output; got: {s:?}"
        );
    }

    #[test]
    fn source_text_is_stable() {
        use TargetSource::{Env, Flag, OnlyTarget, WorkspaceMarker};
        for (source, marker, text) in [
            (Env, Some("dev"), "PMCP_TARGET env (active marker = dev)"),
            (Env, None, "PMCP_TARGET env (no active marker)"),
            (Flag, None, "--target flag"),
            (WorkspaceMarker, Some("dev"), ".pmcp/active-target"),
            (OnlyTarget, None, "the only target of this type"),
        ] {
            assert_eq!(source_description(Some(source), marker), text);
        }
    }

    #[test]
    fn override_note_needs_a_marker_that_differs() {
        let mut resolved = make_resolved(Some(TargetSource::Env));
        for marker in [None, Some((".pmcp/active-target".into(), "dev".into()))] {
            resolved.marker = marker;
            let mut buf: Vec<u8> = Vec::new();
            emit(&resolved, true, &mut buf).unwrap();
            assert!(buf.is_empty());
        }
    }

    #[test]
    #[serial_test::serial]
    fn the_public_service_is_named_when_no_target_is_defined() {
        let mut resolved = make_resolved(None);
        resolved.name = None;
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert_eq!(s, "→ No pmcp-run target defined; using https://x\n");
    }

    /// Replaces a field with an env-sourced value, capturing the prior (target)
    /// value as `shadowed_target_value` so the banner can compare and decide
    /// whether the override is a real conflict or a benign no-op.
    fn make_resolved_with_env_override(field: &str, env_value: &str) -> ResolvedTarget {
        let mut r = make_resolved(Some(TargetSource::WorkspaceMarker));
        let prior_target_value = r.fields.get(field).map(|f| f.value.clone());
        r.fields.insert(
            field.into(),
            ResolvedField {
                value: env_value.into(),
                source: TargetSource::Env,
                shadowed_target_value: prior_target_value,
            },
        );
        r
    }

    #[test]
    fn env_override_warning_fires_for_region_with_aws_region_envvar() {
        // target region = "us-west-2"; env value = "us-east-1" → real conflict.
        let resolved = make_resolved_with_env_override("region", "us-east-1");
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            s.contains("⚠ ENV override: region = us-east-1 (from $AWS_REGION"),
            "expected AWS_REGION warning; got: {s}"
        );
        assert!(
            s.contains("target 'dev' says us-west-2"),
            "warning must include shadowed value; got: {s}"
        );
    }

    #[test]
    fn env_override_warning_fires_for_aws_profile() {
        let resolved = make_resolved_with_env_override("aws_profile", "stale-profile");
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            s.contains("⚠ ENV override: aws_profile = stale-profile (from $AWS_PROFILE"),
            "expected AWS_PROFILE warning; got: {s}"
        );
    }

    #[test]
    fn env_override_warning_silent_when_no_fields_overridden() {
        let resolved = make_resolved(Some(TargetSource::WorkspaceMarker));
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            !s.contains("ENV override"),
            "no warnings expected when all fields come from target; got: {s}"
        );
    }

    #[test]
    fn env_override_warning_silent_when_env_matches_target_value() {
        // Env winner with the same value as the target — benign shadow, NOT a conflict.
        // make_resolved's region = "us-west-2"; env also says "us-west-2".
        let resolved = make_resolved_with_env_override("region", "us-west-2");
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            !s.contains("ENV override"),
            "warning must be suppressed when env value matches target value; got: {s}"
        );
    }

    #[test]
    fn env_override_warning_when_target_has_no_field_uses_no_field_phrasing() {
        // Env value with no shadowed target value — env-only override.
        let mut r = make_resolved(Some(TargetSource::WorkspaceMarker));
        r.fields.insert(
            "region".into(),
            ResolvedField {
                value: "eu-west-1".into(),
                source: TargetSource::Env,
                shadowed_target_value: None,
            },
        );
        let mut buf: Vec<u8> = Vec::new();
        emit(&r, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            s.contains("⚠ ENV override: region = eu-west-1 (from $AWS_REGION"),
            "warning should fire when target has no value; got: {s}"
        );
        assert!(
            s.contains("target 'dev' has no region field"),
            "warning should use 'has no <field> field' phrasing when shadowed value is None; got: {s}"
        );
    }

    #[test]
    fn env_override_warning_appears_after_source_line() {
        // Use a value that differs from target's "https://x" so the warning fires.
        let resolved = make_resolved_with_env_override("region", "eu-west-1");
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, false, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        let source_pos = s.find("source").expect("source line");
        let warn_pos = s.find("ENV override").expect("warning line");
        assert!(
            source_pos < warn_pos,
            "warning must appear AFTER the source line so it reads as an addendum"
        );
    }

    #[test]
    fn med4_d03_override_note_format() {
        // D-03 verbatim: `note: PMCP_TARGET=<env-name> overriding workspace marker (<file-name>)`
        let resolved = make_resolved(Some(TargetSource::Env));
        let mut buf: Vec<u8> = Vec::new();
        emit(&resolved, true, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            s.starts_with("note: PMCP_TARGET=dev overriding workspace marker ("),
            "MED-4: override note prefix must match D-03 verbatim; got: {s}"
        );
        assert!(
            s.contains(")"),
            "MED-4: override note must close the parenthesized file path"
        );
        let first_line = s.split('\n').next().unwrap();
        assert!(
            first_line.ends_with(")"),
            "MED-4: override note line must end with `)`; got: {s:?}"
        );
    }
}
