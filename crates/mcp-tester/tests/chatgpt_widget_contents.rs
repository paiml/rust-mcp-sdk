//! ChatGPT widget keys on `resources/read` contents (pmcp 2.24 finding).
//!
//! A published ChatGPT plugin reads `openai/widgetDomain` and
//! `openai/widgetCSP` (or `ui.domain` / `ui.csp`) from the widget's
//! `resources/read` contents; without them it never drew the widget.

use mcp_tester::app_validator::{
    chatgpt_widget_origin, check_widget_csp, check_widget_domain, is_https_origin,
};
use mcp_tester::{AppValidationMode, AppValidator, TestStatus};
use proptest::prelude::*;
use serde_json::{json, Map, Value};

fn meta(v: Value) -> Map<String, Value> {
    v.as_object().expect("object").clone()
}

#[test]
fn https_origin_accepts_origins_only() {
    for ok in [
        "https://app.example.com",
        "https://app.example.com/",
        "https://app.example.com:8443",
        "https://localhost",
    ] {
        assert!(is_https_origin(ok), "{ok} should be accepted");
    }
    for bad in [
        "",
        "app.example.com",
        "http://app.example.com",
        "https://",
        "https://app.example.com/widget",
        "https://app.example.com?x=1",
        "https://app.example.com#top",
        "https://user@app.example.com",
        "https://:443",
        "https://app example.com",
    ] {
        assert!(!is_https_origin(bad), "{bad} should be rejected");
    }
}

#[test]
fn domain_passes_with_openai_key() {
    let m = meta(json!({"openai/widgetDomain": "https://app.example.com"}));
    let ok = check_widget_domain(Some(&m)).expect("pass");
    assert!(ok.contains("openai/widgetDomain"));
}

#[test]
fn domain_passes_with_standard_ui_domain() {
    let m = meta(json!({"ui": {"domain": "https://app.example.com"}}));
    assert!(check_widget_domain(Some(&m))
        .expect("pass")
        .contains("ui.domain"));
}

#[test]
fn domain_passes_when_one_of_two_keys_is_an_origin() {
    // Claude's ui.domain format differs; an https openai key is enough.
    let m = meta(json!({
        "openai/widgetDomain": "https://app.example.com",
        "ui": {"domain": "abc123.claudemcpcontent.com"}
    }));
    assert!(check_widget_domain(Some(&m)).is_ok());
}

#[test]
fn domain_fails_when_missing_and_names_the_fix() {
    for m in [None, Some(meta(json!({"ui": {"prefersBorder": true}})))] {
        let err = check_widget_domain(m.as_ref()).expect_err("missing must fail");
        assert!(err.contains("openai/widgetDomain"), "{err}");
        assert!(err.contains("with_widget_meta"), "{err}");
        assert!(err.contains("[guide:chatgpt-widget-domain]"), "{err}");
    }
}

#[test]
fn domain_fails_on_a_page_url() {
    let m = meta(json!({"openai/widgetDomain": "https://app.example.com/widget"}));
    let err = check_widget_domain(Some(&m)).expect_err("path must fail");
    assert!(err.contains("not an https origin"), "{err}");
}

#[test]
fn csp_passes_with_either_shape_and_empty_lists() {
    let openai = meta(json!({"openai/widgetCSP": {"connect_domains": [], "resource_domains": []}}));
    assert!(check_widget_csp(Some(&openai)).is_ok());
    let ui = meta(json!({"ui": {"csp": {"connectDomains": ["https://api.example.com"]}}}));
    let ok = check_widget_csp(Some(&ui)).expect("pass");
    assert!(ok.contains("1 connect"), "{ok}");
}

#[test]
fn csp_notes_frame_domains() {
    let m = meta(json!({"openai/widgetCSP": {"frame_domains": ["https://embed.example.com"]}}));
    let ok = check_widget_csp(Some(&m)).expect("pass");
    assert!(ok.contains("justification"), "{ok}");
}

#[test]
fn csp_fails_when_missing_or_malformed() {
    assert!(check_widget_csp(None).is_err());
    let not_obj = meta(json!({"openai/widgetCSP": "https://api.example.com"}));
    assert!(check_widget_csp(Some(&not_obj)).is_err());
    let not_list =
        meta(json!({"openai/widgetCSP": {"connect_domains": "https://api.example.com"}}));
    let err = check_widget_csp(Some(&not_list)).expect_err("string list field must fail");
    assert!(err.contains("connect_domains"), "{err}");
    let non_string = meta(json!({"ui": {"csp": {"resourceDomains": [1]}}}));
    assert!(check_widget_csp(Some(&non_string)).is_err());
}

