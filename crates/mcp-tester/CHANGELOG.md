# Changelog

All notable changes to the `mcp-tester` crate will be documented in this file.

The format is based on [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [0.9.0] - Unreleased

Scenario files can now drive a real MCP App widget. A scenario that contains a
UI step (`ui_open`, `ui_tap`, `ui_observe_*`, `model_turn` or `judge`) is a
**visual** scenario and runs against mcp-preview in Chrome; every other scenario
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
cascade governs there. The two fixes under **Fixed** are the only changes a
legacy scenario can see.

### Changed (breaking)

- `Operation` is `#[non_exhaustive]` and has eight new variants: `UiOpen`,
  `UiTap`, `UiObserveStates`, `UiObserveAttr`, `UiObserveText`,
  `UiObserveBridge`, `ModelTurn` and `Judge` (YAML `type: ui_open`, `ui_tap`,
  `ui_observe_states`, `ui_observe_attr`, `ui_observe_text`,
  `ui_observe_bridge`, `model_turn`, `judge`). A `match` on `Operation` needs a
  wildcard arm.
- `TestStep` gained `intent` and `hosts`; the UI operations carry a `with` map
  of per-step arguments. `TestScenario` gained `selectors` (named selectors).
  Code that builds these with struct literals must add the fields.
- `StepResult` gained `status`, `intent`, `hosts` and `artifacts`, which breaks
  struct literals.
- `ScenarioExecutor` is no longer `Sync`: it can now borrow a browser driver
  (`&mut dyn UiDriver`), which is `Send` but not `Sync`.
- Without a browser driver, a scenario that names any UI operation is refused
  before its first setup step runs, with a message naming the first UI step.
- `execute` skips steps that only a real host can run: every `judge` step, and
  any step whose `hosts` list excludes `preview`.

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
  step), `take_warnings` and `execute_ui_operation`, which returns the new
  `UiOutcome`.
- `mcp_tester::assertions`: the assertion and substitution helpers
  (`evaluate_assertion`, `get_value_at_path`, `evaluate_comparison`,
  `substitute_str`, `substitute_json`, `interpolate_assertion`,
  `SubstitutionMode`), previously private methods of `ScenarioExecutor`, now a
  public module.

### Fixed

- Numeric array path segments now resolve: `items.0.name` reads the first
  element's `name`, as the bracket form `items[0].name` already did. On an
  object, a key spelled `"0"` still wins.
- A malformed bracket path such as `a[` returns no value instead of panicking.
- The `scenario` subcommand's `--detailed` flag no longer carries a `verbose`
  alias. It collided with the global `-v/--verbose`, and clap's debug
  assertions aborted every debug build of `mcp-tester scenario` on it. The
  global `--verbose` now also turns on detailed scenario output.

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
