//! Fuzz target for `mcp_tester::conformance::classify_v2_preflight`, which
//! judges a CORS preflight answer for the MCP 2026-07-28 request headers.
//!
//! CLAUDE.md ALWAYS / FUZZ Testing: `cargo fuzz run v2_preflight_classifier`.
//!
//! The status and the `Access-Control-Allow-Headers` value both come from
//! whatever answered the probe: a server, a gateway or a misconfigured proxy.
//! Invariants, from `contracts/mcp-tester/dual-era-gate-v1.yaml`:
//!
//! 1. The classifier never panics, whatever the status and header value.
//! 2. A `Passed` on a 2xx status means every v2 header is allowed, or the list
//!    carries the `*` wildcard.
//! 3. A `Warning` on a 2xx status names at least one missing header.

#![no_main]

use libfuzzer_sys::fuzz_target;
use mcp_tester::conformance::{classify_v2_preflight, V2_REQUEST_HEADERS};
use mcp_tester::TestStatus;

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }
    let status = u16::from_le_bytes([data[0], data[1]]);
    let has_header = data[2] & 1 == 1;
    let Ok(text) = std::str::from_utf8(&data[3..]) else {
        return;
    };
    let allow = has_header.then_some(text);

    let (verdict, detail) = classify_v2_preflight(status, allow);
    assert!(!detail.is_empty());

    if !(200..300).contains(&status) {
        return;
    }
    let allowed: Vec<String> = allow
        .unwrap_or("")
        .split(',')
        .map(|name| name.trim().to_ascii_lowercase())
        .collect();
    let wildcard = allowed.iter().any(|name| name == "*");
    let complete = V2_REQUEST_HEADERS
        .iter()
        .all(|wanted| allowed.iter().any(|name| name == wanted));
    match verdict {
        TestStatus::Passed => assert!(wildcard || complete, "passed without all headers: {text:?}"),
        TestStatus::Warning => {
            assert!(
                !wildcard && !complete,
                "warned on a complete list: {text:?}"
            );
            assert!(
                V2_REQUEST_HEADERS.iter().any(|h| detail.contains(h)),
                "a warning names no header: {detail}"
            );
        },
        TestStatus::Failed | TestStatus::Skipped => panic!("a 2xx answer is passed or warned"),
    }
});
