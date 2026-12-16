//! `cargo pmcp test generate --visual`: a visual scenario skeleton (D-17).
//!
//! Connects to a running server, keeps the tools that link a widget, reads each
//! widget's HTML once and seeds a `selectors` block from its `data-testid` hooks.
//! Every value the generator cannot know (step intents, required arguments, each
//! widget's ready element) is written as the literal text `FILL IN`. The output is
//! a pure function of the server's tool list and widget HTML: no model is called
//! and no prose is compiled.
//!
//! The YAML is written by hand so that it can carry guidance comments, which a
//! serializer cannot emit. Every server-supplied string goes through
//! [`yaml_str`] (a JSON string, which is a valid YAML double-quoted scalar) or,
//! inside a comment, through [`single_line`].

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};
use colored::Colorize;
use mcp_tester::{AppValidator, ServerTester, TestStatus};
use pmcp::types::ToolInfo;
use regex::Regex;

use super::apps::{dedup_widget_uris, read_widget_bodies, DedupedWidgetUris, WidgetReads};
use crate::commands::auth;
use crate::commands::flags::{AuthFlags, ServerFlags};
use crate::commands::GlobalFlags;

/// Where the guide that explains how to fill a skeleton in lives.
const GUIDE_URL: &str =
    "https://github.com/paiml/rust-mcp-sdk/blob/main/src/server/mcp_apps/GUIDE.md#visual-testing";

/// Value of every required tool argument.
const FILL_IN: &str = "FILL IN";

/// Value of every `{tool}_ready` selector. It is not valid CSS, so a run that
/// reaches it reports `selector_error` (exit 2) until it is filled in.
const READY_PLACEHOLDER: &str =
    "FILL IN: a CSS selector that matches exactly one element once this widget has rendered";

/// Intent of every generated `ui_open` step.
const INTENT_PLACEHOLDER: &str = "FILL IN: what the user asks for that shows this widget";

/// Appended to every selector seeded from a hook.
const MANY_NOTE: &str =
    " # may match more than one element; add :nth-of-type({n}) or a parent scope";

/// How many candidate hooks the comment above a ready selector lists.
const MAX_READY_CANDIDATES: usize = 5;

/// Connection timeout for the generator's MCP session.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// One widget-linked tool, as the skeleton needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LinkedWidget {
    /// Tool name, exactly as the server lists it.
    pub(super) tool: String,
    /// The widget URI the tool links.
    pub(super) uri: String,
    /// Names in the tool's `inputSchema.required`, in order.
    pub(super) required_args: Vec<String>,
    /// Every hook in the widget HTML, deduplicated in first-seen order.
    pub(super) testids: Vec<String>,
    /// Up to five hooks that occur exactly once in attribute form.
    pub(super) ready_candidates: Vec<String>,
    /// Why the widget body could not be read, when it could not.
    pub(super) read_error: Option<String>,
}

/// Matches `data-testid="ID"`, `data-testid='ID'` and `dataset.testid = "ID"`
/// (or `'ID'`). Group 1 is the form, group 2 or 3 the id. The regex crate runs
/// in linear time and the pattern has no backreferences.
fn testid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"\b(data-testid|dataset\.testid)\s*=\s*(?:"([A-Za-z0-9_-]+)"|'([A-Za-z0-9_-]+)')"#,
        )
        .expect("the test-id pattern is a valid regex")
    })
}

/// Every hook occurrence in `html`: `(is attribute form, id)`.
fn testid_matches(html: &str) -> impl Iterator<Item = (bool, &str)> {
    testid_regex().captures_iter(html).filter_map(|c| {
        let id = c.get(2).or_else(|| c.get(3))?.as_str();
        Some((&c[1] == "data-testid", id))
    })
}

/// Every `data-testid` hook in `html`, in either the attribute or the
/// `dataset.testid` script form, deduplicated in first-seen order.
pub(super) fn scan_testids(html: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    testid_matches(html)
        .filter(|(_, id)| seen.insert(*id))
        .map(|(_, id)| id.to_string())
        .collect()
}

