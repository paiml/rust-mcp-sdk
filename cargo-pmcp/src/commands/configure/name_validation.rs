//! Shared target-name validation (T-77-03 path-traversal mitigation).
//!
//! Used by `configure add` and `configure use` — both must enforce the same rule
//! to keep `~/.pmcp/config.toml` keys and `.pmcp/active-target` content tractable.

use anyhow::{bail, Result};

/// Every target type `cargo pmcp deploy --target-type` accepts.
///
/// These are reserved: a target named after a type would make `--target
/// pmcp-run` ambiguous again. `reserved_names_match_the_registry` keeps the
/// list equal to the registered backends.
pub const TARGET_TYPES: &[&str] = &[
    "aws-lambda",
    "azure-container-apps",
    "cloudflare-workers",
    "google-cloud-run",
    "pmcp-run",
];

/// True when `name` is a target type, and so cannot name a target.
pub fn is_target_type(name: &str) -> bool {
    TARGET_TYPES.contains(&name)
}

/// [`validate_target_name`], plus the reserved type names. For new targets.
///
/// # Errors
///
/// When the name is malformed or is a target type.
pub fn validate_new_target_name(name: &str) -> Result<()> {
    validate_target_name(name)?;
    if is_target_type(name) {
        bail!("'{name}' is a target type and cannot name a target; use a name such as dev or prod");
    }
    Ok(())
}

/// Validates that `name` matches `[A-Za-z0-9_-]+` and does not start with `-`.
///
/// # Errors
///
/// - empty string
/// - leading `-` (would be confused with a clap flag)
/// - any character outside `[A-Za-z0-9_-]` (rejects `..`, `/`, `\`, spaces, unicode, etc.)
///
/// # Examples
///
/// ```ignore
/// // `commands::configure::*` is bin-only (not exposed via lib.rs per HIGH-1).
/// // Marked `ignore` because doctests compile against the lib target.
/// use cargo_pmcp::commands::configure::name_validation::validate_target_name;
/// assert!(validate_target_name("dev").is_ok());
/// assert!(validate_target_name("prod-east-1").is_ok());
/// assert!(validate_target_name("staging_v2").is_ok());
/// assert!(validate_target_name("../etc").is_err());
/// assert!(validate_target_name("-foo").is_err());
/// assert!(validate_target_name("").is_err());
/// ```
pub fn validate_target_name(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!("target name must not be empty");
    }
    if name.starts_with('-') {
        bail!("target name must not start with '-'");
    }
    for ch in name.chars() {
        if !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-' {
            bail!(
                "target name '{}' contains invalid character '{}' — must match [A-Za-z0-9_-]+",
                name,
                ch
            );
        }
    }
    Ok(())
}

/// clap parser for `--target-type`.
///
/// # Errors
///
/// When `value` is not a target type. The message lists the types, suggests a
/// close one, and points names at `--target`.
pub fn parse_target_type(value: &str) -> Result<String, String> {
    if is_target_type(value) {
        return Ok(value.to_string());
    }
    let hint = near_miss_hint(value)
        .map(|t| format!(". Did you mean `--target-type {t}`?"))
        .unwrap_or_default();
    Err(format!(
        "not a target type (types: {}){hint}. To select a named target, use `--target <name>`",
        TARGET_TYPES.join(", ")
    ))
}

/// Return the first known backend type that `value` is a near-miss of: either
/// `value` is a prefix of the type, or the two are within Levenshtein
/// edit-distance 1. Returns `None` when nothing is close.
fn near_miss_hint(value: &str) -> Option<&'static str> {
    TARGET_TYPES
        .iter()
        .find(|t| t.starts_with(value) || levenshtein_within_one(value, t))
        .copied()
}

/// Returns `true` when `a` and `b` are within Levenshtein edit-distance 1
/// (equal, or differ by a single insertion, deletion, or substitution).
fn levenshtein_within_one(a: &str, b: &str) -> bool {
    let (a, b): (&[u8], &[u8]) = (a.as_bytes(), b.as_bytes());
    let (la, lb) = (a.len(), b.len());
    if la.abs_diff(lb) > 1 {
        return false;
    }
    if la == lb {
        // At most one substitution.
        return a.iter().zip(b).filter(|(x, y)| x != y).count() <= 1;
    }
    // Lengths differ by exactly 1: the longer must contain the shorter with a
    // single character skipped.
    let (short, long) = if la < lb { (a, b) } else { (b, a) };
    let (mut i, mut j, mut skipped) = (0usize, 0usize, false);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            j += 1;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names_match_the_registry() {
        let registry = crate::deployment::TargetRegistry::new();
        let mut ids: Vec<String> = registry.list().iter().map(|t| t.id().to_string()).collect();
        ids.sort();
        assert_eq!(ids, TARGET_TYPES);
    }

    #[test]
    fn type_names_cannot_name_a_new_target() {
        for name in TARGET_TYPES {
            assert!(
                validate_target_name(name).is_ok(),
                "an existing entry loads"
            );
            assert!(validate_new_target_name(name).is_err());
        }
        assert!(validate_new_target_name("pmcp-run-dev").is_ok());
    }

    #[test]
    fn target_type_accepts_types_only() {
        for ty in TARGET_TYPES {
            assert_eq!(parse_target_type(ty).as_deref(), Ok(*ty));
        }
        let error = |value| parse_target_type(value).unwrap_err();
        assert!(error("prod").contains("--target <name>"));
        assert!(!error("prod").contains("Did you mean"));
        assert!(error("aws-lamda").contains("--target-type aws-lambda"));
        assert!(error("google").contains("--target-type google-cloud-run"));
    }

    #[test]
    fn rejects_empty() {
        assert!(validate_target_name("").is_err());
    }

    #[test]
    fn rejects_leading_dash() {
        assert!(validate_target_name("-foo").is_err());
    }

    #[test]
    fn rejects_path_traversal() {
        assert!(validate_target_name("../etc").is_err());
    }

    #[test]
    fn rejects_slash() {
        assert!(validate_target_name("foo/bar").is_err());
    }

    #[test]
    fn rejects_backslash() {
        assert!(validate_target_name("foo\\bar").is_err());
    }

    #[test]
    fn rejects_space() {
        assert!(validate_target_name("foo bar").is_err());
    }

    #[test]
    fn rejects_unicode() {
        assert!(validate_target_name("dev—prod").is_err());
    }

    #[test]
    fn accepts_alphanumeric() {
        assert!(validate_target_name("dev").is_ok());
    }

    #[test]
    fn accepts_with_dash() {
        assert!(validate_target_name("prod-east-1").is_ok());
    }

    #[test]
    fn accepts_with_underscore() {
        assert!(validate_target_name("staging_v2").is_ok());
    }
}
