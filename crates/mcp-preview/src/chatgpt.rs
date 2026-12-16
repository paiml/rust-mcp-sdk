//! ChatGPT widget checks for the preview's `--mode chatgpt`.
//!
//! A published ChatGPT plugin reads the widget domain and CSP from the
//! widget's `resources/read` CONTENTS: `openai/widgetDomain` and
//! `openai/widgetCSP`, or the standard `ui.domain` and `ui.csp`. Without them
//! the published plugin called the tool but never drew the widget
//! (forecast-coach, 2026-12-08). See pmcp's `src/server/mcp_apps/GUIDE.md` §7.
//!
//! This module checks those keys, builds an approximation of the sandbox CSP
//! from the declared domains so the preview can enforce it, and computes the
//! origin ChatGPT gives the server's widgets.
//!
//! The domain and CSP rules mirror `mcp_tester::app_validator`
//! (`check_widget_domain`, `check_widget_csp`), which `cargo pmcp test apps`
//! uses. A parity test in cargo-pmcp keeps the two copies in agreement.

use serde_json::{json, Map, Value};

const WIDGET_DOMAIN_KEY: &str = "openai/widgetDomain";
const WIDGET_CSP_KEY: &str = "openai/widgetCSP";
const OPENAI_CSP_FIELDS: [&str; 3] = ["connect_domains", "resource_domains", "frame_domains"];
const UI_CSP_FIELDS: [&str; 3] = ["connectDomains", "resourceDomains", "frameDomains"];

/// `true` when `value` is a bare https origin such as `https://app.example.com`
/// or `https://app.example.com:8443` (a trailing `/` is tolerated).
pub fn is_https_origin(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let host = rest.strip_suffix('/').unwrap_or(rest);
    !host.is_empty() && !host.starts_with(':') && !host.contains(['/', '?', '#', '@', ' '])
}

/// Check the widget domain on a widget's `resources/read` contents.
///
/// Passes when `openai/widgetDomain` or `ui.domain` is an https origin.
pub fn check_widget_domain(meta: Option<&Map<String, Value>>) -> Result<String, String> {
    let mut candidates: Vec<(&str, &Value)> = Vec::new();
    if let Some(m) = meta {
        if let Some(v) = m.get(WIDGET_DOMAIN_KEY) {
            candidates.push((WIDGET_DOMAIN_KEY, v));
        }
        if let Some(v) = m.get("ui").and_then(|ui| ui.get("domain")) {
            candidates.push(("ui.domain", v));
        }
    }
    if let Some((key, value)) = candidates
        .iter()
        .find(|(_, v)| v.as_str().is_some_and(is_https_origin))
    {
        return Ok(format!("{key} = {value}"));
    }
    match candidates.first() {
        Some((key, value)) => Err(format!(
            "{key} = {value} is not an https origin such as \"https://app.example.com\""
        )),
        None => Err(format!(
            "No {WIDGET_DOMAIN_KEY} (or ui.domain) on the resources/read contents. A published \
             ChatGPT plugin needs it there to draw the widget: set it in ResourceHandler::read, \
             or use pmcp >= 2.24 with_widget_meta."
        )),
    }
}

/// The declared CSP lists, merged from `openai/widgetCSP` and `ui.csp`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeclaredCsp {
    /// Origins the widget may `fetch`/`XHR`/`WebSocket` to.
    pub connect: Vec<String>,
    /// Origins the widget may load scripts, styles, images, fonts and media from.
    pub resource: Vec<String>,
    /// Origins the widget may embed in iframes.
    pub frame: Vec<String>,
}

/// Read one CSP object's three lists, in field order.
fn read_csp_lists(key: &str, csp: &Value, fields: &[&str; 3]) -> Result<[Vec<String>; 3], String> {
    let Some(obj) = csp.as_object() else {
        return Err(format!("{key} must be an object, found {csp}"));
    };
    let mut lists: [Vec<String>; 3] = Default::default();
    for (i, field) in fields.iter().enumerate() {
        match obj.get(*field) {
            None => {},
            Some(Value::Array(items)) if items.iter().all(Value::is_string) => {
                lists[i] = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect();
            },
            Some(other) => {
                return Err(format!(
                    "{key}.{field} must be a list of origin strings, found {other}"
                ));
            },
        }
    }
    Ok(lists)
}

