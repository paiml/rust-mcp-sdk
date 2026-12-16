//! The ChatGPT widget-contents rules exist twice: in `mcp_tester::app_validator`
//! (used by `cargo pmcp test apps`) and in `mcp_preview::chatgpt` (used by
//! `cargo pmcp preview --mode chatgpt`). mcp-preview does not depend on
//! mcp-tester, so the copies are kept in agreement here, where both are
//! dependencies.

use mcp_preview::chatgpt as preview;
use mcp_tester::app_validator as tester;
use proptest::prelude::*;
use serde_json::{json, Map, Value};

fn cases() -> Vec<Option<Map<String, Value>>> {
    let metas = [
        json!({}),
        json!({"openai/widgetDomain": "https://app.example.com"}),
        json!({"openai/widgetDomain": "https://app.example.com/page"}),
        json!({"openai/widgetDomain": "http://app.example.com"}),
        json!({"openai/widgetDomain": 7}),
        json!({"ui": {"domain": "https://app.example.com:8443/"}}),
        json!({"ui": {"domain": "abc.claudemcpcontent.com"}, "openai/widgetDomain": "https://a.example"}),
        json!({"openai/widgetCSP": {"connect_domains": [], "resource_domains": []}}),
        json!({"openai/widgetCSP": {"connect_domains": "https://api.example.com"}}),
        json!({"openai/widgetCSP": "x"}),
        json!({"ui": {"csp": {"connectDomains": ["https://api.example.com"], "frameDomains": []}}}),
        json!({"ui": {"csp": {"resourceDomains": [1]}}}),
        json!({"openai/widgetCSP": {}, "ui": {"csp": {"connectDomains": null}}}),
    ];
    let mut out: Vec<Option<Map<String, Value>>> =
        metas.iter().map(|m| m.as_object().cloned()).collect();
    out.push(None);
    out
}

#[test]
fn domain_and_csp_verdicts_agree() {
    for meta in cases() {
        let m = meta.as_ref();
        assert_eq!(
            tester::check_widget_domain(m).is_ok(),
            preview::check_widget_domain(m).is_ok(),
            "domain verdict differs for {meta:?}"
        );
        assert_eq!(
            tester::check_widget_csp(m).is_ok(),
            preview::check_widget_csp(m).is_ok(),
            "CSP verdict differs for {meta:?}"
        );
    }
}

#[test]
fn widget_origin_agrees() {
    for url in [
        "https://example.com/mcp",
        "https://example.com/mcp/",
        "",
        "http://localhost:3000",
    ] {
        assert_eq!(
            tester::chatgpt_widget_origin(url),
            preview::chatgpt_widget_origin(url)
        );
    }
}

proptest! {
    #[test]
    fn origin_rule_agrees(s in ".{0,40}", host in "[a-z0-9.:/?#@ -]{0,30}") {
        prop_assert_eq!(tester::is_https_origin(&s), preview::is_https_origin(&s));
        let url = format!("https://{host}");
        prop_assert_eq!(tester::is_https_origin(&url), preview::is_https_origin(&url));
    }
}
