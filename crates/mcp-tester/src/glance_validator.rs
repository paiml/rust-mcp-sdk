//! Checks a server's glances against the glance contract.
//!
//! A glance is a small summary a phone shows as a widget: an MCP resource
//! `glance://<name>` whose `resources/list` entry carries
//! `_meta["io.pmcp/glance"]` and whose `resources/read` returns a descriptor.
//! The contract is `docs/glance/contract-v1.md` in the SDK repository; the
//! rules themselves are `pmcp::server::glance`, the same code a server built
//! with the SDK runs before it sends a glance.
//!
//! The validator is pure: it reads results a caller already fetched, so it
//! works the same for a live server and for a recorded answer.

use crate::report::{TestCategory, TestResult};
use pmcp::server::glance::{
    check_text, is_glance_name, limits, plan, GlanceDescriptor, GlanceSize, GLANCE_META_KEY,
    GLANCE_MIME_TYPE, GLANCE_URI_SCHEME,
};
use pmcp::types::caching::CacheScope;
use pmcp::types::{Content, ListResourcesResult, ReadResourceResult, ResourceInfo};
use serde_json::Value;
use std::time::Duration;

/// The shortest list lifetime pmcp.run's proxy will cache, in milliseconds.
const MIN_SHARED_TTL_MS: u64 = 1000;

/// Checks glances. See the module documentation.
#[derive(Debug, Clone, Copy, Default)]
pub struct GlanceValidator;

fn pass(name: String, details: String) -> TestResult {
    TestResult::passed(name, TestCategory::Resources, Duration::ZERO, details)
}

fn fail(name: String, error: String) -> TestResult {
    TestResult::failed(name, TestCategory::Resources, Duration::ZERO, error)
}

/// A cache scope as the protocol writes it, or "absent".
fn scope(value: Option<&CacheScope>) -> String {
    value
        .and_then(|scope| serde_json::to_value(scope).ok())
        .and_then(|json| json.as_str().map(str::to_string))
        .unwrap_or_else(|| "absent".to_string())
}

fn warn(name: String, details: String) -> TestResult {
    TestResult::warning(name, TestCategory::Resources, Duration::ZERO, details)
}

impl GlanceValidator {
    /// Whether a resource is a glance.
    pub fn is_glance(resource: &ResourceInfo) -> bool {
        resource.uri.starts_with(GLANCE_URI_SCHEME)
    }

    /// The glances in a list, in the order the server gave them.
    pub fn glances(resources: &[ResourceInfo]) -> Vec<&ResourceInfo> {
        resources.iter().filter(|r| Self::is_glance(r)).collect()
    }

    /// Check the first page of `resources/list`: each glance entry, and that
    /// the glances come before every other resource.
    pub fn validate_list(&self, first_page: &ListResourcesResult) -> Vec<TestResult> {
        let resources = &first_page.resources;
        let mut results: Vec<TestResult> = Self::glances(resources)
            .into_iter()
            .map(Self::validate_entry)
            .collect();
        if results.is_empty() {
            return results;
        }
        let late = resources
            .iter()
            .skip_while(|r| Self::is_glance(r))
            .find(|r| Self::is_glance(r));
        let name = "Glances are listed first".to_string();
        results.push(match late {
            None => pass(
                name,
                format!("{} glances, ahead of every other resource", results.len()),
            ),
            Some(entry) => fail(
                name,
                format!(
                    "{} is listed after a resource that is not a glance; pmcp.run's discovery \
                     reads the first page only",
                    entry.uri
                ),
            ),
        });
        results
    }

    /// Check that no glance entry is on a later page of `resources/list`.
    pub fn validate_later_page(&self, page: &ListResourcesResult) -> Option<TestResult> {
        let late = Self::glances(&page.resources);
        late.first().map(|entry| {
            fail(
                "Glances are on the first page".to_string(),
                format!(
                    "{} is on a later page; pmcp.run's discovery reads the first page only",
                    entry.uri
                ),
            )
        })
    }