/// Parse the declared CSP from a widget's `resources/read` contents.
///
/// `Ok(None)` when neither key is present; `Err` when one is malformed.
pub fn declared_csp(meta: Option<&Map<String, Value>>) -> Result<Option<DeclaredCsp>, String> {
    let openai = meta.and_then(|m| m.get(WIDGET_CSP_KEY));
    let ui = meta.and_then(|m| m.get("ui")).and_then(|ui| ui.get("csp"));
    if openai.is_none() && ui.is_none() {
        return Ok(None);
    }
    let mut out = DeclaredCsp::default();
    for (key, csp, fields) in [
        (WIDGET_CSP_KEY, openai, &OPENAI_CSP_FIELDS),
        ("ui.csp", ui, &UI_CSP_FIELDS),
    ] {
        if let Some(csp) = csp {
            let [c, r, f] = read_csp_lists(key, csp, fields)?;
            out.connect.extend(c);
            out.resource.extend(r);
            out.frame.extend(f);
        }
    }
    Ok(Some(out))
}

/// Check the widget CSP on a widget's `resources/read` contents.
///
/// Passes when `openai/widgetCSP` or `ui.csp` is present and every list it
/// carries is a list of strings. Empty lists are valid.
pub fn check_widget_csp(meta: Option<&Map<String, Value>>) -> Result<String, String> {
    match declared_csp(meta)? {
        None => Err(format!(
            "No {WIDGET_CSP_KEY} (or ui.csp) on the resources/read contents. Declare the \
             domains the widget connects to and loads from; empty lists are valid."
        )),
        Some(csp) => {
            let mut s = format!(
                "{} connect, {} resource, {} frame domain(s)",
                csp.connect.len(),
                csp.resource.len(),
                csp.frame.len()
            );
            if !csp.frame.is_empty() {
                s.push_str(" (frame domains need a justification when the plugin is submitted)");
            }
            Ok(s)
        },
    }
}

/// Keep only source expressions that cannot break out of a CSP directive.
fn safe_sources(sources: &[String]) -> Vec<&str> {
    sources
        .iter()
        .map(String::as_str)
        .filter(|s| {
            !s.is_empty()
                && !s.contains(|c: char| c.is_whitespace() || matches!(c, ';' | ',' | '\'' | '"'))
        })
        .collect()
}

/// An approximation of the sandbox CSP ChatGPT applies to a widget that
/// declared `csp`, for the preview to enforce on its iframe.
///
/// `'self'` is the preview server, which serves the widget runtime, the import
/// map target and WASM bridge files. Inline scripts and styles are allowed,
/// as widgets are served as inline HTML. Everything else must be declared.
/// OpenAI does not publish its exact policy, so treat a pass here as
/// necessary, not sufficient.
pub fn sandbox_policy(csp: &DeclaredCsp) -> String {
    let join = |base: &str, extra: &[String]| {
        let mut parts = vec![base.to_string()];
        parts.extend(safe_sources(extra).into_iter().map(String::from));
        parts.join(" ")
    };
    let frame = if safe_sources(&csp.frame).is_empty() {
        "'none'".to_string()
    } else {
        safe_sources(&csp.frame).join(" ")
    };
    [
        "default-src 'none'".to_string(),
        format!(
            "script-src {}",
            join("'self' 'unsafe-inline' 'wasm-unsafe-eval'", &csp.resource)
        ),
        format!(
            "style-src {}",
            join("'self' 'unsafe-inline'", &csp.resource)
        ),
        format!("img-src {}", join("'self' data: blob:", &csp.resource)),
        format!("font-src {}", join("'self' data:", &csp.resource)),
        format!("media-src {}", join("'self' data: blob:", &csp.resource)),
        format!("connect-src {}", join("'self'", &csp.connect)),
        format!("frame-src {frame}"),
    ]
    .join("; ")
}

/// The origin ChatGPT gives the widgets of a remote MCP server registered at
/// `mcp_url`: the first 32 lowercase hex characters of the SHA-256 of the
/// EXACT URL (no normalization), as
/// `https://mcp-endpoint-<hash>.web-sandbox.oaiusercontent.com`.
pub fn chatgpt_widget_origin(mcp_url: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let digest = Sha256::digest(mcp_url.as_bytes());
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("https://mcp-endpoint-{hex}.web-sandbox.oaiusercontent.com")
}

