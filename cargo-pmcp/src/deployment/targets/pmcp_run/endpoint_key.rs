//! Identity of a pmcp.run deployment: its normalised base URL, and the file
//! name derived from it.
//!
//! A leaf (only `anyhow`, `sha2` and `url`), so the lib target can mount it for
//! the `fuzz_target_settings` fuzz target.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use url::{Host, Url};

/// Normalise a deployment base URL.
///
/// Scheme and host are lowercased, the default port, query, fragment and
/// trailing slashes are dropped. The path keeps its case, because paths are
/// case-sensitive.
///
/// # Errors
///
/// When `raw` is not an absolute `https` URL (`http` is accepted for this machine
/// only), or carries credentials.
pub fn normalize_api_url(raw: &str) -> Result<String> {
    let mut url = Url::parse(raw.trim())
        .with_context(|| format!("'{}' is not a valid API URL", raw.trim()))?;
    check_scheme(&url)?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("API URL must not contain a user name or password");
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// Refuse an endpoint that would carry a token or secret unencrypted.
///
/// # Errors
///
/// When `raw` is not `https`, or `http` on this machine.
pub fn check_transport(raw: &str) -> Result<()> {
    let url = Url::parse(raw.trim()).with_context(|| format!("'{raw}' is not a valid URL"))?;
    check_scheme(&url)
}

fn check_scheme(url: &Url) -> Result<()> {
    let local = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if url.scheme() == "https" || (url.scheme() == "http" && local) {
        return Ok(());
    }
    bail!("{url} must start with https:// (http:// only works for this machine)")
}

/// True when both URLs name the same deployment.
pub fn same_endpoint(a: &str, b: &str) -> bool {
    match (normalize_api_url(a), normalize_api_url(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.trim() == b.trim(),
    }
}

/// File stem for a deployment's local state: a readable host, then a digest of
/// the whole normalised URL so ports and paths stay distinct.
pub fn endpoint_key(normalized: &str) -> String {
    let host: String = Url::parse(normalized)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '.' | '-' => c,
            _ => '-',
        })
        .take(80)
        .collect();
    let digest: String = Sha256::digest(normalized.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{}-{digest}", host.trim_matches(['.', '-']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(url: &str) -> String {
        endpoint_key(&normalize_api_url(url).unwrap())
    }

    #[test]
    fn equivalent_spellings_share_a_key() {
        let base = key("https://dev.example.com");
        for same in [
            "https://dev.example.com/",
            "HTTPS://Dev.Example.COM",
            "https://dev.example.com:443//",
            "  https://dev.example.com  ",
        ] {
            assert_eq!(key(same), base, "{same}");
        }
    }

    #[test]
    fn different_deployments_have_different_keys() {
        let base = key("https://dev.example.com");
        for other in [
            "https://prod.example.com",
            "https://dev.example.com:8443",
            "https://dev.example.com/stage",
        ] {
            assert_ne!(key(other), base, "{other}");
        }
        assert_ne!(
            key("https://x.example.com/A"),
            key("https://x.example.com/a")
        );
    }

    #[test]
    fn unusable_urls_are_refused() {
        for bad in [
            "",
            "dev.example.com",
            "ftp://x",
            "http://dev.example.com",
            "http://localhost.example.com",
            "https://u:p@x.example.com",
        ] {
            assert!(normalize_api_url(bad).is_err(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn key_is_stable_and_safe(
            host in "[a-z][a-z0-9]{0,12}(\\.[a-z][a-z0-9]{0,8}){1,3}",
            path in "(/[A-Za-z0-9_-]{1,8}){0,3}",
            slashes in "/{0,3}",
        ) {
            let plain = normalize_api_url(&format!("https://{host}{path}")).unwrap();
            let noisy = normalize_api_url(
                &format!("HTTPS://{}:443{path}{slashes}", host.to_uppercase())
            ).unwrap();
            prop_assert_eq!(&plain, &noisy);
            prop_assert_eq!(&normalize_api_url(&plain).unwrap(), &plain);

            let key = endpoint_key(&plain);
            prop_assert_eq!(&key, &endpoint_key(&noisy));
            prop_assert!(key.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '-')));
            prop_assert!(!key.starts_with('.'));
        }

        #[test]
        fn normalising_never_panics(raw in ".{0,80}") {
            if let Ok(url) = normalize_api_url(&raw) {
                prop_assert!(!endpoint_key(&url).contains('/'));
            }
        }
    }
}
