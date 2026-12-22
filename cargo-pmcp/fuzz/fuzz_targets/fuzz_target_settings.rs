//! Fuzz the settings files that choose a deployment: `.pmcp/targets.toml` and
//! `~/.pmcp/config.toml`, which share one format.
//!
//! A project's file is committed, so its content can come from another person.
//! For any input that parses:
//! - writing it and reading it back changes nothing;
//! - an accepted `api_url` normalises once and for all, and its state-file key
//!   is a plain file name, whatever the URL holds.
//!
//! Run with: `cargo +nightly fuzz run fuzz_target_settings`

#![no_main]

use cargo_pmcp::test_support::configure_config::{TargetConfigV1, TargetEntry};
use cargo_pmcp::test_support::endpoint_key::{endpoint_key, normalize_api_url};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    check_url(text);
    let Ok(config) = toml::from_str::<TargetConfigV1>(text) else {
        return;
    };
    let written = toml::to_string(&config).expect("a parsed file serialises");
    let again: TargetConfigV1 = toml::from_str(&written).expect("and parses again");
    assert_eq!(written, toml::to_string(&again).expect("serialises"));

    for entry in config.targets.values() {
        if let TargetEntry::PmcpRun(target) = entry {
            check_url(target.api_url.as_deref().unwrap_or_default());
        }
    }
});

fn check_url(api_url: &str) {
    let Ok(url) = normalize_api_url(api_url) else {
        return;
    };
    assert_eq!(normalize_api_url(&url).expect("still valid"), url);
    let key = endpoint_key(&url);
    assert!(!key.is_empty() && key.len() < 200);
    assert!(!key.starts_with('.'));
    assert!(key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')));
}