/// The preview's ChatGPT report for one widget's `resources/read` contents.
///
/// Shape: `{ checks: [{name, pass, detail}], csp: <policy or null>,
/// widgetOrigin }`. `csp` is the policy to enforce on the iframe; it is
/// built from empty lists when the widget declared none, as an undeclared
/// widget gets no external access.
pub fn contents_report(meta: Option<&Map<String, Value>>, mcp_url: &str) -> Value {
    let check = |name: &str, outcome: Result<String, String>| {
        let (pass, detail) = match outcome {
            Ok(d) => (true, d),
            Err(e) => (false, e),
        };
        json!({ "name": name, "pass": pass, "detail": detail })
    };
    let policy = match declared_csp(meta) {
        Ok(Some(csp)) => Some(sandbox_policy(&csp)),
        Ok(None) => Some(sandbox_policy(&DeclaredCsp::default())),
        Err(_) => None,
    };
    json!({
        "checks": [
            check("widget domain on contents", check_widget_domain(meta)),
            check("widget CSP on contents", check_widget_csp(meta)),
        ],
        "csp": policy,
        "widgetOrigin": chatgpt_widget_origin(mcp_url),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(v: Value) -> Map<String, Value> {
        v.as_object().expect("object").clone()
    }

    #[test]
    fn report_passes_for_complete_contents() {
        let m = meta(json!({
            "openai/widgetDomain": "https://app.example.com",
            "openai/widgetCSP": {"connect_domains": ["https://api.example.com"], "resource_domains": []}
        }));
        let r = contents_report(Some(&m), "https://app.example.com/mcp");
        assert!(r["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["pass"] == true));
        let csp = r["csp"].as_str().unwrap();
        assert!(
            csp.contains("connect-src 'self' https://api.example.com"),
            "{csp}"
        );
        assert!(csp.contains("frame-src 'none'"), "{csp}");
    }

    #[test]
    fn report_fails_bare_contents_and_still_enforces_a_closed_policy() {
        let r = contents_report(None, "http://localhost:3000/mcp");
        let checks = r["checks"].as_array().unwrap();
        assert!(checks.iter().all(|c| c["pass"] == false));
        let csp = r["csp"].as_str().unwrap();
        assert!(csp.starts_with("default-src 'none'"), "{csp}");
        assert!(csp.contains("connect-src 'self';"), "{csp}");
    }

    #[test]
    fn malformed_csp_fails_and_is_not_enforced() {
        let m = meta(json!({"openai/widgetCSP": {"connect_domains": "https://api.example.com"}}));
        let r = contents_report(Some(&m), "u");
        assert_eq!(r["checks"][1]["pass"], false);
        assert!(r["csp"].is_null());
    }

    #[test]
    fn both_csp_shapes_merge() {
        let m = meta(json!({
            "openai/widgetCSP": {"resource_domains": ["https://cdn.example.com"]},
            "ui": {"csp": {"connectDomains": ["https://api.example.com"], "frameDomains": ["https://embed.example.com"]}}
        }));
        let csp = declared_csp(Some(&m)).unwrap().unwrap();
        assert_eq!(csp.resource, ["https://cdn.example.com"]);
        assert_eq!(csp.connect, ["https://api.example.com"]);
        assert_eq!(csp.frame, ["https://embed.example.com"]);
        let policy = sandbox_policy(&csp);
        assert!(
            policy.contains("frame-src https://embed.example.com"),
            "{policy}"
        );
        assert!(
            policy.contains("img-src 'self' data: blob: https://cdn.example.com"),
            "{policy}"
        );
    }

    #[test]
    fn injected_sources_are_dropped() {
        let csp = DeclaredCsp {
            connect: vec![
                "https://ok.example.com".into(),
                "https://x.com; script-src *".into(),
                "'unsafe-eval'".into(),
                String::new(),
            ],
            ..DeclaredCsp::default()
        };
        let policy = sandbox_policy(&csp);
        assert!(
            policy.contains("connect-src 'self' https://ok.example.com;"),
            "{policy}"
        );
        assert!(!policy.contains("script-src *"), "{policy}");
        assert!(!policy.contains(" 'unsafe-eval'"), "{policy}");
    }

    #[test]
    fn widget_origin_matches_openai_formula() {
        // printf '%s' 'https://example.com/mcp' | shasum -a 256 | cut -c1-32
        assert_eq!(
            chatgpt_widget_origin("https://example.com/mcp"),
            "https://mcp-endpoint-c3d80a4ed901ee05b21755a88273b4a4.web-sandbox.oaiusercontent.com"
        );
    }
}