    fn entry_faults(entry: &ResourceInfo) -> Vec<String> {
        let mut faults = Vec::new();
        let name = entry.uri.trim_start_matches(GLANCE_URI_SCHEME);
        if !is_glance_name(name) {
            faults.push(format!(
                "the name \"{name}\" must be 1 to {} characters of a-z, 0-9 and '-', starting with \
                 a letter or digit",
                limits::NAME
            ));
        }
        if entry.mime_type.as_deref() != Some(GLANCE_MIME_TYPE) {
            faults.push(format!(
                "mimeType is {:?}, expected \"{GLANCE_MIME_TYPE}\"",
                entry.mime_type.as_deref().unwrap_or("absent")
            ));
        }
        let Some(Value::Object(glance)) = entry.meta.as_ref().and_then(|m| m.get(GLANCE_META_KEY))
        else {
            faults.push(format!("_meta[\"{GLANCE_META_KEY}\"] is missing"));
            return faults;
        };
        if glance.get("v").and_then(Value::as_f64) != Some(1.0) {
            faults.push("v must be 1".to_string());
        }
        let title = glance.get("title").and_then(Value::as_str).unwrap_or("");
        if title.trim().is_empty() || title.chars().count() > limits::TITLE {
            faults.push(format!("title must be 1 to {} characters", limits::TITLE));
        }
        let description = glance.get("description").and_then(Value::as_str);
        if description.is_some_and(|d| d.chars().count() > limits::ENTRY_DESCRIPTION) {
            faults.push(format!(
                "description is over {} characters",
                limits::ENTRY_DESCRIPTION
            ));
        }
        let sizes = glance.get("sizes").and_then(Value::as_array);
        let known = |size: &Value| {
            size.as_str()
                .is_some_and(|s| s.parse::<GlanceSize>().is_ok())
        };
        if !sizes.is_some_and(|sizes| !sizes.is_empty() && sizes.iter().all(known)) {
            faults.push("sizes must be a non-empty list of the six size names".to_string());
        }
        faults
    }

    fn validate_entry(entry: &ResourceInfo) -> TestResult {
        let name = format!("Glance entry {}", entry.uri);
        let faults = Self::entry_faults(entry);
        if !faults.is_empty() {
            return fail(name, faults.join("; "));
        }
        let glance = entry.meta.as_ref().and_then(|m| m.get(GLANCE_META_KEY));
        let field = |key: &str| glance.and_then(|g| g.get(key)).cloned().unwrap_or_default();
        pass(
            name,
            format!("title {}, sizes {}", field("title"), field("sizes")),
        )
    }

    /// Check the cache hints of the list. They exist on protocol 2026-07-28
    /// only, so call this for a list read on that version.
    pub fn validate_list_hints(&self, first_page: &ListResourcesResult) -> TestResult {
        let name = "The list can be shared".to_string();
        let public = matches!(first_page.cache_scope, Some(CacheScope::Public));
        let ttl = first_page.ttl_ms.unwrap_or(0);
        if public && ttl >= MIN_SHARED_TTL_MS {
            return pass(name, format!("cacheScope public, ttlMs {ttl}"));
        }
        warn(
            name,
            format!(
                "the list says cacheScope {}, ttlMs {ttl}; pmcp.run shares it between users only \
                 when it says public with a ttlMs of at least {MIN_SHARED_TTL_MS}. If every caller \
                 gets the same list, say so on the result",
                scope(first_page.cache_scope.as_ref())
            ),
        )
    }

