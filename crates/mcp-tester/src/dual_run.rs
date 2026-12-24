//! The dual-era conformance run as a LIBRARY operation.
//!
//! `mcp-tester conformance --dual-run` and
//! `cargo pmcp test conformance --dual-run` both call
//! [`run_dual_conformance`], so the two commands cannot disagree about what a
//! dual run is or about when its findings fail the run. Before this module the
//! orchestration lived in the `mcp-tester` binary, where `cargo-pmcp` could not
//! reach it.
//!
//! This module prints nothing. A caller decides where the comparison and the
//! degradation notes go, because that depends on its output format.
//!
//! Contract: `provable-contracts/contracts/mcp-tester/dual-era-gate-v1.yaml`.

use crate::conformance::{ConformanceDomain, ConformanceRunner};
use crate::era_diff::{DifferenceClass, DualRunReport};
use crate::era_observations::{ObservedValue, RESULT_RESULT_TYPE};
use crate::report::{TestCategory, TestReport, TestResult, TestStatus};
use crate::tester::{self, EraProbeAuth, EraSupport, ServerTester};
use anyhow::Result;
use pmcp::types::protocol::PROTOCOL_VERSION_2026_07_28;
use pmcp::types::ProtocolVersion;
use std::time::Duration;

/// What a dual-era conformance run needs besides the URL.
#[derive(Debug, Clone, Default)]
pub struct DualRunOptions {
    /// Promote warnings to failures, exactly as a single run does.
    pub strict: bool,
    /// Restrict the suite to these domains; `None` runs all of them.
    pub domains: Option<Vec<ConformanceDomain>>,
    /// Budget for each connection, probe and request.
    pub timeout: Duration,
    /// Credentials and TLS posture, shared by the era probes and the suite
    /// runs. One value for both, so the detector can never run without the
    /// credentials the suite has.
    pub auth: EraProbeAuth,
    /// Make v2 suite failures, UNEXPECTED era differences and answers in the
    /// shape of the other protocol version fail the run.
    pub fail_on_era_findings: bool,
}

/// The result of [`run_dual_conformance`].
#[derive(Debug, Clone)]
pub struct DualRunOutcome {
    /// Which eras the endpoint was observed to serve.
    pub support: EraSupport,
    /// The report that decides the exit code. See [`fold_era_findings`].
    pub report: TestReport,
    /// The v1-versus-v2 comparison. `Some` exactly when `support` is
    /// [`EraSupport::Dual`].
    pub comparison: Option<DualRunReport>,
}

/// A plain-words summary of which protocol versions an endpoint serves.
///
/// For a line such as `Protocol versions: MCP 2025-11-25 only`.
pub fn era_support_summary(support: EraSupport) -> &'static str {
    match support {
        EraSupport::Dual => "MCP 2025-11-25 and 2026-07-28",
        EraSupport::V1Only => "MCP 2025-11-25 only",
        EraSupport::V2Only => "MCP 2026-07-28 only",
        EraSupport::NoEraSpoken => "no MCP version this tool speaks",
        EraSupport::Unreachable => "unknown (the endpoint did not answer)",
    }
}

/// How a pmcp server starts serving MCP 2026-07-28 next to 2025-11-25.
pub const V2_OPT_IN_HINT: &str = "\
Clients that try MCP 2026-07-28 first are refused and fall back to 2025-11-25.
To serve both, list both versions on the server builder (pmcp 2.18 or later):
    .with_supported_protocol_versions([
        ProtocolVersion(LATEST_PROTOCOL_VERSION.to_string()),
        ProtocolVersion(PROTOCOL_VERSION_2026_07_28.to_string()),
    ])
See the pmcp book, \"Migrating to MCP 2026-07-28 (v2)\".";

/// What to tell the user about a dual run that could not compare two versions.
///
/// `None` when both versions were served (the comparison speaks for itself) and
/// when the endpoint did not answer as MCP at all (the report's failure does).
/// A v1-only server also gets [`V2_OPT_IN_HINT`].
pub fn single_version_note(support: EraSupport) -> Option<String> {
    if !matches!(support, EraSupport::V1Only | EraSupport::V2Only) {
        return None;
    }
    let mut note = format!(
        "This server serves {}, so the suite ran once.",
        era_support_summary(support)
    );
    if support == EraSupport::V1Only {
        note.push('\n');
        note.push_str(V2_OPT_IN_HINT);
    }
    Some(note)
}

