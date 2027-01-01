# Changelog

All notable changes to the `mcp-tester` crate will be documented in this file.

The format is based on [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [0.9.5] - 2026-12-31

Needs `pmcp` 2.29.0 or later.

### Added

- `GlanceValidator::sizes` reads the sizes a glance's list entry offers, and
  `GlanceValidator::validate_read_for_sizes` reports what is shown at those
  sizes only. `validate_read` still reports all six.

## [0.9.4] - 2026-12-31

Needs `pmcp` 2.28.0 or later.

### Added

- **`GlanceValidator`**: checks a server's glances against the glance contract.
  It reads results the caller already fetched: `validate_list` (each entry, and
  glances ahead of other resources), `validate_later_page`,
  `validate_list_hints`, `validate_read` (shape, contract, what each widget size
  shows) and `validate_read_hints`.
- `ServerTester::list_resources_page(cursor)` reads one page of
  `resources/list`. `list_resources()` is unchanged and reads the first page.

## [0.9.3] - 2026-12-24

Three corrections to the dual-era run, reported by the pmcp.run platform team
after running it through their proxy.

### Fixed

- **An answer above 64 KiB was cut and then read as if its fields were absent.**
  A raw probe cut the response body at 64 KiB before parsing it. A cut JSON
  document does not parse, so a long `tools/list` had `resultType`, `serverInfo`
  and the cache hints reported as absent, and the comparison listed rows as
  MISSING that were fine. A probe now reads up to 4 MiB and never cuts: a larger
  answer is refused whole and its observations are `unavailable`.
- **A request answered without a result was read as "field absent".** The
  `resultType`, `serverInfo` and cache-hint observations are now `unavailable`
  when `tools/list` is refused, for example for a missing login.
- **A row that could not be compared said the difference "no longer
  reproduces".** It now says the comparison could not be made, and why. The row
  is still counted as MISSING.

### Changed

- **`fold_era_findings` with the gate fails an answer in the shape of the other
  protocol version**: a 2026-07-28 `tools/list` result without `resultType`, or
  a 2025-11-25 one with it. This is what a cache in front of the server produces
  when it keeps one answer for both versions. The comparison cannot catch it,
  because both runs then observe the same value, which is MISSING, and MISSING
  does not fail a run. An answer that could not be read is not judged.

## [0.9.2] - 2026-12-23

### Added

- **`run_dual_conformance`**, with `DualRunOptions` and `DualRunOutcome`: the
  dual-era conformance run as a library call. It detects which eras the endpoint
  serves, runs the suite once per era and returns the report that decides the
  exit code, plus the comparison when both eras are served. `mcp-tester
  conformance --dual-run` and `cargo pmcp test conformance --dual-run` both call
  it. `fold_era_findings` is the step that applies `--fail-on-era-findings`, and
  `era_support_summary` gives a plain-words line for an `EraSupport`.
- **`Transport: OPTIONS /mcp allows the 2026-07-28 request headers`.** A v2
  conformance run sends a CORS preflight asking for `mcp-protocol-version`,
  `mcp-method` and `mcp-name`. An answer that omits one from
  `Access-Control-Allow-Headers` blocks browser clients, and is reported as a
  warning that names the missing headers (a failure with `--strict`). `405` and a
  `*` allow list pass. A v1 run is unchanged. `classify_v2_preflight`
  is the classifier.

### Changed

- `mcp-tester conformance --dual-run` output and exit codes are unchanged; the
  orchestration moved from the binary into the library.

## [0.9.0] - 2026-12-14

Scenario files can now drive a real MCP App widget. A scenario that contains a
UI step (`ui_open`, `ui_tap`, `ui_observe_*`, `ui_layout`, `model_turn` or
`judge`) is a **visual** scenario and runs against mcp-preview in Chrome; every other scenario
is a **legacy** scenario and runs as it did in 0.8.x.

**Legacy scenarios are frozen.** A scenario with no UI step in its setup, steps
or cleanup keeps the 0.8.x semantics in both `execute` and `execute_reported`:
string-only variable substitution, literal assertion values, no dotted-variable
resolution, and `stop_on_failure` / `continue_on_failure` honoured exactly as
before. The new semantics apply only to visual scenarios: typed whole-token
substitution, interpolation of variables into assertion values, dotted
variables (`${first_title.text}`), and the cascade rule, under which a failing
setup or main step (`fail` or `selector_error`) blocks every later setup and main
step, while cleanup still runs. In a visual scenario `stop_on_failure: false`, or
`continue_on_failure: true` on a step, is a validation error, because the
cascade governs there. The only changes a legacy scenario can see are the
fixes under **Fixed**, plus a `real_host_only` record for a step whose `hosts`
list excludes `preview` (and, through `run_scenario`, the `NothingRan` error
when every main step is such a step). A 0.8.x scenario cannot contain such a
step, because `hosts` is new in 0.9.0; see **Changed (breaking)**.

### Changed (breaking)

- `Operation` is `#[non_exhaustive]` and has nine new variants: `UiOpen`,
  `UiTap`, `UiObserveStates`, `UiObserveAttr`, `UiObserveText`,
  `UiObserveBridge`, `UiLayout`, `ModelTurn` and `Judge` (YAML
  `type: ui_open`, `ui_tap`, `ui_observe_states`, `ui_observe_attr`,
  `ui_observe_text`, `ui_observe_bridge`, `ui_layout`, `model_turn`,
  `judge`). A `match` on `Operation` needs a wildcard arm.
- `Operation::UiOpen` has two forms. Its `tool` is now `Option<String>`, and
  it gained `widget`, `result`, `malformed_result` and `loading` for the
  widget form (see **Added**). Code that builds `UiOpen` with a struct literal,
  or matches it binding `tool` as a `String`, must change. A tool-form
  `ui_open` still serializes as exactly `type`, `tool`, `arguments` and
  `ready`.
- `TestStep` gained `intent` and `hosts`; the UI operations carry a `with` map
  of per-step arguments. `TestScenario` gained `selectors` (named selectors)
  and `viewport`, `theme` and `dir` (the host environment, see **Added**).
  Code that builds these with struct literals must add the fields.
- `StepResult` gained `status`, `intent`, `hosts` and `artifacts`, which breaks
  struct literals.
- `ScenarioExecutor` is no longer `Sync`: it can now borrow a browser driver
  (`&mut dyn UiDriver`), which is `Send` but not `Sync`.
- Without a browser driver, a scenario that names any UI operation is refused
  before its first setup step runs, with a message naming the first UI step.
- `execute` does not run a step that only a real host can run (every `judge`
  step, and any setup, main or cleanup step whose `hosts` list excludes
  `preview`); it records it as a `real_host_only` result with no response. Such
  a step never fails or halts the scenario and is not counted in
  `steps_completed`. Under `--verbose` it is labelled `REAL HOST ONLY`, the
  summary adds a `Real host only: N step(s) not run on preview` line, and the
  `mcp-tester` binary reports it as skipped.
- `RunTotals` gained the public field `tolerated` (struct literals must add
  it; it deserializes as `0` when absent). A failing legacy step whose
  `continue_on_failure` let its scenario pass is counted there, not in `fail`,
  so the report's `exit_code` agrees with `ScenarioResult.success`: a
  successful scenario never comes with exit `1`.
- `exit_code` returns `2` when no step executed (`totals.executed == 0`),
  whatever else is set, including a run whose every step is
  `real_host_only`: a run that tests nothing never passes. `real_host_only`
  steps still never change the exit once a step has run.
- `run_scenario` and `run_scenario_with_transport` return an error,
  `NothingRan`, when a scenario passes without running any main step on
  preview (every main step is a `judge` or names `hosts` without `preview`;
  setup and cleanup steps do not count). They print `⚠ Scenario ran nothing:
  every main step needs a real host` instead of "Scenario passed!". Before,
  they printed "Scenario passed!" and returned `Ok`. The error travels inside
  `anyhow::Error`; recover it with `downcast_ref::<NothingRan>()`. A failed
  scenario still returns "Scenario execution failed", and
  `ScenarioExecutor::execute` is unchanged.
- Both functions now print `N step(s) need a real host and were not run`
  whenever a step was not run, with or without detailed output.

### Added

- The `visual` feature (off by default), with the `mcp_tester::visual` module:
  `ChromeUiDriver`, a Chrome DevTools Protocol driver for mcp-preview, built on
  the optional `chromiumoxide`, `futures` and `dirs` dependencies. A default
  build links no browser crate.
- `mcp_tester::visual_core`, available without the feature: the `UiDriver`
  trait, the bridge-log types (`LogEntry`, `BridgeLogSlice`), `StepStatus`,
  selector errors, and `ScenarioRunReport` with `ScenarioRunReport::from_results`.
- `ScenarioExecutor::execute_reported`, which reports every step with a status
  (`pass`, `fail`, `selector_error`, `blocked`, `real_host_only`, ...), plus
  `with_ui_driver`, `with_artifacts` (screenshot, DOM and bridge-log evidence per
  step; each recorded artifact path is relative to the run directory, also
  when the run directory itself is given as a relative path, G-130-R5-03),
  `take_warnings` and `execute_ui_operation`, which returns the new
  `UiOutcome`.
- `mcp_tester::assertions`: the assertion and substitution helpers
  (`evaluate_assertion`, `get_value_at_path`, `evaluate_comparison`,
  `substitute_str`, `substitute_json`, `interpolate_assertion`,
  `SubstitutionMode`), previously private methods of `ScenarioExecutor`, now a
  public module.
- `RunTotals::of_scenario` (one scenario's totals, applying the tolerated
  rule), `RunTotals::merge`, and `visual_core::status_of` (a step's status; a
  result with none, from legacy `execute`, counts by its `success` flag).
- `NothingRan`, at the crate root (`mcp_tester::NothingRan`), with the public
  fields `scenario` (the scenario's name) and `host_only` (how many steps need
  a real host); it implements `Display` and `std::error::Error`. And
  `scenario_executor::runs_no_main_step` (also re-exported as
  `mcp_tester::runs_no_main_step`), true when no main step of a scenario runs
  on preview.
- How the `visual` driver (`ChromeUiDriver`) works with mcp-preview:
  - It learns from mcp-preview's `hostCallsDone()` when a host-run tool
    (`ui_open`, `model_turn`) has finished, so it requires mcp-preview 0.4.0 or
    later; a host page without `hostCallsDone()` is refused with a message
    saying so.
  - A host call that loads no new widget document (a tool with no widget, or
    an error result) leaves the current widget in use. Before, the step failed
    after 10 s and every later UI step failed with it. A `ui_open` of such a
    tool fails at once with a selector error.
  - A host call or `ui_open` that fails before the host reports the run
    finished (an unknown tool name, a run button that stays disabled, a run
    the host never reports finished) also leaves the current widget in use,
    so later and cleanup steps act on it at once and the failed step gets its
    evidence. Before, each later step waited the full 10 s timeout and the
    failed step had none.
  - The `ui_open` `ready` selector is checked only when a widget document
    loads: in `ui_open`, and in a host call that loads a new document. Later
    steps act on the live widget document without re-checking it, so a widget
    that moves to a view without the `ready` element keeps working.
  - Evidence (screenshot, DOM, bridge log, state) is captured whenever a widget
    document exists, including after a failed `ui_open`. A failed screenshot no
    longer discards the DOM, bridge-log and state files; every part that could
    be captured is written, and the failures are recorded in `bridge.json`'s
    `note`.

- **Synthetic tool results (the widget form of `ui_open`).** A `ui_open` that
  names a `widget` instead of a `tool` renders that widget and delivers a
  result without calling any tool, so a widget's states can be tested with no
  MCP server:
  - `widget` is a `ui://` URI, or a path to an `.html` file (no `://`, ending
    in `.html` or `.htm`), resolved against the scenario file's directory.
    A `ui://app/` name must be a plain stem (`[A-Za-z0-9._-]+`, not starting
    with `.`); the rule is checked again after `${var}` substitution.
  - It takes exactly one of `result` (a `SyntheticResult` with
    `structuredContent`, `content`, `_meta` and `isError`; an unknown key is
    a parse error), `malformed_result` (any JSON but `null`, delivered
    verbatim) or `loading: true` (the tool input is delivered, the result is
    withheld). `arguments` is the tool input the widget receives.
  - A `malformed_result` whose `structuredContent` is not an object never
    reaches a widget built on the ext-apps `App` (1.7.5): the library rejects
    it and calls `onerror`, not `ontoolresult`. An object with wrong or
    missing fields does reach `ontoolresult`, so that is the form that tests a
    widget's own handling. mcp-preview's bundled `App` passes both shapes on
    (G-130-R4-03).
  - `is_widget_path`, `synthetic_open` (one widget-form step as a
    `SyntheticOpen`, used by both the executor and `cargo pmcp preview`),
    `TestScenario::synthetic_opens`, `TestScenario::resolve_widget_paths`,
    and `Operation::needs_server`, `TestScenario::needs_server` and
    `TestScenario::server_step`, which tell whether a scenario can run with no
    MCP server and which step needs one.
  - In `visual_core`: `SyntheticOpen` (with `host_spec()`, the spec
    mcp-preview's `automation.renderSynthetic` takes), `WidgetSource` and
    `SyntheticDelivery`.
- **Host environment.** A scenario may set `viewport: { width, height? }`
  (CSS pixels, `MIN_FRAME_PX` to `MAX_FRAME_PX`, 100 to 4096), `theme`
  (`light` or `dark`) and `dir` (`ltr` or `rtl`), with the new `Viewport`,
  `Theme` and `TextDirection` types and `TestScenario::environment()`. The
  fields are rejected on a scenario without UI steps. `execute_reported`
  applies them once, after the host page opens and before the first step; if
  the host cannot apply them the scenario is refused. In Chrome the widget
  frame is that width (`window.innerWidth`), the host context reports
  `containerDimensions`, and the widget document carries `dir`. A scenario
  that sets none of them runs as before. `visual_core::HostEnvironment` is
  what a driver applies.
- **The `ui_layout` step** (`Operation::UiLayout`): read-only layout checks
  inside the live widget frame, over the element its `target` selector name
  resolves to (with `with` filling placeholders) or over the whole document.
  A per-step `viewport` sizes the frame for that step only. Each check is a
  `LayoutCheck`, and every threshold is stated by the step; no check has a
  default:
  - `root_overflow`: the scope is wider than its box (`scrollWidth >
    clientWidth`); the elements that cross its edge outside any scroller are
    listed.
  - `interactive_visible`: an interactive element is cut off by an ancestor
    whose overflow is `hidden` or `clip`, or lies left or right of the frame
    outside a horizontal scroller. A part counts once at least 1 CSS pixel is
    cut off.
  - `tap_targets` with `min_tap_px` (1 to 200, `MIN_TAP_PX_RANGE`): an
    interactive element whose smaller side is below it.
  - `clamp` with `target` and `max_lines` (1 to 100, `MAX_LINES_RANGE`): an
    element of the target taller than that many lines.
  - `accessible_names`: an interactive element with no accessible name. This
    is an approximation of the accessible-name computation (`aria-labelledby`,
    `aria-label`, labels, input values, text, an image's `alt`, `title`,
    `placeholder`), not the full algorithm.

  The observation is `{width, height, count, findings, truncated}`, each
  finding `{check, element, detail, measured, limit}`; at most 50 findings
  are returned and their strings are cleaned of control and bidi characters
  and capped at 120 characters. Findings are run warnings and never fail a
  step, unless the run is strict.

  Findings do not depend on how the widget was delivered: the same document
  and the same result give the same findings, counts and widths whether the
  HTML comes from the MCP server or from `--widgets-dir`, and whether the
  result comes from a tool call or a synthetic `result`. A Chrome test pins
  this (`visual_run_layout_findings_match_server_and_serverless`). A reported
  difference in `tap_targets` findings between a server-backed and a
  server-less run did not reproduce, so no code changed for it, and no exit
  code or text output changed (G-130-R4-04).
- `ScenarioExecutor::with_strict`: a `ui_layout` step with findings fails with
  the assertion `layout findings (--strict)` (`STRICT_LAYOUT_ASSERTION`), and
  the cascade blocks the steps after it. Strict mode changes nothing else.
- `UiDriver::open_synthetic`, `UiDriver::set_environment` and
  `UiDriver::layout`, each with a default body that refuses
  (`NO_SYNTHETIC_RESULTS`, `NO_HOST_ENVIRONMENT`, `NO_LAYOUT_CHECKS`), so an
  existing driver keeps compiling and fails only the step that needs the new
  call. `visual_core::LayoutSpec` carries the resolved checks.
  `ChromeUiDriver` implements all three (a host page without
  `automation.renderSynthetic` or `automation.setEnvironment` is refused as
  needing mcp-preview 0.4.0 or later) and gains `widget_eval`, a read-only
  evaluation in the widget document.

### Fixed

- Numeric array path segments now resolve: `items.0.name` reads the first
  element's `name`, as the bracket form `items[0].name` already did. On an
  object, a key spelled `"0"` still wins.
- A malformed bracket path such as `a[` returns no value instead of panicking.
- The failure printer no longer panics when a long string has a multibyte
  character at byte 100 (for example rendered widget text). It truncates
  after 100 characters on a char boundary and reports the length in
  characters; ASCII output is unchanged.
- The `scenario` subcommand's `--detailed` flag no longer carries a `verbose`
  alias. It collided with the global `-v/--verbose`, and clap's debug
  assertions aborted every debug build of `mcp-tester scenario` on it. The
  global `--verbose` now also turns on detailed scenario output.
- A `ui_layout` step's evidence (screenshot, DOM and bridge log) is captured
  while the step's own `viewport` is applied, and the executor restores the
  scenario's frame afterwards (`restore_step_frame`). The restore also runs
  when the layout check errors or the step times out after its viewport was
  applied, and when the capture fails; tests force the error and the timeout
  (the timeout on both executor routes) and check that the next step
  measures at the scenario's width (G-130-R5-04). So a 320 px step's `widget.png` is 320 px wide (times the
  device pixel ratio); before, the frame was restored first and the
  screenshot showed the scenario's width. The restore's host messages
  (`containerDimensions`) now open the next step's bridge-log slice.
  `execute_ui_operation` still restores the frame before it returns
  (G-130-R4-02).
- `ChromeUiDriver` captures a widget frame wider than mcp-preview's visible
  widget area whole. It applies a temporary Chrome DevTools device-metrics
  override for the capture and clears it on every path. The frame keeps its
  size and the widget sees no resize. Before, the part of the frame past the
  widget area showed the host page (G-130-R4-02).

### The `mcp-tester` binary

- The default binary has no browser driver. `mcp-tester scenario <url> <file>`
  loads the file first and refuses a visual scenario before step 1, before
  OAuth discovery or any connection to the server, naming the first UI step
  and pointing at `cargo pmcp test run`.
- The `TestReport` JSON shape printed by the binary's other commands is
  unchanged.

## [0.8.1] - 2026-12-08

### Added

- **ChatGPT widget-contents check.** In `--mode chatgpt`, `mcp-tester apps`
  (and `cargo pmcp test apps`) now reads every widget a tool links and fails
  when its `resources/read` contents lack a widget domain
  (`openai/widgetDomain` or `ui.domain`, an `https` origin) or a widget CSP
  (`openai/widgetCSP` or `ui.csp`, lists of strings; empty lists pass). A
  published ChatGPT plugin without them called the tool and never drew the
  widget (forecast-coach, 2026-12-08). Failures link GUIDE §7.
- **ChatGPT widget origin.** The same mode prints the origin ChatGPT gives the
  server's widgets, `https://mcp-endpoint-<hash>.web-sandbox.oaiusercontent.com`,
  computed from the exact URL tested.
- New public API in `app_validator`: `AppValidator::validate_widget_contents`,
  `AppValidator::widget_origin_result`, `AppValidator::widget_contents_meta`,
  and the free functions `check_widget_domain`, `check_widget_csp`,
  `is_https_origin` and `chatgpt_widget_origin`.

### Changed

- A server that passed `--mode chatgpt` before can now fail it, when its
  widgets carry neither key on their contents. Other modes are unchanged.

## [0.7.0] - 2026-05-16

### Changed

- **pmcp dep bumped 2.6.0 → 2.8.0** (transitive: pulls in the
  `AuthProvider::on_unauthorized()` hook + transport retry-once-on-401 from
  pmcp 2.8.0, and the RUSTSEC-2026-0098/0099/0104 rustls-webpki fixes from
  pmcp 2.7.0).
- **MSRV bumped to Rust 1.91** to align with the workspace; CI MSRV gate
  pinned to `dtolnay/rust-toolchain@1.91`.

### Internal

- **`app_validator::strip_js_comments`** cog 59 → ~10 via P1 helper extraction
  per Phase 75 patterns: split the 6-state JS parser body into four focused
  per-state helpers (`step_js_outside`, etc.). Functional behavior preserved —
  the 10 existing `strip_js_comments` unit tests still pass.
- Minor stylistic cleanups from `clippy::unnecessary_duration_constructor`
  fired by the MSRV bump (Duration::from_secs round-number → from_mins/
  from_hours rewrites). Semantically equivalent.

### Notes

- Bump from 0.6.0 → 0.7.0 is **minor** because the pmcp dep major-line
  remained on `2.x` but the SDK gained a new public trait method
  (`on_unauthorized`); downstream callers of `mcp-tester` see no API change.

## [0.6.0] - 2026-05-03

### Added
- **`mcp_tester::post_deploy_report::PostDeployReport`** — new machine-readable
  contract for `cargo pmcp test {check, conformance, apps} --format=json` output,
  consumed by the Phase 79 post-deploy verifier (Plan 79-05).
- `PostDeployReport`, `TestCommand`, `TestOutcome`, `FailureDetail` types with
  `Serialize + Deserialize` and `schema_version: "1"` for forward-compatibility.
- New `--format=<pretty|json>` flag on `cargo pmcp test {check, conformance, apps}`
  (default `pretty`, behavior unchanged for human users).

### Changed
- N/A (additive minor bump per CLAUDE.md release rules).

### Notes
- Bump from 0.5.3 → 0.6.0 is **minor** because `post_deploy_report` is a new
  public module — additive surface that does not break any existing consumer.
- `cargo-pmcp 0.12.0` consumes this contract via the typed JSON path; older
  versions of cargo-pmcp continue to work because the `--format` flag defaults
  to `pretty` (the pre-0.6.0 behavior).