    /// The widget sizes a list entry offers, in the contract's order. All six
    /// when the entry does not say, so nothing is hidden from the report.
    pub fn sizes(entry: &ResourceInfo) -> Vec<GlanceSize> {
        let listed: Vec<GlanceSize> = entry
            .meta
            .as_ref()
            .and_then(|m| m.get(GLANCE_META_KEY))
            .and_then(|g| g.get("sizes"))
            .and_then(Value::as_array)
            .map(|sizes| {
                sizes
                    .iter()
                    .filter_map(|size| serde_json::from_value(size.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        if listed.is_empty() {
            return GlanceSize::ALL.to_vec();
        }
        GlanceSize::ALL
            .into_iter()
            .filter(|size| listed.contains(size))
            .collect()
    }

    /// Check one glance's `resources/read` answer: shape, contract, and what
    /// each of the six widget sizes would show.
    pub fn validate_read(&self, uri: &str, result: &ReadResourceResult) -> Vec<TestResult> {
        self.validate_read_for_sizes(uri, result, &GlanceSize::ALL)
    }

    /// As [`Self::validate_read`], reporting only the sizes the glance
    /// offers: pass [`Self::sizes`] of its list entry.
    pub fn validate_read_for_sizes(
        &self,
        uri: &str,
        result: &ReadResourceResult,
        offered: &[GlanceSize],
    ) -> Vec<TestResult> {
        let name = format!("Glance {uri}");
        let text = match Self::descriptor_text(uri, result) {
            Ok(text) => text,
            Err(fault) => return vec![fail(name, fault)],
        };
        let report = check_text(text);
        if !report.is_ok() {
            return vec![fail(
                name,
                format!("breaks the contract: {}", report.errors.join("; ")),
            )];
        }
        // The text passed the checker, so the typed read cannot refuse it.
        let descriptor = match serde_json::from_str::<GlanceDescriptor>(text) {
            Ok(descriptor) => descriptor,
            Err(error) => return vec![fail(name, error.to_string())],
        };
        let sizes: Vec<String> = offered
            .iter()
            .map(|&size| format!("{size}: {}", plan(&descriptor, size).shown().join("+")))
            .collect();
        let mut results = vec![pass(
            name.clone(),
            format!("{} bytes; {}", report.bytes, sizes.join("; ")),
        )];
        if !report.warnings.is_empty() {
            results.push(warn(
                format!("{name}: long text"),
                format!("will be cut on the phone: {}", report.warnings.join("; ")),
            ));
        }
        results
    }

    /// Check the cache hints of one read. Protocol 2026-07-28 only.
    pub fn validate_read_hints(&self, uri: &str, result: &ReadResourceResult) -> TestResult {
        let name = format!("{uri} is private");
        let ttl_seconds = Self::descriptor_text(uri, result)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .and_then(|descriptor| descriptor.get("ttlSeconds")?.as_u64());
        if matches!(result.cache_scope, Some(CacheScope::Public)) {
            return fail(
                name,
                "the read says cacheScope public: a shared cache may then show one user's glance \
                 to another"
                    .to_string(),
            );
        }
        let ttl_ms = result.ttl_ms.unwrap_or(0);
        match ttl_seconds {
            Some(seconds) if ttl_ms != seconds.saturating_mul(1000) => warn(
                name,
                format!("ttlMs is {ttl_ms} but the descriptor's ttlSeconds is {seconds}"),
            ),
            _ => pass(
                name,
                format!(
                    "cacheScope {}, ttlMs {ttl_ms}",
                    scope(result.cache_scope.as_ref())
                ),
            ),
        }
    }

    fn descriptor_text<'a>(
        uri: &str,
        result: &'a ReadResourceResult,
    ) -> std::result::Result<&'a str, String> {
        let [content] = result.contents.as_slice() else {
            return Err(format!(
                "the read returned {} content items, expected 1",
                result.contents.len()
            ));
        };
        let Content::Resource {
            uri: content_uri,
            text: Some(text),
            mime_type,
            ..
        } = content
        else {
            return Err("the content is not a text resource".to_string());
        };
        if content_uri != uri {
            return Err(format!("the content's uri is {content_uri}"));
        }
        if mime_type.as_deref() != Some(GLANCE_MIME_TYPE) {
            return Err(format!(
                "the content's mimeType is {:?}, expected \"{GLANCE_MIME_TYPE}\"",
                mime_type.as_deref().unwrap_or("absent")
            ));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::TestStatus;
    use pmcp::server::glance::{Glance, Headline};
    use serde_json::json;

    fn entry(name: &str) -> ResourceInfo {
        Glance::new(name, "Queue", |_| async {
            Ok(GlanceDescriptor::new("Queue").headline(Headline::new("1")))
        })
        .entry()
    }

    fn statuses(results: &[TestResult]) -> Vec<TestStatus> {
        results.iter().map(|r| r.status.clone()).collect()
    }

    fn read_of(uri: &str, text: &str) -> ReadResourceResult {
        ReadResourceResult::new(vec![Content::resource_with_text(
            uri,
            text,
            GLANCE_MIME_TYPE,
        )])
    }

    #[test]
    fn sizes_are_the_offered_ones_or_all_six() {
        let entry = |sizes: Value| {
            let mut meta = serde_json::Map::new();
            meta.insert(
                GLANCE_META_KEY.to_string(),
                json!({ "v": 1, "sizes": sizes }),
            );
            ResourceInfo::new("glance://a", "a").with_meta(meta)
        };
        assert_eq!(
            GlanceValidator::sizes(&entry(json!(["medium", "small", "huge"]))),
            vec![GlanceSize::Small, GlanceSize::Medium]
        );
        assert_eq!(GlanceValidator::sizes(&entry(json!([]))).len(), 6);
        assert_eq!(
            GlanceValidator::sizes(&ResourceInfo::new("glance://a", "a")).len(),
            6
        );
    }

    #[test]
    fn a_server_without_glances_has_nothing_to_report() {
        let list = ListResourcesResult::new(vec![ResourceInfo::new("docs://a", "a")]);
        assert!(GlanceValidator.validate_list(&list).is_empty());
    }

    #[test]
    fn sdk_built_entries_pass_and_order_is_checked() {
        let other = ResourceInfo::new("docs://a", "a");
        let good = ListResourcesResult::new(vec![entry("queue"), entry("health"), other.clone()]);
        let results = GlanceValidator.validate_list(&good);
        assert_eq!(statuses(&results), vec![TestStatus::Passed; 3]);

        let late = ListResourcesResult::new(vec![entry("queue"), other, entry("health")]);
        let results = GlanceValidator.validate_list(&late);
        assert_eq!(results.last().unwrap().status, TestStatus::Failed);
        let error = results.last().unwrap().error.clone().unwrap();
        assert!(error.contains("glance://health"), "{error}");

        let page = ListResourcesResult::new(vec![entry("queue")]);
        assert!(GlanceValidator.validate_later_page(&page).is_some());
        assert!(GlanceValidator
            .validate_later_page(&ListResourcesResult::new(vec![]))
            .is_none());
    }

    #[test]
    fn every_entry_fault_is_named() {
        let mut meta = serde_json::Map::new();
        meta.insert(
            GLANCE_META_KEY.to_string(),
            json!({"v": 2, "title": "", "description": "d".repeat(121), "sizes": ["huge"]}),
        );
        let bad = ResourceInfo::new("glance://Bad_Name", "bad")
            .with_mime_type("application/json")
            .with_meta(meta);
        let result = GlanceValidator::validate_entry(&bad);
        let error = result.error.unwrap();
        for part in [
            "the name",
            "mimeType",
            "v must be 1",
            "title",
            "description",
            "sizes",
        ] {
            assert!(error.contains(part), "missing {part}: {error}");
        }
        let bare = ResourceInfo::new("glance://a", "a").with_mime_type(GLANCE_MIME_TYPE);
        let error = GlanceValidator::validate_entry(&bare).error.unwrap();
        assert!(error.contains("is missing"), "{error}");
    }

    #[test]
    fn a_valid_read_reports_each_size_and_long_text_warns() {
        let text =
            r#"{"v":1,"title":"A title that is far too long to fit","headline":{"value":"3"}}"#;
        let results = GlanceValidator.validate_read("glance://q", &read_of("glance://q", text));
        assert_eq!(
            statuses(&results),
            [TestStatus::Passed, TestStatus::Warning]
        );
        let details = results[0].details.clone().unwrap();
        assert!(details.contains("lockInline: inline"), "{details}");
    }

    #[test]
    fn a_read_that_breaks_the_contract_fails_with_the_reasons() {
        let text = r#"{"v":1,"title":"t","headline":{"value":"3"},"open":"http://x.example/"}"#;
        let results = GlanceValidator.validate_read("glance://q", &read_of("glance://q", text));
        let error = results[0].error.clone().unwrap();
        assert!(error.contains("open: must be an https URL"), "{error}");

        let wrong_uri = read_of(
            "glance://other",
            r#"{"v":1,"title":"t","gauge":{"value":1}}"#,
        );
        let results = GlanceValidator.validate_read("glance://q", &wrong_uri);
        assert_eq!(results[0].status, TestStatus::Failed);

        let none = ReadResourceResult::new(vec![]);
        let results = GlanceValidator.validate_read("glance://q", &none);
        assert!(results[0]
            .error
            .clone()
            .unwrap()
            .contains("0 content items"));

        let plain = ReadResourceResult::new(vec![Content::resource_with_text(
            "glance://q",
            "{}",
            "application/json",
        )]);
        let results = GlanceValidator.validate_read("glance://q", &plain);
        assert!(results[0].error.clone().unwrap().contains("mimeType"));
    }

    #[test]
    fn cache_hints() {
        let v = GlanceValidator;
        let list = ListResourcesResult::new(vec![entry("q")]);
        assert_eq!(v.validate_list_hints(&list).status, TestStatus::Warning);
        let shared = list
            .with_cache_scope(CacheScope::Public)
            .with_ttl_ms(300_000);
        assert_eq!(v.validate_list_hints(&shared).status, TestStatus::Passed);

        let text = r#"{"v":1,"title":"t","ttlSeconds":600,"gauge":{"value":1}}"#;
        let read = read_of("glance://q", text);
        let private = read
            .clone()
            .with_cache_scope(CacheScope::Private)
            .with_ttl_ms(600_000);
        assert_eq!(
            v.validate_read_hints("glance://q", &private).status,
            TestStatus::Passed
        );
        let drift = read
            .clone()
            .with_cache_scope(CacheScope::Private)
            .with_ttl_ms(5);
        assert_eq!(
            v.validate_read_hints("glance://q", &drift).status,
            TestStatus::Warning
        );
        let public = read
            .with_cache_scope(CacheScope::Public)
            .with_ttl_ms(600_000);
        assert_eq!(
            v.validate_read_hints("glance://q", &public).status,
            TestStatus::Failed
        );
    }
}
