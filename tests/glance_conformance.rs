//! The Rust glance implementation against the contract's shared cases.
//!
//! `tests/glance-conformance/cases.json` is generated from the reference
//! checker (`reference/glance.js`). The phone apps test against the same file,
//! so a pass here means the SDK refuses what they refuse and plans what they
//! draw.

#![cfg(all(feature = "glance", not(target_arch = "wasm32")))]

use pmcp::server::glance::{
    check_text, check_value, limits, plan, GlanceDescriptor, GlancePlan, GlanceSize,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::process::Command;

fn cases() -> Value {
    serde_json::from_str(include_str!("glance-conformance/cases.json")).unwrap()
}

fn sorted(reasons: &[String]) -> Vec<String> {
    let mut reasons = reasons.to_vec();
    reasons.sort();
    reasons
}

fn strings(value: &Value) -> Vec<String> {
    let list = value.as_array().unwrap().iter();
    list.map(|s| s.as_str().unwrap().to_string()).collect()
}

#[test]
fn the_cases_are_for_this_contract_revision() {
    let cases = cases();
    assert_eq!(
        (&cases["contract"], &cases["revision"]),
        (&json!(1), &json!(2))
    );
    let size_names: Vec<&str> = GlanceSize::ALL.iter().map(|size| size.as_str()).collect();
    assert_eq!(cases["sizes"], json!(size_names));
    let expected = json!({
        "bytes": limits::BYTES, "title": limits::TITLE, "headlineValue": limits::HEADLINE_VALUE,
        "text": limits::TEXT, "rows": limits::ROWS, "series": limits::SERIES,
        "images": limits::IMAGES, "unit": limits::UNIT, "deltaText": limits::DELTA_TEXT,
        "gaugeLabel": limits::GAUGE_LABEL, "rowValue": limits::ROW_VALUE,
        "inline": limits::INLINE, "prompt": limits::PROMPT, "mention": 40,
    });
    assert_eq!(cases["limits"], expected);
}

#[test]
fn every_refusal_is_refused_for_the_same_reasons() {
    let cases = cases();
    let refusals = cases["refusals"].as_array().unwrap();
    assert!(refusals.len() >= 60, "only {} refusals", refusals.len());
    for case in refusals {
        let name = case["name"].as_str().unwrap();
        let report = check_value(&case["glance"]);
        assert_eq!(
            sorted(&report.errors),
            sorted(&strings(&case["reasons"])),
            "{name}"
        );
        let text = case["glance"].to_string();
        assert!(!check_text(&text).is_ok(), "{name}: accepted as text");
        assert!(GlanceDescriptor::from_text(&text).is_err(), "{name}");
    }
}

#[test]
fn every_warning_is_the_same() {
    let cases = cases();
    let warned = cases["warnings"].as_array().unwrap();
    assert_ne!(warned.len(), 0, "the cases hold no warning case");
    for case in warned {
        let report = check_value(&case["glance"]);
        assert!(report.is_ok(), "{}: {:?}", case["name"], report.errors);
        assert_eq!(
            sorted(&report.warnings),
            sorted(&strings(&case["warnings"])),
            "{}",
            case["name"]
        );
    }
}

/// A plan in the shape `generate.js` writes `expected`.
fn as_expected(p: &GlancePlan) -> Value {
    let mut out = serde_json::Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            out.insert(key.to_string(), value);
        }
    };
    let headline = p.headline.as_ref();
    put("shown", Some(json!(p.shown())));
    put("title", Some(json!(p.title)));
    put("asOf", p.as_of.as_ref().map(|t| json!(t)));
    put("headlineValue", headline.map(|h| json!(h.value)));
    put(
        "headlineUnit",
        headline.and_then(|h| h.unit.as_ref()).map(|u| json!(u)),
    );
    put(
        "headlineLabel",
        headline.and_then(|h| h.label.as_ref()).map(|l| json!(l)),
    );
    let delta = headline.and_then(|h| h.delta.as_ref());
    put("delta", delta.map(|d| json!(d.text)));
    put("gaugeValue", p.gauge.as_ref().map(|g| json!(g.value)));
    put(
        "gaugeLabel",
        p.gauge
            .as_ref()
            .and_then(|g| g.label.as_ref())
            .map(|l| json!(l)),
    );
    put("seriesPoints", p.series.as_ref().map(|s| json!(s.len())));
    put("caption", p.caption.as_ref().map(|c| json!(c)));
    put("footnote", p.footnote.as_ref().map(|f| json!(f)));
    put("inline", p.inline.as_ref().map(|i| json!(i)));
    put("count", p.count.map(|c| json!(c)));
    put("imagesFetched", Some(json!(p.images_fetched())));
    let rows = &p.rows;
    put(
        "rowTitles",
        Some(json!(rows.iter().map(|r| &r.title).collect::<Vec<_>>())),
    );
    put(
        "rowSubtitles",
        Some(json!(rows.iter().map(|r| &r.subtitle).collect::<Vec<_>>())),
    );
    put(
        "rowValues",
        Some(json!(rows.iter().map(|r| &r.value).collect::<Vec<_>>())),
    );
    Value::Object(out)
}

