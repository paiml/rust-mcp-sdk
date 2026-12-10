//! Property-based tests for `AppValidator::validate_widgets`.

use mcp_tester::{AppValidationMode, AppValidator, TestStatus};
use proptest::prelude::*;

fn run_validator(html: &str) -> Vec<TestStatus> {
    let validator = AppValidator::new(AppValidationMode::ClaudeDesktop, None);
    validator
        .validate_widgets(&[(
            "prop-tool".to_string(),
            "ui://prop-test".to_string(),
            html.to_string(),
        )])
        .into_iter()
        .map(|r| r.status)
        .collect()
}

proptest! {
    #[test]
    fn prop_scan_never_panics(html in r"\PC{0,4096}") {
        let _ = run_validator(&html);
    }

    #[test]
    fn prop_whitespace_idempotent(html in r"[a-zA-Z<>/= .]{0,500}") {
        let s1 = run_validator(&html);
        let html2 = html.replace(' ', "  ").replace('\n', "\n\n");
        let s2 = run_validator(&html2);
        prop_assert_eq!(s1.len(), s2.len(), "result vec length must be stable under whitespace doubling");
        let count1_failed = s1.iter().filter(|s| **s == TestStatus::Failed).count();
        let count2_failed = s2.iter().filter(|s| **s == TestStatus::Failed).count();
        prop_assert_eq!(count1_failed, count2_failed, "Failed count must match across whitespace-doubled bodies");
        let count1_warn = s1.iter().filter(|s| **s == TestStatus::Warning).count();
        let count2_warn = s2.iter().filter(|s| **s == TestStatus::Warning).count();
        prop_assert_eq!(count1_warn, count2_warn, "Warning count must match across whitespace-doubled bodies");
    }

    /// G3 invariant: handler detection is INDEPENDENT of SDK-signal presence.
    ///
    /// For any combination of SDK-presence signals (present or absent) and any
    /// subset of the four required handler member-assignments (0..=4), the
    /// validator must report `Passed` for EXACTLY the handlers that were
    /// injected and `Failed` for those that were not. This holds regardless of
    /// whether any SDK-presence signal fires — i.e. there is no SDK→handler
    /// cascade.
    ///
    /// This is the property-level encoding of `78-VERIFICATION.md` Gap G3:
    /// "SDK-detection failure cascades to all 8 handler/connect checks".
    ///
    /// Search space: 8 booleans -> 256 input shapes per proptest run.
    #[test]
    fn prop_g3_handler_detection_independent_of_sdk(
        // 4 booleans: include each handler member-assignment?
        include_onteardown in any::<bool>(),
        include_ontoolinput in any::<bool>(),
        include_ontoolcancelled in any::<bool>(),
        include_onerror in any::<bool>(),
        // 4 booleans: include each SDK-presence signal?
        include_log_prefix in any::<bool>(),
        include_method_initialize in any::<bool>(),
        include_method_tool_result in any::<bool>(),
        include_legacy_import in any::<bool>(),
    ) {
        // Build a synthetic widget body from the booleans.
        let mut script = String::from("\"use strict\";");
        if include_log_prefix {
            script.push_str(r#"console.log("[ext-apps] boot");"#);
        }
        if include_method_initialize {
            script.push_str(r#"var m="ui/initialize";"#);
        }
        if include_method_tool_result {
            script.push_str(r#"var n="ui/notifications/tool-result";"#);
        }
        if include_legacy_import {
            // Synthesize the literal in a non-import context (e.g. a string
            // literal) so the SDK-presence signal fires without requiring
            // valid JS module syntax inside the proptest body.
            script.push_str(r#"var p="@modelcontextprotocol/ext-apps";"#);
        }
        script.push_str("var obj={};");
        if include_onteardown {
            script.push_str("obj.onteardown=async()=>({});");
        }
        if include_ontoolinput {
            script.push_str("obj.ontoolinput=function(p){};");
        }
        if include_ontoolcancelled {
            script.push_str("obj.ontoolcancelled=function(p){};");
        }
        if include_onerror {
            script.push_str("obj.onerror=function(e){};");
        }
        let html = format!("<html><body><script>{script}</script></body></html>");

        let validator = AppValidator::new(AppValidationMode::ClaudeDesktop, None);
        let results = validator.validate_widgets(&[(
            "prop-g3".to_string(),
            "ui://prop-g3".to_string(),
            html,
        )]);

        let handler_status = |name: &str| -> Option<TestStatus> {
            results
                .iter()
                .find(|r| r.name.contains(&format!("handler: {name}")))
                .map(|r| r.status.clone())
        };

        // Each handler row must exist AND its status must match injection.
        // Inlined (not closured) so prop_assert_eq! returns directly from
        // the test body — proptest's `?` propagation from nested closures
        // is brittle across versions.
        let s_onteardown = handler_status("onteardown")
            .expect("handler row for onteardown must exist");
        if include_onteardown {
            prop_assert_eq!(s_onteardown, TestStatus::Passed,
                "onteardown should be Passed when injected (regardless of SDK signals)");
        } else {
            prop_assert_eq!(s_onteardown, TestStatus::Failed,
                "onteardown should be Failed when not injected");
        }

        let s_ontoolinput = handler_status("ontoolinput")
            .expect("handler row for ontoolinput must exist");
        if include_ontoolinput {
            prop_assert_eq!(s_ontoolinput, TestStatus::Passed,
                "ontoolinput should be Passed when injected (regardless of SDK signals)");
        } else {
            prop_assert_eq!(s_ontoolinput, TestStatus::Failed,
                "ontoolinput should be Failed when not injected");
        }

        let s_ontoolcancelled = handler_status("ontoolcancelled")
            .expect("handler row for ontoolcancelled must exist");
        if include_ontoolcancelled {
            prop_assert_eq!(s_ontoolcancelled, TestStatus::Passed,
                "ontoolcancelled should be Passed when injected (regardless of SDK signals)");
        } else {
            prop_assert_eq!(s_ontoolcancelled, TestStatus::Failed,
                "ontoolcancelled should be Failed when not injected");
        }

        let s_onerror = handler_status("onerror")
            .expect("handler row for onerror must exist");
        if include_onerror {
            prop_assert_eq!(s_onerror, TestStatus::Passed,
                "onerror should be Passed when injected (regardless of SDK signals)");
        } else {
            prop_assert_eq!(s_onerror, TestStatus::Failed,
                "onerror should be Failed when not injected");
        }
    }

    /// G2 cycle-2 false-positive guard: the widened constructor regex
    /// `[^}]{0,200}\bname\s*:[^,}]{0,100},\s*version\s*:` must NOT match
    /// arbitrary `new <Class>({<key1>:<val1>,<key2>:<val2>})` shapes when
    /// neither key is `name`+`version`.
    ///
    /// This guards against the Plan 78-10 Task 1 widening over-matching
    /// benign code that uses `new SomeClass({...})` with arbitrary keys.
    /// The regex requires `name` AND `version` keys in adjacent positions
    /// — non-`name`/`version` keys must not satisfy the constructor signal.
    ///
    /// Search space: ~12 keys × ~12 keys × class-name space. Default
    /// proptest config (256 cases) covers a wide swath.
    #[test]
    fn prop_g2_cycle2_no_false_positive_on_unrelated_keys(
        class_name in "[A-Za-z][A-Za-z0-9]{0,15}",
        key1 in "(foo|bar|baz|qux|year|month|day|color|size|width|height|tag)",
        val1 in "[A-Za-z0-9]{1,10}",
        key2 in "(foo|bar|baz|qux|year|month|day|color|size|width|height|tag)",
        val2 in "[A-Za-z0-9]{1,10}",
    ) {
        let html = format!(
            "<html><body><script>var i = new {class_name}({{{key1}:\"{val1}\",{key2}:\"{val2}\"}});</script></body></html>"
        );
        let validator = AppValidator::new(AppValidationMode::ClaudeDesktop, None);
        let results = validator.validate_widgets(&[(
            "prop-g2-cycle2".to_string(),
            "ui://prop-g2-cycle2".to_string(),
            html,
        )]);
        let ctor_row = results.iter().find(|r| r.name.contains("App constructor"));
        prop_assert!(
            ctor_row.is_some(),
            "App constructor row must be emitted under ClaudeDesktop mode",
        );
        prop_assert_eq!(
            ctor_row.unwrap().status.clone(),
            TestStatus::Failed,
            "G2 cycle-2: must NOT match new <Class>({{<key1>,<key2>}}) without name+version keys",
        );
    }
}

// ---------------------------------------------------------------------------
// Phase 130 (D-02): public assertion helpers used by visual scenarios.
// ---------------------------------------------------------------------------

mod visual_assertions {
    use mcp_tester::assertions::{
        get_value_at_path, substitute_json, substitute_str, SubstitutionMode,
    };
    use proptest::prelude::*;
    use serde_json::{json, Value};
    use std::collections::HashMap;

    proptest! {
        /// For any vector and any in-range index, `a.{i}` is `v[i]`.
        #[test]
        fn visual_path_numeric_segment_indexes_arrays(
            v in proptest::collection::vec(any::<i64>(), 1..32),
            seed in any::<usize>(),
        ) {
            let i = seed % v.len();
            let doc = json!({ "a": v.clone() });
            let path = format!("a.{i}");
            prop_assert_eq!(get_value_at_path(&doc, &path), Some(&Value::from(v[i])));
        }

        /// A whole `${v}` token keeps the variable's JSON type in visual mode.
        #[test]
        fn visual_subst_whole_token_keeps_type(n in any::<i64>()) {
            let vars: HashMap<String, Value> = [("v".to_string(), Value::from(n))].into();
            prop_assert_eq!(
                substitute_json(&json!("${v}"), &vars, SubstitutionMode::Visual),
                Value::from(n)
            );
        }

        /// An unknown token is left literal in both modes.
        #[test]
        fn visual_subst_unknown_token_left_literal(
            name in "[a-z_][a-z0-9_]{0,10}(\\.[a-z0-9_]{1,6})?",
        ) {
            let vars: HashMap<String, Value> = HashMap::new();
            let token = format!("${{{name}}}");
            for mode in [SubstitutionMode::Legacy, SubstitutionMode::Visual] {
                prop_assert_eq!(substitute_str(&token, &vars, mode), token.clone());
                prop_assert_eq!(
                    substitute_json(&json!(token.clone()), &vars, mode),
                    json!(token.clone())
                );
            }
        }

        /// `get_value_at_path` returns, without panicking, for any path at all.
        #[test]
        fn visual_path_any_string_never_panics(
            path in prop_oneof![".{0,40}", "[a-z0-9.\\[\\]]{0,40}"],
        ) {
            let doc = json!({
                "a": [1, {"b": [2, 3]}],
                "": [4],
                "0": {"x": "y"},
                "items": [{"id": 1}],
            });
            let _ = get_value_at_path(&doc, &path);
        }
    }
}

// ---------------------------------------------------------------------------
// Phase 130-03 (D-04, D-13, D-16): the visual runner's pure decisions. These
// names are the falsification tests of provable-contracts
// mcp-tester/visual-scenario-v1.yaml.
// ---------------------------------------------------------------------------

mod visual_decisions {
    use mcp_tester::assertions::SubstitutionMode;
    use mcp_tester::visual_core::{
        classify_match_count, disposition, exit_code, halts_after, path_slug, resolve_selector,
        settle_decision, BridgeLogSlice, Disposition, EntryKind, LogEntry, RunTotals,
        SelectorErrorKind, SettleState, StepStatus, MAX_SLUG_LEN, SETTLE_QUIET_MS,
    };
    use proptest::prelude::*;
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet};

    const EPOCH: u64 = 7;

    fn request(seq: u64, t: u64, epoch: u64, id: Value, method: &str) -> LogEntry {
        LogEntry {
            seq,
            t,
            epoch,
            incoming: true,
            kind: EntryKind::Request,
            id: Some(id),
            method: Some(method.to_string()),
            // A label that names a different method: decisions must not read it
            label: Some("ui/initialize".to_string()),
            raw: Value::Null,
        }
    }

    fn response(seq: u64, t: u64, epoch: u64, id: Value) -> LogEntry {
        LogEntry {
            seq,
            t,
            epoch,
            incoming: false,
            kind: EntryKind::Response,
            id: Some(id),
            method: None,
            label: None,
            raw: Value::Null,
        }
    }

    fn slice(entries: Vec<LogEntry>) -> BridgeLogSlice {
        let next_seq = entries.iter().map(|e| e.seq + 1).max().unwrap_or(0);
        BridgeLogSlice {
            entries,
            dropped: 0,
            next_seq,
        }
    }

    /// Long after every entry: only pairing can stop it settling
    const LATE: u64 = 10_000_000;

    fn pending_count(state: &SettleState) -> usize {
        match state {
            SettleState::Pending(methods) => methods.len(),
            _ => 0,
        }
    }

    fn any_status() -> impl Strategy<Value = StepStatus> {
        prop_oneof![
            Just(StepStatus::Pass),
            Just(StepStatus::Fail),
            Just(StepStatus::SelectorError),
            Just(StepStatus::RealHostOnly),
            Just(StepStatus::Blocked),
        ]
    }

    fn any_totals() -> impl Strategy<Value = RunTotals> {
        (
            0usize..20,
            0usize..20,
            0usize..20,
            0usize..20,
            0usize..20,
            0usize..20,
        )
            .prop_map(
                |(pass, fail, selector_error, blocked, real_host_only, tolerated)| RunTotals {
                    pass,
                    fail,
                    selector_error,
                    blocked,
                    real_host_only,
                    tolerated,
                    executed: pass + fail + selector_error + tolerated,
                },
            )
    }

    proptest! {
        /// Any unanswered request of the current epoch keeps the bridge Pending.
        #[test]
        fn settle_pending_never_settles(
            n in 1usize..8,
            mask in any::<u8>(),
            since in 0u64..1_000,
        ) {
            let mut entries = Vec::new();
            for i in 0..n {
                entries.push(request(i as u64, 10 + i as u64, EPOCH, json!(i), "tools/call"));
            }
            let mut answered = 0;
            for i in 0..n - 1 {
                if mask & (1 << i) != 0 {
                    entries.push(response((n + i) as u64, 50, EPOCH, json!(i)));
                    answered += 1;
                }
            }
            let state = settle_decision(&slice(entries), EPOCH, since, LATE, SETTLE_QUIET_MS);
            prop_assert!(state != SettleState::Settled);
            prop_assert_eq!(pending_count(&state), n - answered);
            if let SettleState::Pending(methods) = state {
                prop_assert!(methods.iter().all(|m| m == "tools/call"), "method, never label");
            }
        }

        /// A response with id "1" does not answer a request with id 1.
        #[test]
        fn settle_string_id_does_not_answer_number_id(n in any::<u32>()) {
            let entries = vec![
                request(0, 1, EPOCH, json!(n), "ui/message"),
                response(1, 2, EPOCH, json!(n.to_string())),
            ];
            let state = settle_decision(&slice(entries), EPOCH, 0, LATE, SETTLE_QUIET_MS);
            prop_assert_eq!(state, SettleState::Pending(vec!["ui/message".to_string()]));
        }

        /// Entries of other epochs are ignored, pending or not.
        #[test]
        fn settle_other_epoch_ignored(other in 0u64..1_000, since in 0u64..1_000) {
            prop_assume!(other != EPOCH);
            let entries = vec![request(0, LATE, other, json!(1), "tools/call")];
            let state = settle_decision(
                &slice(entries),
                EPOCH,
                since,
                since + SETTLE_QUIET_MS + 1,
                SETTLE_QUIET_MS,
            );
            prop_assert_eq!(state, SettleState::Settled);
        }

        /// With nothing pending, Settled exactly when now - max(last t, since) > quiet.
        #[test]
        fn settle_quiet_window_measured_from_since(
            since in 0u64..1_000_000,
            last_t in 0u64..1_000_000,
            gap in 0u64..1_000,
            quiet in 0u64..500,
        ) {
            let entries = vec![
                request(0, last_t.saturating_sub(1), EPOCH, json!(1), "tools/call"),
                response(1, last_t, EPOCH, json!(1)),
            ];
            let now = since.max(last_t) + gap;
            let state = settle_decision(&slice(entries), EPOCH, since, now, quiet);
            if gap > quiet {
                prop_assert_eq!(state, SettleState::Settled);
            } else {
                prop_assert_eq!(state, SettleState::NotQuiet);
            }
        }

        /// A response that precedes every request with its id answers nothing,
        /// and an earlier response never answers a later reuse of the id.
        #[test]
        fn settle_earlier_response_never_answers_later_request(id in any::<i64>()) {
            let before = vec![
                response(0, 1, EPOCH, json!(id)),
                request(1, 2, EPOCH, json!(id), "tools/call"),
            ];
            let state = settle_decision(&slice(before), EPOCH, 0, LATE, SETTLE_QUIET_MS);
            prop_assert_eq!(pending_count(&state), 1);

            let reuse = vec![
                request(0, 1, EPOCH, json!(id), "tools/call"),
                response(1, 2, EPOCH, json!(id)),
                request(2, 3, EPOCH, json!(id), "ui/message"),
            ];
            let state = settle_decision(&slice(reuse), EPOCH, 0, LATE, SETTLE_QUIET_MS);
            prop_assert_eq!(state, SettleState::Pending(vec!["ui/message".to_string()]));
        }

        /// k requests sharing an id and m <= k later responses leave k - m pending.
        #[test]
        fn settle_fifo_pairs_duplicate_ids(k in 1usize..10, seed in any::<usize>()) {
            let m = seed % (k + 1);
            let mut entries: Vec<LogEntry> = (0..k)
                .map(|i| request(i as u64, 1, EPOCH, json!(7), "tools/call"))
                .collect();
            entries.extend((0..m).map(|i| response((k + i) as u64, 2, EPOCH, json!(7))));
            let state = settle_decision(&slice(entries), EPOCH, 0, LATE, SETTLE_QUIET_MS);
            if m == k {
                prop_assert_eq!(state, SettleState::Settled);
            } else {
                prop_assert_eq!(pending_count(&state), k - m);
            }
        }

        /// A slice that dropped entries is Truncated, whatever it holds.
        #[test]
        fn settle_truncated_never_settles(dropped in 1u64..10_000, answered in any::<bool>()) {
            let mut entries = vec![request(0, 1, EPOCH, json!(1), "tools/call")];
            if answered {
                entries.push(response(1, 2, EPOCH, json!(1)));
            }
            let mut s = slice(entries);
            s.dropped = dropped;
            let state = settle_decision(&s, EPOCH, 0, LATE, SETTLE_QUIET_MS);
            prop_assert_eq!(state, SettleState::Truncated { dropped });
        }

        /// A run in which no step executed is exit 2 (D-10): a run that tests
        /// nothing never passes, whatever else is set.
        #[test]
        fn exit_code_zero_executed_is_2(totals in any_totals(), parse in any::<bool>()) {
            let mut nothing_ran = totals;
            nothing_ran.pass = 0;
            nothing_ran.fail = 0;
            nothing_ran.selector_error = 0;
            nothing_ran.tolerated = 0;
            nothing_ran.executed = 0;
            prop_assert_eq!(exit_code(&nothing_ran, parse), 2);
        }

        /// A selector error or a parse error is exit 2 whatever else is set,
        /// and so is a run that executed nothing.
        #[test]
        fn exit_code_selector_error_dominates(mut totals in any_totals(), parse in any::<bool>()) {
            let expected = if parse || totals.selector_error > 0 || totals.executed == 0 {
                2
            } else if totals.fail > 0 || totals.blocked > 0 {
                1
            } else {
                0
            };
            prop_assert_eq!(exit_code(&totals, parse), expected);
            totals.selector_error += 1;
            prop_assert_eq!(exit_code(&totals, parse), 2);
            prop_assert_eq!(exit_code(&totals, true), 2);
        }

        /// real_host_only never changes the exit code.
        #[test]
        fn exit_code_real_host_only_never_changes_exit(
            totals in any_totals(),
            other in 0usize..1_000,
            parse in any::<bool>(),
        ) {
            let mut changed = totals;
            changed.real_host_only = other;
            prop_assert_eq!(exit_code(&totals, parse), exit_code(&changed, parse));
        }

        /// A tolerated failure (a legacy `continue_on_failure` step whose
        /// scenario still succeeded) never changes the exit code, once at least
        /// one step ran: moving `tolerated` and `executed` together keeps it.
        #[test]
        fn exit_code_tolerated_never_changes_exit(
            totals in any_totals(),
            other in 0usize..1_000,
            parse in any::<bool>(),
        ) {
            // Strip the generated tolerated steps and add one pass, so the
            // base run executed at least one step.
            let mut base = totals;
            base.executed -= base.tolerated;
            base.tolerated = 0;
            base.pass += 1;
            base.executed += 1;
            let mut changed = base;
            changed.tolerated = other;
            changed.executed += other;
            prop_assert_eq!(exit_code(&base, parse), exit_code(&changed, parse));
        }

        /// Every `{key}` with a value is replaced; an unfilled one is an error.
        #[test]
        fn selector_fill_replaces_every_key(
            keys in proptest::collection::btree_set("[a-z]{1,6}", 1..5),
            values in proptest::collection::vec(any::<u32>(), 5),
        ) {
            let template = keys
                .iter()
                .map(|k| format!("[data-{k}=\"{{{k}}}\"]"))
                .collect::<Vec<_>>()
                .join(" ");
            let selectors: BTreeMap<String, String> =
                [("s".to_string(), template)].into_iter().collect();
            let with_: BTreeMap<String, Value> = keys
                .iter()
                .zip(values.iter())
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect();
            let css = resolve_selector(&selectors, "s", &with_).unwrap();
            prop_assert!(!css.contains('{'), "{}", css);
            for (k, v) in keys.iter().zip(values.iter()) {
                let filled = format!("[data-{k}=\"{v}\"]");
                prop_assert!(css.contains(&filled), "{}", css);
            }
            let missing: BTreeSet<&String> = keys.iter().take(1).collect();
            let partial: BTreeMap<String, Value> = with_
                .iter()
                .filter(|(k, _)| !missing.contains(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let err = resolve_selector(&selectors, "s", &partial).unwrap_err();
            prop_assert_eq!(err.kind, SelectorErrorKind::Unresolved);
        }

        /// classify_match_count is Ok exactly when the count is 1.
        #[test]
        fn selector_exactly_one(count in 0usize..10_000) {
            let verdict = classify_match_count("t", "#t", count);
            prop_assert_eq!(verdict.is_ok(), count == 1);
            if let Err(e) = verdict {
                let expected = format!("matched {count} elements, expected exactly 1");
                prop_assert!(e.to_string().contains(&expected));
            }
        }

        /// Once halted, a preview-runnable step is never Run.
        #[test]
        fn cascade_halted_never_runs(runs_on_preview in any::<bool>()) {
            prop_assert_ne!(disposition(true, runs_on_preview), Disposition::Run);
            prop_assert_eq!(
                disposition(false, runs_on_preview) == Disposition::Run,
                runs_on_preview
            );
        }

        /// A slug is never empty, at most 60 characters, only a-z, 0-9 and
        /// hyphen, and never contains "..".
        #[test]
        fn slug_is_path_safe(input in prop_oneof!["\\PC{0,200}", "[./\\\\ a-zA-Z0-9-]{0,200}"]) {
            let slug = path_slug(&input);
            prop_assert!(!slug.is_empty());
            prop_assert!(slug.len() <= MAX_SLUG_LEN);
            prop_assert!(slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "{}", slug);
            prop_assert!(!slug.contains(".."));
            prop_assert!(!slug.starts_with('-') && !slug.ends_with('-'), "{}", slug);
        }

        /// Legacy halts exactly on `stop_on_failure && !continue_on_failure` for
        /// Fail; Visual halts on every Fail and SelectorError; nothing else halts.
        #[test]
        fn cascade_legacy_matches_execute_break_rule(
            stop in any::<bool>(),
            cont in any::<bool>(),
            status in any_status(),
        ) {
            let legacy = halts_after(SubstitutionMode::Legacy, stop, cont, status);
            prop_assert_eq!(legacy, status == StepStatus::Fail && stop && !cont);
            let visual = halts_after(SubstitutionMode::Visual, stop, cont, status);
            prop_assert_eq!(
                visual,
                matches!(status, StepStatus::Fail | StepStatus::SelectorError)
            );
        }
    }
}