#[test]
fn contents_rows_only_in_chatgpt_mode() {
    let widgets = vec![
        (
            "ui://good".to_string(),
            Some(meta(json!({
                "openai/widgetDomain": "https://app.example.com",
                "openai/widgetCSP": {"connect_domains": [], "resource_domains": []}
            }))),
        ),
        ("ui://bare".to_string(), None),
    ];
    let chatgpt = AppValidator::new(AppValidationMode::ChatGpt, None);
    let rows = chatgpt.validate_widget_contents(&widgets);
    assert_eq!(rows.len(), 4);
    let failed: Vec<_> = rows
        .iter()
        .filter(|r| r.status == TestStatus::Failed)
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed.iter().all(|n| n.contains("ui://bare")));

    for mode in [
        AppValidationMode::Standard,
        AppValidationMode::ClaudeDesktop,
    ] {
        let v = AppValidator::new(mode, None);
        assert!(v.validate_widget_contents(&widgets).is_empty());
        assert!(v.widget_origin_result("https://example.com/mcp").is_none());
    }
}

#[test]
fn widget_origin_matches_openai_formula() {
    // printf '%s' 'https://example.com/mcp' | shasum -a 256 | cut -c1-32
    assert_eq!(
        chatgpt_widget_origin("https://example.com/mcp"),
        "https://mcp-endpoint-c3d80a4ed901ee05b21755a88273b4a4.web-sandbox.oaiusercontent.com"
    );
    // No normalization: a trailing slash is a different origin.
    assert_eq!(
        chatgpt_widget_origin("https://example.com/mcp/"),
        "https://mcp-endpoint-3738517512411cede5846dedc2148040.web-sandbox.oaiusercontent.com"
    );
    let row = AppValidator::new(AppValidationMode::ChatGpt, None)
        .widget_origin_result("https://example.com/mcp")
        .expect("row in chatgpt mode");
    assert!(row
        .details
        .unwrap()
        .contains("c3d80a4ed901ee05b21755a88273b4a4"));
}

#[test]
fn contents_meta_comes_from_the_text_body() {
    let result: pmcp::types::ReadResourceResult = serde_json::from_value(json!({
        "contents": [{
            "uri": "ui://w",
            "mimeType": "text/html;profile=mcp-app",
            "text": "<html></html>",
            "_meta": {"openai/widgetDomain": "https://app.example.com"}
        }]
    }))
    .expect("parse");
    let m = AppValidator::widget_contents_meta(&result).expect("meta");
    assert_eq!(m["openai/widgetDomain"], "https://app.example.com");

    let bare: pmcp::types::ReadResourceResult =
        serde_json::from_value(json!({"contents": [{"uri": "ui://w", "text": "x"}]}))
            .expect("parse");
    assert!(AppValidator::widget_contents_meta(&bare).is_none());
}

proptest! {
    /// The domain check passes exactly when some candidate is an https origin,
    /// and never panics on arbitrary strings.
    #[test]
    fn domain_check_agrees_with_origin_rule(a in ".{0,40}", b in ".{0,40}") {
        let m = meta(json!({"openai/widgetDomain": a.clone(), "ui": {"domain": b.clone()}}));
        let expected = is_https_origin(&a) || is_https_origin(&b);
        prop_assert_eq!(check_widget_domain(Some(&m)).is_ok(), expected);
    }

    /// Any host made of DNS-label characters forms an accepted origin.
    #[test]
    fn dns_hosts_are_origins(host in "[a-z0-9]([a-z0-9-]{0,20}[a-z0-9])?(\\.[a-z]{2,6}){1,3}", port in proptest::option::of(1u16..)) {
        let origin = match port {
            Some(p) => format!("https://{host}:{p}"),
            None => format!("https://{host}"),
        };
        prop_assert!(is_https_origin(&origin));
        let page = format!("{origin}/path");
        prop_assert!(!is_https_origin(&page));
    }

    /// The widget origin is always the documented shape.
    #[test]
    fn widget_origin_shape(url in ".{0,80}") {
        let o = chatgpt_widget_origin(&url);
        let hash = o
            .strip_prefix("https://mcp-endpoint-")
            .and_then(|r| r.strip_suffix(".web-sandbox.oaiusercontent.com"))
            .expect("shape");
        prop_assert_eq!(hash.len(), 32);
        prop_assert!(hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }
}