/// `1` and `1.0` are the same number to the reference, which is JavaScript.
fn same_numbers(value: &Value) -> Value {
    match value {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(items) => items.iter().map(same_numbers).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| (k.clone(), same_numbers(v)))
            .collect(),
        other => other.clone(),
    }
}

#[test]
fn every_plan_is_the_same() {
    let cases = cases();
    let plans = cases["plans"].as_array().unwrap();
    assert!(plans.len() >= 84, "only {} plans", plans.len());
    for case in plans {
        let at = format!("{} at {}", case["name"], case["size"]);
        let report = check_value(&case["glance"]);
        assert!(report.is_ok(), "{at}: {:?}", report.errors);
        let descriptor = GlanceDescriptor::from_text(&case["glance"].to_string())
            .unwrap_or_else(|error| panic!("{at}: {error}"));
        let size: GlanceSize = case["size"].as_str().unwrap().parse().unwrap();
        let planned = plan(&descriptor, size);
        assert_eq!(
            same_numbers(&as_expected(&planned)),
            same_numbers(&case["expected"]),
            "{at}"
        );
    }
}

/// With `node` installed, `cases.json` must be what the reference writes today.
#[test]
fn the_cases_are_up_to_date_with_the_reference() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/glance-conformance/generate.js"
    );
    match Command::new("node").arg(script).arg("--check").output() {
        Ok(output) => assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(error) => eprintln!("skipped: node is not installed ({error})"),
    }
}

/// The fuzz target exists, is registered, and is on the daily schedule.
#[test]
fn the_fuzz_target_is_registered_and_scheduled() {
    let root = env!("CARGO_MANIFEST_DIR");
    let read = |path: &str| std::fs::read_to_string(format!("{root}/{path}")).unwrap();
    // `fuzz/` is not shipped in the published crate, so there is nothing to check there.
    if !std::path::Path::new(&format!("{root}/fuzz/Cargo.toml")).exists() {
        return;
    }
    assert!(read("fuzz/fuzz_targets/fuzz_glance_descriptor.rs").contains("check_text"));
    let manifest = read("fuzz/Cargo.toml");
    assert!(manifest.contains("name = \"fuzz_glance_descriptor\""));
    assert!(
        manifest.contains("\"glance\"]"),
        "the fuzz crate enables the glance feature"
    );
    assert!(read(".github/workflows/fuzz.yml").contains("- fuzz_glance_descriptor\n"));
}

fn text(max: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..=max + 3).prop_map(|c| c.into_iter().collect())
}

fn word() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        (-3_i64..5000).prop_map(Value::from),
        (-2.0_f64..2.0).prop_map(Value::from),
        text(12).prop_map(Value::from),
        Just(json!("https://a.example/x")),
        Just(json!("2026-12-29T16:20:00Z")),
        Just(json!("ok")),
        Just(json!([])),
        Just(json!({})),
        Just(json!([1, 2, 3])),
        Just(json!([{"title": "row"}])),
        Just(json!({"value": "7"})),
        Just(json!({"value": 0.5})),
        Just(json!({"text": "+1", "direction": "up"})),
    ]
}

/// Descriptors that are often valid and often not: a known-good one with a few
/// keys, at any depth, replaced by arbitrary values.
fn mutated() -> impl Strategy<Value = Value> {
    let keys = prop_oneof![
        Just("v"),
        Just("title"),
        Just("status"),
        Just("asOf"),
        Just("ttlSeconds"),
        Just("open"),
        Just("prompt"),
        Just("headline"),
        Just("gauge"),
        Just("series"),
        Just("rows"),
        Just("footnote"),
        Just("value"),
        Just("unit"),
        Just("label"),
        Just("delta"),
        Just("text"),
        Just("direction"),
        Just("sentiment"),
        Just("subtitle"),
        Just("image"),
        Just("extra"),
    ];
    let paths = prop_oneof![
        Just(""),
        Just("/headline"),
        Just("/headline/delta"),
        Just("/gauge"),
        Just("/rows/0"),
    ];
    proptest::collection::vec((paths, keys, word()), 0..4).prop_map(|changes| {
        let mut d = json!({
            "v": 1, "title": "Seattle", "status": "ok", "asOf": "2026-12-29T16:00:00Z",
            "ttlSeconds": 1800, "open": "https://weather.example/",
            "headline": {"value": "7", "unit": "C", "label": "Light rain",
                         "delta": {"text": "+2", "direction": "up", "sentiment": "neutral"}},
            "gauge": {"value": 0.8, "label": "80%"}, "series": [5, 6, 7],
            "rows": [{"title": "Tue", "subtitle": "Rain", "value": "9"}], "footnote": "f"
        });
        for (path, key, value) in changes {
            if let Some(Value::Object(target)) = d.pointer_mut(path) {
                target.insert(key.to_string(), value);
            }
        }
        d
    })
}

