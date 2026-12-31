//! Fuzz target for the glance descriptor checker and the per-size plan.
//!
//! CLAUDE.md ALWAYS / FUZZ Testing: `cargo fuzz run fuzz_glance_descriptor`.
//!
//! # Why this boundary
//!
//! A glance descriptor is text a server sends and a tool reads: `mcp-tester`
//! and `cargo pmcp test` run `check_text` on whatever a server under test
//! returns, so the checker's input is untrusted. The checker counts characters,
//! slices byte ranges while reading `asOf`, and the plan cuts text at character
//! limits. A panic in any of them is a crash a server can cause in the tool
//! that is checking it.
//!
//! # Invariants
//!
//! 1. `check_text` never panics, and "accepted" means within the byte limit.
//! 2. What the checker accepts, the typed descriptor reads (the two cannot
//!    disagree about what a valid glance is).
//! 3. Every size then has something to show, and every text in a plan is
//!    within its limit.
//! 4. An accepted descriptor is still accepted after it is written again.

#![no_main]

use libfuzzer_sys::fuzz_target;
use pmcp::server::glance::{check_text, limits, plan, GlanceDescriptor, GlanceSize};

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let report = check_text(&text);
    if !report.is_ok() {
        assert!(GlanceDescriptor::from_text(&text).is_err());
        return;
    }
    assert!(report.bytes <= limits::BYTES);
    let descriptor = GlanceDescriptor::from_text(&text).expect("accepted, so readable");
    for size in GlanceSize::ALL {
        let planned = plan(&descriptor, size);
        assert!(!planned.shown().is_empty());
        assert!(planned.title.chars().count() <= limits::TITLE);
        assert!(planned.rows.len() <= limits::ROWS);
        for row in &planned.rows {
            assert!(row.title.chars().count() <= limits::TEXT);
        }
        if let Some(inline) = &planned.inline {
            assert!(inline.chars().count() <= limits::INLINE);
        }
    }
    let again = descriptor
        .to_text()
        .expect("still valid when written again");
    assert!(check_text(&again).is_ok());
});