/// Turn a dual-run comparison into the one report that decides the exit code.
///
/// Without `gate` the result is the v1 report, test for test, so passing
/// `--dual-run` cannot change what the exit code means. With `gate`, every
/// FAILED v2 test, every UNEXPECTED era difference and every answer in the
/// shape of the other protocol version is appended as a named Core failure.
/// Each carries its origin in its name, so a red never leaves the reader
/// guessing which suite produced it.
///
/// EXPECTED and MISSING differences never add a failure: the first is correct by
/// the baseline, the second is a gap in what was observed, not a defect seen.
pub fn fold_era_findings(dual: &DualRunReport, gate: bool) -> TestReport {
    let mut out = dual.v1_report.clone();
    if !gate {
        return out;
    }
    for test in dual
        .v2_report
        .tests
        .iter()
        .filter(|t| t.status == TestStatus::Failed)
    {
        out.add_test(TestResult::failed(
            format!("[v2 suite] {}", test.name),
            TestCategory::Core,
            test.duration,
            test.error
                .clone()
                .unwrap_or_else(|| "v2 suite failure (no reason recorded)".to_string()),
        ));
    }
    for finding in dual
        .differences
        .iter()
        .filter(|d| d.class == DifferenceClass::Unexpected)
    {
        out.add_test(TestResult::failed(
            format!("[era] unexpected difference: {}", finding.observation_id),
            TestCategory::Core,
            Duration::ZERO,
            finding.detail.clone(),
        ));
    }
    for (name, reason) in wrong_version_answers(dual) {
        out.add_test(TestResult::failed(
            name,
            TestCategory::Core,
            Duration::ZERO,
            reason,
        ));
    }
    out
}

/// Answers that have the shape of the OTHER protocol version.
///
/// Every 2026-07-28 result carries `resultType` and no 2025-11-25 result does.
/// So a 2026-07-28 answer without it, or a 2025-11-25 answer with it, was
/// produced for the other version: typically by a cache between the client and
/// the server that keeps one answer for both.
///
/// The comparison cannot see this. Both runs then observe the same value, the
/// row is MISSING, and MISSING does not fail a run. This check reads each
/// answer on its own, so it also holds when both came from one cache entry.
/// An answer that could not be read is not judged.
fn wrong_version_answers(dual: &DualRunReport) -> Vec<(String, String)> {
    let mut found = Vec::new();
    if dual.v2_observations.get(RESULT_RESULT_TYPE) == Some(&ObservedValue::Absent) {
        found.push((
            "[era] 2026-07-28 answer has the 2025-11-25 shape".to_string(),
            "The `tools/list` result of a 2026-07-28 request has no `resultType`, which every \
             2026-07-28 result carries. A cache or proxy in front of the server may be \
             answering both protocol versions from one entry."
                .to_string(),
        ));
    }
    if dual.v1_observations.get(RESULT_RESULT_TYPE) == Some(&ObservedValue::Present) {
        found.push((
            "[era] 2025-11-25 answer has the 2026-07-28 shape".to_string(),
            "The `tools/list` result of a 2025-11-25 request carries `resultType`, which only \
             2026-07-28 results do. A cache or proxy in front of the server may be answering \
             both protocol versions from one entry."
                .to_string(),
        ));
    }
    found
}