fn all_texts(p: &GlancePlan) -> Vec<(String, usize)> {
    let mut texts = vec![(p.title.clone(), limits::TITLE)];
    if let Some(h) = &p.headline {
        texts.push((h.value.clone(), limits::HEADLINE_VALUE));
        texts.extend(h.unit.clone().map(|u| (u, limits::UNIT)));
        texts.extend(h.label.clone().map(|l| (l, limits::TEXT)));
        texts.extend(
            h.delta
                .as_ref()
                .map(|d| (d.text.clone(), limits::DELTA_TEXT)),
        );
    }
    texts.extend(
        p.gauge
            .as_ref()
            .and_then(|g| g.label.clone())
            .map(|l| (l, limits::GAUGE_LABEL)),
    );
    for row in &p.rows {
        texts.push((row.title.clone(), limits::TEXT));
        texts.extend(row.subtitle.clone().map(|s| (s, limits::TEXT)));
        texts.extend(row.value.clone().map(|v| (v, limits::ROW_VALUE)));
    }
    texts.extend(p.caption.clone().map(|c| (c, limits::TEXT)));
    texts.extend(p.footnote.clone().map(|f| (f, limits::TEXT)));
    texts.extend(p.inline.clone().map(|i| (i, limits::INLINE)));
    texts
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    /// What the checker accepts, the typed descriptor reads; and every size
    /// then has something to show, with every text within its limit.
    #[test]
    fn accepted_descriptors_are_readable_and_plannable(d in mutated()) {
        let report = check_value(&d);
        let text = d.to_string();
        prop_assert_eq!(report.is_ok(), check_text(&text).is_ok());
        let read = GlanceDescriptor::from_text(&text);
        prop_assert_eq!(report.is_ok(), read.is_ok(), "{:?} / {:?}", report.errors, read.err());
        let Ok(descriptor) = read else { return Ok(()) };
        // What was read is still a valid glance when written again.
        let rewritten = descriptor.to_text();
        prop_assert!(rewritten.is_ok(), "{:?}", rewritten.err());
        prop_assert_eq!(GlanceDescriptor::from_text(&rewritten.unwrap()).unwrap(), descriptor.clone());
        for size in GlanceSize::ALL {
            let p = plan(&descriptor, size);
            prop_assert!(!p.shown().is_empty(), "{} shows nothing", size);
            let room = match size { GlanceSize::Small => 1, GlanceSize::Medium => 4, GlanceSize::Large => 6, _ => 0 };
            prop_assert!(p.rows.len() <= room);
            prop_assert_eq!(p.as_of.is_some(), size.is_home() && descriptor.as_of.is_some());
            for (text, max) in all_texts(&p) {
                prop_assert!(text.chars().count() <= max, "{:?} is over {}", text, max);
            }
        }
    }

    /// Any text at all: the checker answers and never panics, and "accepted"
    /// always means "within the byte limit".
    #[test]
    fn the_checker_never_panics(text in ".{0,300}") {
        let report = check_text(&text);
        prop_assert!(!report.is_ok() || report.bytes <= limits::BYTES);
    }

    /// Over-long text is a warning, and exactly when the text is over its limit.
    #[test]
    fn a_long_title_warns_and_is_cut(title in text(limits::TITLE)) {
        prop_assume!(!title.trim().is_empty());
        let d = json!({"v": 1, "title": title, "headline": {"value": "1"}});
        let report = check_value(&d);
        prop_assert!(report.is_ok());
        let long = title.chars().count() > limits::TITLE;
        prop_assert_eq!(report.warnings.len(), usize::from(long));
        let descriptor = GlanceDescriptor::from_text(&d.to_string()).unwrap();
        let planned = plan(&descriptor, GlanceSize::Large).title;
        prop_assert_eq!(planned.ends_with('…') && planned != title, long);
    }
}