/// Up to [`MAX_READY_CANDIDATES`] hooks that occur exactly once in attribute
/// form, in first-seen order. They are only suggestions for a ready selector:
/// the static HTML cannot show what exists once the widget has rendered.
fn ready_candidates(html: &str) -> Vec<String> {
    let mut order: Vec<&str> = Vec::new();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, id) in testid_matches(html).filter(|(attribute, _)| *attribute) {
        let n = counts.entry(id).or_insert(0);
        if *n == 0 {
            order.push(id);
        }
        *n += 1;
    }
    order
        .into_iter()
        .filter(|id| counts.get(id) == Some(&1))
        .take(MAX_READY_CANDIDATES)
        .map(str::to_string)
        .collect()
}

/// True for a character a YAML scalar must not carry raw: control characters
/// (C0 is already escaped by JSON), the Unicode line and paragraph separators,
/// and the non-characters YAML rejects.
fn needs_yaml_escape(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{FEFF}' | '\u{FFFE}' | '\u{FFFF}'
        )
}

/// `s` as a YAML double-quoted scalar: its JSON encoding, with the characters
/// YAML treats specially escaped as `\uXXXX`.
fn yaml_str(s: &str) -> String {
    let json = serde_json::Value::String(s.to_owned()).to_string();
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if needs_yaml_escape(c) {
            let _ = write!(out, "\\u{:04X}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// `s` on one line, safe inside a YAML comment: every line break or other
/// control character becomes a space, so a server string cannot end the comment.
fn single_line(s: &str) -> String {
    s.chars()
        .map(|c| if needs_yaml_escape(c) { ' ' } else { c })
        .collect()
}

/// The selector key that names `tool`'s ready element.
fn ready_key(tool: &str) -> String {
    format!("{tool}_ready")
}

/// The hooks seeded as selectors: the union over every widget, in first-seen
/// order, minus any id that would collide with a `{tool}_ready` key.
fn seeded_testids(widgets: &[LinkedWidget]) -> Vec<&str> {
    let ready: HashSet<String> = widgets.iter().map(|w| ready_key(&w.tool)).collect();
    let mut seen = HashSet::new();
    widgets
        .iter()
        .flat_map(|w| w.testids.iter().map(String::as_str))
        .filter(|id| !ready.contains(*id) && seen.insert(*id))
        .collect()
}

/// How many selectors [`build_visual_scenario`] writes for `widgets`.
fn selector_count(widgets: &[LinkedWidget]) -> usize {
    widgets.len() + seeded_testids(widgets).len().max(1)
}

/// The header comment and the scenario's top-level scalars.
fn push_header(out: &mut String, server: &str) {
    let _ = writeln!(
        out,
        "# Visual scenario skeleton written by `cargo pmcp test generate --visual`."
    );
    let _ = writeln!(
        out,
        "# How to turn prose into steps (operation types, selectors, statuses, exit codes):"
    );
    let _ = writeln!(out, "#   {GUIDE_URL}");
    let _ = writeln!(
        out,
        "# Replace every FILL IN value before running. An unfilled `ready` selector is not"
    );
    let _ = writeln!(
        out,
        "# valid CSS, so its step reports selector_error and the run exits 2."
    );
    let _ = writeln!(
        out,
        "name: {}",
        yaml_str(&format!("Visual scenario for {server}"))
    );
    let _ = writeln!(
        out,
        "description: {}",
        yaml_str(&format!(
            "One ui_open per widget-linked tool of {server}. Add ui_tap, ui_observe_* and \
             model_turn steps from your prose."
        ))
    );
    let _ = writeln!(out, "timeout: 30");
}

/// One `{tool}_ready` placeholder, preceded by its candidate-hook comment.
fn push_ready_selector(out: &mut String, widget: &LinkedWidget) {
    let tool = single_line(&widget.tool);
    if widget.read_error.is_some() {
        let _ = writeln!(
            out,
            "  # Ready element for {tool}: its widget could not be read, so no hooks are known."
        );
    } else if widget.ready_candidates.is_empty() {
        let _ = writeln!(
            out,
            "  # Ready element for {tool}: no hook appears exactly once in its HTML; add one."
        );
    } else {
        let _ = writeln!(
            out,
            "  # Ready element for {tool}: hooks that appear once in its HTML: {}",
            widget.ready_candidates.join(", ")
        );
    }
    let _ = writeln!(
        out,
        "  {}: {}",
        yaml_str(&ready_key(&widget.tool)),
        yaml_str(READY_PLACEHOLDER)
    );
}

/// The `selectors` block: one ready placeholder per widget, then every hook.
fn push_selectors(out: &mut String, widgets: &[LinkedWidget]) {
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "# Each selector must match exactly one element when a step uses it. A hook that"
    );
    let _ = writeln!(
        out,
        "# repeats (one per card, row or item) needs :nth-of-type({{n}}) or a parent scope,"
    );
    let _ = writeln!(out, "# with n supplied by the step's `with: {{ n: 1 }}`.");
    let _ = writeln!(out, "selectors:");
    for widget in widgets {
        push_ready_selector(out, widget);
    }
    let seeded = seeded_testids(widgets);
    if seeded.is_empty() {
        let _ = writeln!(
            out,
            "  # No data-testid hooks were found in the widget HTML. Add data-testid"
        );
        let _ = writeln!(
            out,
            "  # attributes to the elements your steps tap or read, then list them here."
        );
        let _ = writeln!(out, "  \"root\": 'body'");
        return;
    }
    for id in seeded {
        // `id` matched [A-Za-z0-9_-]+, so it is safe inside the single quotes.
        let _ = writeln!(
            out,
            "  {}: '[data-testid=\"{id}\"]'{MANY_NOTE}",
            yaml_str(id)
        );
    }
}

/// `{ "a": "FILL IN", "b": "FILL IN" }` for the tool's required arguments.
fn arguments_flow(required: &[String]) -> String {
    if required.is_empty() {
        return "{}".to_string();
    }
    let pairs: Vec<String> = required
        .iter()
        .map(|name| format!("{}: {}", yaml_str(name), yaml_str(FILL_IN)))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

/// One `ui_open` step, preceded by a read-failure comment when there was one.
fn push_step(out: &mut String, widget: &LinkedWidget) {
    if let Some(error) = &widget.read_error {
        let _ = writeln!(
            out,
            "  # widget read failed: {}; no hooks were seeded for this tool",
            single_line(error)
        );
    }
    let _ = writeln!(
        out,
        "  - name: {}",
        yaml_str(&format!("open {}", widget.tool))
    );
    let _ = writeln!(out, "    intent: {}", yaml_str(INTENT_PLACEHOLDER));
    let _ = writeln!(out, "    operation:");
    let _ = writeln!(out, "      type: ui_open");
    let _ = writeln!(out, "      tool: {}", yaml_str(&widget.tool));
    let _ = writeln!(
        out,
        "      arguments: {}",
        arguments_flow(&widget.required_args)
    );
    let _ = writeln!(out, "      ready: {}", yaml_str(&ready_key(&widget.tool)));
}

/// The skeleton for `widgets`, as YAML text that parses as a `TestScenario`.
pub(super) fn build_visual_scenario(server: &str, widgets: &[LinkedWidget]) -> String {
    let mut out = String::new();
    push_header(&mut out, server);
    push_selectors(&mut out, widgets);
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "# One ui_open per widget-linked tool. Add the steps your prose describes after each."
    );
    let _ = writeln!(out, "steps:");
    for widget in widgets {
        push_step(&mut out, widget);
    }
    out
}

/// Names in a tool's `inputSchema.required`, in order.
fn required_args(tool: &ToolInfo) -> Vec<String> {
    tool.input_schema
        .get("required")
        .and_then(serde_json::Value::as_array)
        .map_or_else(Vec::new, |names| {
            names
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
}

/// Map each failed read back to every tool linked to its URI.
fn read_errors(
    by_uri: &HashMap<String, Vec<String>>,
    reads: &WidgetReads,
) -> HashMap<String, String> {
    let mut errors = HashMap::new();
    for (uri, tools) in by_uri {
        let prefix = format!("[{uri}]");
        let Some(failure) = reads.failures.iter().find(|f| f.name.starts_with(&prefix)) else {
            continue;
        };
        let error = failure
            .error
            .clone()
            .unwrap_or_else(|| "could not read widget body".to_string());
        for tool in tools {
            errors.insert(tool.clone(), error.clone());
        }
    }
    errors
}

/// One [`LinkedWidget`] per `(tool, uri)` pair. A tool whose widget could not
/// be read keeps its entry, with `read_error` set and no hooks.
fn link_widgets(
    tools: &[&ToolInfo],
    deduped: &DedupedWidgetUris,
    reads: &WidgetReads,
) -> Vec<LinkedWidget> {
    let (pairs, by_uri) = deduped;
    let errors = read_errors(by_uri, reads);
    let bodies: HashMap<&str, &str> = reads
        .bodies
        .iter()
        .map(|(tool, _, html)| (tool.as_str(), html.as_str()))
        .collect();
    pairs
        .iter()
        .map(|(tool, uri)| {
            let required = tools
                .iter()
                .find(|t| &t.name == tool)
                .map_or_else(Vec::new, |t| required_args(t));
            let mut widget = LinkedWidget {
                tool: tool.clone(),
                uri: uri.clone(),
                required_args: required,
                ..LinkedWidget::default()
            };
            match bodies.get(tool.as_str()) {
                Some(html) => {
                    widget.testids = scan_testids(html);
                    widget.ready_candidates = ready_candidates(html);
                },
                None => {
                    widget.read_error = Some(errors.get(tool).cloned().unwrap_or_else(|| {
                        format!("resources/read of {uri} returned no HTML body")
                    }));
                },
            }
            widget
        })
        .collect()
}

/// Connect and initialize; fail with each failing check's error.
async fn connect(tester: &mut ServerTester, url: &str) -> Result<()> {
    let report = tester
        .run_quick_test()
        .await
        .context("Failed to run the connectivity check")?;
    if !report.has_failures() {
        return Ok(());
    }
    let errors: Vec<String> = report
        .tests
        .iter()
        .filter(|t| matches!(t.status, TestStatus::Failed))
        .map(|t| format!("{}: {}", t.name, t.error.as_deref().unwrap_or("failed")))
        .collect();
    anyhow::bail!("could not connect to {url}: {}", errors.join("; "))
}

/// List the server's tools and read every linked widget once.
async fn collect_widgets(
    url: &str,
    transport: Option<&str>,
    auth_flags: &AuthFlags,
    verbose: bool,
) -> Result<Vec<LinkedWidget>> {
    let middleware = auth::resolve_auth_middleware(url, &auth_flags.resolve()).await?;
    let mut tester = ServerTester::new(url, CONNECT_TIMEOUT, false, None, transport, middleware)
        .context("Failed to create server tester")?;
    connect(&mut tester, url).await?;
    let tools = tester
        .list_tools()
        .await
        .context("Failed to list tools")?
        .tools;
    let all: Vec<&ToolInfo> = tools.iter().collect();
    let deduped = dedup_widget_uris(&all);
    if deduped.0.is_empty() {
        return Ok(Vec::new());
    }
    let linked: Vec<&ToolInfo> = all
        .into_iter()
        .filter(|t| AppValidator::extract_resource_uri(t).is_some())
        .collect();
    let reads = read_widget_bodies(&mut tester, &linked, verbose).await;
    Ok(link_widgets(&linked, &deduped, &reads))
}

/// `scenarios/{server}/generated.visual.yaml`, or `scenarios/generated.visual.yaml`.
fn default_output(server: Option<&str>) -> PathBuf {
    let dir = server.map_or_else(
        || PathBuf::from("scenarios"),
        |s| PathBuf::from("scenarios").join(s),
    );
    dir.join("generated.visual.yaml")
}

/// Write `yaml` to `path`, creating its parent directory.
fn write_skeleton(path: &Path, yaml: &str) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }
    std::fs::write(path, yaml).with_context(|| format!("Failed to write {}", path.display()))
}

/// Warn on stderr for every widget that could not be read.
fn warn_read_failures(widgets: &[LinkedWidget]) {
    for widget in widgets {
        if let Some(error) = &widget.read_error {
            eprintln!(
                "warning: widget {} for tool {} could not be read: {}",
                widget.uri, widget.tool, error
            );
        }
    }
}

/// `cargo pmcp test generate --visual`: write a visual scenario skeleton.
pub fn execute(
    server_flags: ServerFlags,
    port: u16,
    output: Option<PathBuf>,
    transport: Option<String>,
    auth_flags: &AuthFlags,
    global_flags: &GlobalFlags,
) -> Result<()> {
    let (url, server) = server_flags.resolve_url(port)?;
    let output_path = output.unwrap_or_else(|| default_output(server.as_deref()));
    let widgets = tokio::runtime::Runtime::new()?.block_on(collect_widgets(
        &url,
        transport.as_deref(),
        auth_flags,
        global_flags.verbose,
    ))?;
    if widgets.is_empty() {
        anyhow::bail!("no widget-linked tools found on {url}");
    }
    warn_read_failures(&widgets);
    write_skeleton(&output_path, &build_visual_scenario(&url, &widgets))?;
    if global_flags.should_output() {
        println!(
            "  {} Visual scenario skeleton written to {}",
            "✓".green(),
            output_path.display()
        );
        println!(
            "    {} widget-linked tools, {} selectors",
            widgets.len(),
            selector_count(&widgets)
        );
        println!(
            "  Fill in every FILL IN value, then run: cargo pmcp test run {url} --scenarios {}",
            output_path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcp_tester::scenario::Operation;
    use mcp_tester::TestScenario;
    use proptest::prelude::*;

    /// Write `yaml` to a temp `.yaml` file and parse it with the schema owner.
    /// cargo-pmcp has no YAML crate of its own, by design.
    fn parse(yaml: &str) -> TestScenario {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("skeleton.yaml");
        std::fs::write(&path, yaml).expect("write skeleton");
        let scenario = TestScenario::from_file(&path)
            .unwrap_or_else(|e| panic!("skeleton does not parse: {e:#}\n{yaml}"));
        scenario
            .validate()
            .unwrap_or_else(|e| panic!("skeleton does not validate: {e:#}\n{yaml}"));
        scenario
    }

    /// `(tool, arguments, ready)` of every ui_open step.
    fn opens(scenario: &TestScenario) -> Vec<(String, serde_json::Value, String)> {
        scenario
            .steps
            .iter()
            .filter_map(|s| match &s.operation {
                Operation::UiOpen {
                    tool: Some(tool),
                    widget: None,
                    arguments,
                    ready,
                    ..
                } => Some((tool.clone(), arguments.clone(), ready.clone())),
                Operation::UiOpen { .. } => {
                    panic!("a generated skeleton emits only the tool form of ui_open")
                },
                _ => None,
            })
            .collect()
    }

    fn widget(tool: &str, testids: &[&str]) -> LinkedWidget {
        LinkedWidget {
            tool: tool.to_string(),
            uri: "ui://app/w".to_string(),
            testids: testids.iter().map(|s| (*s).to_string()).collect(),
            ..LinkedWidget::default()
        }
    }

    #[test]
    fn visual_generate_scan_double_and_single_quotes() {
        let html = r#"<div data-testid="root"><p data-testid='status'></p></div>"#;
        assert_eq!(scan_testids(html), vec!["root", "status"]);
    }

    #[test]
    fn visual_generate_scan_dataset_assignment() {
        let html = r#"card.dataset.testid = 'card'; row.dataset.testid="row";
            x.dataset.testid   =   "spaced";"#;
        assert_eq!(scan_testids(html), vec!["card", "row", "spaced"]);
    }

    #[test]
    fn visual_generate_scan_dedupes_in_order() {
        let html = r#"<a data-testid="b"></a><a data-testid="a"></a>
            q('[data-testid="b"]'); el.dataset.testid = 'a'; <i data-testid="c">"#;
        assert_eq!(scan_testids(html), vec!["b", "a", "c"]);
    }

    #[test]
    fn visual_generate_scan_ignores_invalid() {
        let html = r#"<a data-testid=""></a><a data-testid="has space"></a>
            <a data-testid="quote'mix"></a><a data-testid="x.y"></a>
            <a data-testid=unquoted></a><a data-testid="ok_1-2"></a>
            <a data-testid="mismatched'></a>"#;
        assert_eq!(scan_testids(html), vec!["ok_1-2"]);
    }

    #[test]
    fn visual_generate_ready_candidates_once_in_attribute_form() {
        let html = r#"<div data-testid="list"></div><b data-testid="once"></b>
            q('[data-testid="list"]'); el.dataset.testid = 'dyn';"#;
        // `list` appears twice and `dyn` only in script form.
        assert_eq!(ready_candidates(html), vec!["once"]);
        let many: String = (0..9)
            .map(|i| format!(r#"<i data-testid="h{i}"></i>"#))
            .collect();
        assert_eq!(ready_candidates(&many).len(), MAX_READY_CANDIDATES);
    }

    #[test]
    fn visual_generate_hostile_tool_name_round_trips() {
        let tool = "evil\"\n  injected: true\n# ' \u{2028}x\u{85}y";
        let arg = "a\"rg\nsteps: []";
        let mut w = widget(tool, &["root"]);
        w.required_args = vec![arg.to_string()];
        w.ready_candidates = vec!["root".to_string()];
        let yaml = build_visual_scenario("http://h\n  name: pwned", &[w]);
        let scenario = parse(&yaml);
        assert_eq!(scenario.name, "Visual scenario for http://h\n  name: pwned");
        let opened = opens(&scenario);
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].0, tool, "the tool name survives intact");
        assert_eq!(opened[0].2, format!("{tool}_ready"));
        assert_eq!(opened[0].1[arg], serde_json::json!("FILL IN"));
        assert!(scenario.selectors.contains_key(&format!("{tool}_ready")));
        assert_eq!(scenario.steps[0].name, format!("open {tool}"));
    }

    #[test]
    fn visual_generate_read_failure_keeps_step() {
        let mut broken = widget("broken", &[]);
        broken.read_error = Some("boom\nsteps: []\r\n# x\u{2028}y".to_string());
        let ok = widget("fine", &["root"]);
        let yaml = build_visual_scenario("http://s", &[broken, ok]);
        let comment = yaml
            .lines()
            .find(|l| l.contains("# widget read failed:"))
            .expect("read-failure comment");
        assert_eq!(
            comment.trim(),
            "# widget read failed: boom steps: []  # x y; no hooks were seeded for this tool"
        );
        assert!(!yaml.lines().any(|l| l.starts_with("steps: []")));
        let scenario = parse(&yaml);
        let tools: Vec<String> = opens(&scenario).into_iter().map(|o| o.0).collect();
        assert_eq!(
            tools,
            vec!["broken", "fine"],
            "the failed widget keeps its step"
        );
        assert!(scenario.selectors.contains_key("broken_ready"));
    }

    #[test]
    fn visual_generate_selector_comments_and_ready_placeholder() {
        let mut a = widget("show", &["list", "card"]);
        a.ready_candidates = vec!["list".to_string()];
        a.required_args = vec!["id".to_string(), "page".to_string()];
        let b = widget("save", &["card", "toggle"]);
        let yaml = build_visual_scenario("http://s", &[a, b]);

        let seeded: Vec<&str> = yaml
            .lines()
            .filter(|l| l.contains("'[data-testid="))
            .collect();
        assert_eq!(
            seeded.len(),
            3,
            "list, card and toggle, deduplicated\n{yaml}"
        );
        for line in &seeded {
            assert!(line.ends_with(MANY_NOTE), "{line}");
        }
        assert!(yaml.contains("hooks that appear once in its HTML: list"));
        assert!(yaml.contains("Ready element for save: no hook appears exactly once"));

        let scenario = parse(&yaml);
        for (tool, _, ready) in opens(&scenario) {
            assert_eq!(ready, format!("{tool}_ready"));
            assert!(scenario.selectors[&ready].starts_with("FILL IN"));
        }
        // One intent and one ready per ui_open, plus one per required argument.
        assert!(yaml.matches("FILL IN").count() >= 2 * 2 + 2);
        assert_eq!(selector_count(&[widget("x", &[])]), 2);
    }

    #[test]
    fn visual_generate_no_hooks_seeds_root() {
        let yaml = build_visual_scenario("http://s", &[widget("bare", &[])]);
        assert!(yaml.contains("No data-testid hooks were found"));
        let scenario = parse(&yaml);
        assert_eq!(scenario.selectors["root"], "body");
    }

    #[test]
    fn visual_generate_testid_colliding_with_ready_key_is_skipped() {
        let yaml = build_visual_scenario("http://s", &[widget("a", &["a_ready", "b"])]);
        let scenario = parse(&yaml);
        assert!(scenario.selectors["a_ready"].starts_with("FILL IN"));
        assert!(scenario.selectors.contains_key("b"));
    }

    /// One hook occurrence written in form `form` (0..4).
    fn hook(id: &str, form: u8) -> String {
        match form % 4 {
            0 => format!(r#"<div data-testid="{id}"></div>"#),
            1 => format!("<div data-testid='{id}'></div>"),
            2 => format!(r#"el.dataset.testid = "{id}";"#),
            _ => format!("el.dataset.testid='{id}';"),
        }
    }

    proptest! {
        #[test]
        fn visual_generate_prop_scan_both_forms(
            hooks in prop::collection::vec(("[A-Za-z0-9_-]{1,12}", 0u8..4), 0..24)
        ) {
            let html: String = hooks
                .iter()
                .map(|(id, form)| format!("{}\n<p>filler</p>\n", hook(id, *form)))
                .collect();
            let mut expected: Vec<String> = Vec::new();
            for (id, _) in &hooks {
                if !expected.contains(id) {
                    expected.push(id.clone());
                }
            }
            prop_assert_eq!(scan_testids(&html), expected);
        }

        #[test]
        fn visual_generate_prop_scan_ids_unique_and_present(
            pieces in prop::collection::vec(
                prop_oneof![
                    ".{0,40}",
                    ("[A-Za-z0-9_-]{0,6}", 0u8..4).prop_map(|(id, f)| hook(&id, f)),
                ],
                0..16,
            )
        ) {
            let html = pieces.concat();
            let ids = scan_testids(&html);
            let unique: HashSet<&String> = ids.iter().collect();
            prop_assert_eq!(unique.len(), ids.len(), "duplicate id in {:?}", ids);
            for id in &ids {
                prop_assert!(!id.is_empty());
                prop_assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
                prop_assert!(html.contains(id.as_str()));
            }
        }
    }
}