/// Detect which eras `url` serves, then run the conformance suite once per era.
///
/// # Degradation is explicit, never an error
///
/// A dual run needs a server that serves BOTH eras. Against a single-era server
/// the outcome carries that era's ordinary report and no comparison: a v1-only
/// server is not non-conformant, it has not opted into `2026-07-28`. The caller
/// reads [`DualRunOutcome::support`] to say so.
///
/// An endpoint that does not answer, or answers in no era this tool speaks,
/// yields a report with one failure, so the caller's normal exit path reports
/// it.
///
/// # Streamable HTTP only
///
/// Both era probes and every raw wire observation are HTTP facts, so the
/// transport is pinned to `http` and never auto-detected.
///
/// # Errors
///
/// Returns an error when a tester cannot be constructed for `url`.
pub async fn run_dual_conformance(url: &str, options: &DualRunOptions) -> Result<DualRunOutcome> {
    let runner = ConformanceRunner::new(options.strict, options.domains.clone());
    let build = |pin_v2: bool| -> Result<ServerTester> {
        let tester = ServerTester::new(
            url,
            options.timeout,
            options.auth.insecure,
            options.auth.api_key.as_deref(),
            Some("http"),
            options.auth.oauth_middleware.clone(),
        )?;
        Ok(if pin_v2 {
            tester.with_protocol_version(ProtocolVersion(PROTOCOL_VERSION_2026_07_28.to_string()))
        } else {
            tester
        })
    };

    // The detector opens REAL connections, so it carries the SAME credentials
    // and TLS posture the suite runs will. Detecting with none of them reports
    // every authenticated endpoint as unreachable.
    let support = tester::detect_eras_with_auth(url, options.timeout, &options.auth).await;

    let (report, comparison) = match support {
        EraSupport::Dual => {
            let mut v1 = build(false)?;
            let mut v2 = build(true)?;
            let dual = runner.run_dual(&mut v1, &mut v2).await;
            (
                fold_era_findings(&dual, options.fail_on_era_findings),
                Some(dual),
            )
        },
        EraSupport::V1Only => (runner.run(&mut build(false)?).await, None),
        EraSupport::V2Only => (runner.run(&mut build(true)?).await, None),
        // Reachable but speaking no era we know is a CONFORMANCE finding.
        EraSupport::NoEraSpoken => (tester::no_era_spoken_report(url), None),
        // Unreachable is an INFRASTRUCTURE fault.
        EraSupport::Unreachable => (tester::unreachable_report(url), None),
    };

    Ok(DualRunOutcome {
        support,
        report,
        comparison,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::era_diff::ClassifiedDifference;
    use crate::era_observations::EraObservations;

    fn test_result(name: &str, status: TestStatus) -> TestResult {
        TestResult {
            name: name.to_string(),
            category: TestCategory::Tools,
            duration: Duration::from_millis(3),
            error: (status == TestStatus::Failed).then(|| format!("{name} broke")),
            status,
            details: None,
        }
    }

    fn report_of(tests: &[(&str, TestStatus)]) -> TestReport {
        let mut report = TestReport::new();
        for (name, status) in tests {
            report.add_test(test_result(name, status.clone()));
        }
        report
    }

    fn difference(id: &str, class: DifferenceClass) -> ClassifiedDifference {
        ClassifiedDifference {
            observation_id: id.to_string(),
            class,
            v1: None,
            v2: None,
            delta_id: None,
            provisional: false,
            detail: format!("{id} differs"),
        }
    }

    fn dual(
        v1: TestReport,
        v2: TestReport,
        differences: Vec<ClassifiedDifference>,
    ) -> DualRunReport {
        DualRunReport {
            schema_version: 1,
            era_support: "dual".to_string(),
            v1_report: v1,
            v2_report: v2,
            v1_observations: EraObservations::default(),
            v2_observations: EraObservations::default(),
            differences,
            suspicion: None,
            note: None,
        }
    }

    fn names(report: &TestReport) -> Vec<&str> {
        report.tests.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn without_the_gate_a_failing_v2_suite_does_not_fail_the_run() {
        let d = dual(
            report_of(&[("a", TestStatus::Passed)]),
            report_of(&[("a", TestStatus::Failed)]),
            vec![difference("header:x", DifferenceClass::Unexpected)],
        );
        let out = fold_era_findings(&d, false);
        assert_eq!(names(&out), vec!["a"]);
        assert!(!out.has_failures());
    }

    #[test]
    fn the_gate_names_each_v2_failure_and_unexpected_difference() {
        let d = dual(
            report_of(&[("a", TestStatus::Passed)]),
            report_of(&[
                ("a", TestStatus::Failed),
                ("b", TestStatus::Warning),
                ("c", TestStatus::Passed),
            ]),
            vec![
                difference("header:x", DifferenceClass::Unexpected),
                difference("header:y", DifferenceClass::Expected),
                difference("header:z", DifferenceClass::Missing),
            ],
        );
        let out = fold_era_findings(&d, true);
        assert_eq!(
            names(&out),
            vec!["a", "[v2 suite] a", "[era] unexpected difference: header:x"]
        );
        assert_eq!(out.summary.failed, 2);
        assert_eq!(out.tests[1].error.as_deref(), Some("a broke"));
        assert_eq!(out.tests[2].error.as_deref(), Some("header:x differs"));
    }

    fn with_result_type(
        mut d: DualRunReport,
        v1: Option<ObservedValue>,
        v2: Option<ObservedValue>,
    ) -> DualRunReport {
        if let Some(v) = v1 {
            d.v1_observations.0.insert(RESULT_RESULT_TYPE, v);
        }
        if let Some(v) = v2 {
            d.v2_observations.0.insert(RESULT_RESULT_TYPE, v);
        }
        d
    }

    fn clean() -> DualRunReport {
        dual(
            report_of(&[("a", TestStatus::Passed)]),
            report_of(&[("a", TestStatus::Passed)]),
            vec![difference("result.result_type", DifferenceClass::Missing)],
        )
    }

    /// FALSIFY-MTDE-010. A cache that hands the 2025-11-25 list to a
    /// 2026-07-28 client makes both runs see no `resultType`. The comparison
    /// calls that MISSING, which does not fail; this check does.
    #[test]
    fn the_gate_fails_a_v2_answer_in_the_v1_shape() {
        let d = with_result_type(
            clean(),
            Some(ObservedValue::Absent),
            Some(ObservedValue::Absent),
        );
        assert!(!fold_era_findings(&d, false).has_failures());
        let out = fold_era_findings(&d, true);
        assert_eq!(
            names(&out),
            vec!["a", "[era] 2026-07-28 answer has the 2025-11-25 shape"]
        );
        assert!(out.tests[1].error.as_deref().unwrap().contains("cache"));
    }

    /// FALSIFY-MTDE-010, the other direction: the 2026-07-28 list served to a
    /// 2025-11-25 client.
    #[test]
    fn the_gate_fails_a_v1_answer_in_the_v2_shape() {
        let d = with_result_type(
            clean(),
            Some(ObservedValue::Present),
            Some(ObservedValue::Present),
        );
        let out = fold_era_findings(&d, true);
        assert_eq!(
            names(&out),
            vec!["a", "[era] 2025-11-25 answer has the 2026-07-28 shape"]
        );
    }

    /// The correct shapes add nothing, and an answer that could not be read is
    /// not judged: a refused or oversized list is not a wrong-version answer.
    #[test]
    fn the_gate_accepts_correct_and_unreadable_answers() {
        let correct = with_result_type(
            clean(),
            Some(ObservedValue::Absent),
            Some(ObservedValue::Present),
        );
        assert!(!fold_era_findings(&correct, true).has_failures());

        let unreadable = with_result_type(
            clean(),
            Some(ObservedValue::Unavailable("too large".into())),
            Some(ObservedValue::Unavailable("too large".into())),
        );
        assert!(!fold_era_findings(&unreadable, true).has_failures());
        assert!(!fold_era_findings(&clean(), true).has_failures());
    }

    #[test]
    fn the_gate_passes_when_both_eras_are_clean() {
        let d = dual(
            report_of(&[("a", TestStatus::Passed)]),
            report_of(&[("a", TestStatus::Passed)]),
            vec![difference("header:y", DifferenceClass::Expected)],
        );
        assert!(!fold_era_findings(&d, true).has_failures());
    }

    #[test]
    fn options_debug_never_prints_the_api_key() {
        let options = DualRunOptions {
            auth: EraProbeAuth {
                api_key: Some("sk-very-secret".to_string()),
                ..EraProbeAuth::default()
            },
            ..DualRunOptions::default()
        };
        let printed = format!("{options:?}");
        assert!(!printed.contains("sk-very-secret"), "{printed}");
    }

    #[test]
    fn every_era_support_has_a_distinct_summary() {
        let all = [
            EraSupport::Dual,
            EraSupport::V1Only,
            EraSupport::V2Only,
            EraSupport::NoEraSpoken,
            EraSupport::Unreachable,
        ];
        let mut seen = std::collections::BTreeSet::new();
        for support in all {
            assert!(seen.insert(era_support_summary(support)), "{support:?}");
        }
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use crate::era_diff::ClassifiedDifference;
    use crate::era_observations::EraObservations;
    use proptest::prelude::*;

    fn status() -> impl Strategy<Value = TestStatus> {
        prop_oneof![
            Just(TestStatus::Passed),
            Just(TestStatus::Failed),
            Just(TestStatus::Warning),
            Just(TestStatus::Skipped),
        ]
    }

    fn report() -> impl Strategy<Value = TestReport> {
        proptest::collection::vec(
            ("[a-z]{1,8}", status(), proptest::option::of(".{0,12}")),
            0..8,
        )
        .prop_map(|tests| {
            let mut report = TestReport::new();
            for (name, status, error) in tests {
                report.add_test(TestResult {
                    name,
                    category: TestCategory::Core,
                    status,
                    duration: Duration::ZERO,
                    error,
                    details: None,
                });
            }
            report
        })
    }

    fn class() -> impl Strategy<Value = DifferenceClass> {
        prop_oneof![
            Just(DifferenceClass::Expected),
            Just(DifferenceClass::Unexpected),
            Just(DifferenceClass::Missing),
        ]
    }

    fn seen() -> impl Strategy<Value = Option<ObservedValue>> {
        proptest::option::of(prop_oneof![
            Just(ObservedValue::Present),
            Just(ObservedValue::Absent),
            ".{0,8}".prop_map(ObservedValue::Unavailable),
        ])
    }

    fn observed(result_type: Option<ObservedValue>) -> EraObservations {
        let mut observations = EraObservations::default();
        if let Some(value) = result_type {
            observations.0.insert(RESULT_RESULT_TYPE, value);
        }
        observations
    }

    fn dual() -> impl Strategy<Value = DualRunReport> {
        (
            report(),
            report(),
            proptest::collection::vec(("[a-z:]{1,10}", class()), 0..8),
            seen(),
            seen(),
        )
            .prop_map(|(v1, v2, differences, v1_seen, v2_seen)| DualRunReport {
                schema_version: 1,
                era_support: "dual".to_string(),
                v1_report: v1,
                v2_report: v2,
                v1_observations: observed(v1_seen),
                v2_observations: observed(v2_seen),
                differences: differences
                    .into_iter()
                    .map(|(observation_id, class)| ClassifiedDifference {
                        detail: format!("{observation_id} differs"),
                        observation_id,
                        class,
                        v1: None,
                        v2: None,
                        delta_id: None,
                        provisional: false,
                    })
                    .collect(),
                suspicion: None,
                note: None,
            })
    }

    fn key(test: &TestResult) -> (String, TestStatus, Option<String>) {
        (test.name.clone(), test.status.clone(), test.error.clone())
    }

    proptest! {
        /// FALSIFY-MTDE-002: without the gate the result is the v1 report.
        #[test]
        fn no_gate_is_the_v1_report(d in dual()) {
            let out = fold_era_findings(&d, false);
            let got: Vec<_> = out.tests.iter().map(key).collect();
            let want: Vec<_> = d.v1_report.tests.iter().map(key).collect();
            prop_assert_eq!(got, want);
            prop_assert_eq!(out.summary, d.v1_report.summary.clone());
        }

        /// FALSIFY-MTDE-001: the gate only appends failures after the v1 tests.
        #[test]
        fn gate_is_additive(d in dual()) {
            let out = fold_era_findings(&d, true);
            let v1_len = d.v1_report.tests.len();
            let head: Vec<_> = out.tests[..v1_len].iter().map(key).collect();
            let want: Vec<_> = d.v1_report.tests.iter().map(key).collect();
            prop_assert_eq!(head, want);

            let added = &out.tests[v1_len..];
            prop_assert!(added.iter().all(|t| t.status == TestStatus::Failed));
            let v2_failed = d.v2_report.tests.iter().filter(|t| t.status == TestStatus::Failed).count();
            let unexpected = d.differences.iter().filter(|x| x.class == DifferenceClass::Unexpected).count();
            // FALSIFY-MTDE-010: one more failure per answer in the other
            // version's shape, and none for an answer that could not be read.
            let wrong_shape = usize::from(
                d.v2_observations.get(RESULT_RESULT_TYPE) == Some(&ObservedValue::Absent),
            ) + usize::from(
                d.v1_observations.get(RESULT_RESULT_TYPE) == Some(&ObservedValue::Present),
            );
            let added_count = v2_failed + unexpected + wrong_shape;
            prop_assert_eq!(added.len(), added_count);
            prop_assert_eq!(
                out.has_failures(),
                d.v1_report.has_failures() || added_count > 0
            );
            prop_assert_eq!(out.summary.total, out.tests.len());
        }
    }
}
