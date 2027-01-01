# Changelog

All notable changes to the `cargo-pmcp` crate will be documented in this file.

The format is based on [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [0.34.1] - 2026-12-31

### Changed

- `cargo pmcp test glance` reports what is shown only at the sizes a glance
  offers, not at all six.
- A refused token says so: "The server refused the token: it is missing or has
  expired", in place of a bare `401 Unauthorized`.
- The warning for a server checked on 2025-11-25 no longer says a phone needs
  2026-07-28. A phone can read a glance on either version; only the cache
  hints need 2026-07-28.
- Scaffolds ask for `pmcp` 2.29.

## [0.34.0] - 2026-12-31

Check a server's glances: the small summaries the PMCP Glance apps show as
phone widgets.

### Added

- **`cargo pmcp test glance <url>`.** Lists the server's glances, reads each one
  as the signed-in user and checks the list entry, the descriptor, the order of
  the list and the cache hints against the glance contract
  (`docs/glance/contract-v1.md`). For each glance it prints what every widget
  size would show. MCP 2026-07-28 is tried first; a server that does not serve
  it is checked on 2025-11-25 with a warning, because the cache hints exist only
  on 2026-07-28. `--protocol` picks a version, `--strict` turns warnings into
  failures, `--format json` prints the report as JSON.
- `cargo pmcp test check` says when a server offers glances.

## [0.33.1] - 2026-12-24

Corrections to `cargo pmcp test conformance --dual-run`, reported by the pmcp.run
platform team. Requires `mcp-tester` 0.9.3.

### Fixed

- **Long answers were misread.** A `tools/list` above 64 KiB was cut before it
  was parsed, so its fields were reported as absent and the comparison listed
  rows as MISSING that were fine. Answers up to 4 MiB are now read whole. A
  larger one is reported as not read.
- **`--fail-on-era-findings` did not catch a cache that mixes up the protocol
  versions.** It now fails when a 2026-07-28 `tools/list` answer has no
  `resultType`, or a 2025-11-25 one has it. Expect a new failure if something in
  front of your server answers both versions from one cache entry.
- A comparison row that could not be made, for example because the request was
  refused, now says so and gives the reason.

### Added

- **`--format json` carries the comparison.** Under `--dual-run`, when the server
  serves both versions, the JSON document has an `era_comparison` object: both
  suite summaries, the failed 2026-07-28 tests, the counts and every classified
  row. A single run's JSON is unchanged. The text comparison still goes to
  stderr.

## [0.33.0] - 2026-12-23

Check a server under both MCP protocol versions, 2025-11-25 and 2026-07-28.

### Added

- **`cargo pmcp test conformance --dual-run`.** Detects which protocol versions
  the server serves. Against a server that serves both, it runs the suite once
  per version and prints a comparison. Against a server that serves one, it runs
  the suite once and says which. On its own the flag does not change the exit
  code, which still reports the 2025-11-25 run. Streamable HTTP only: another
  `--transport` is refused.
- **`--fail-on-era-findings`**, with `--dual-run`. A failed 2026-07-28 test or an
  unexpected difference between the versions fails the command. Use it in CI for
  a server that must serve both.
- **`cargo pmcp test check` reports the protocol versions served**, for example
  `Protocol versions: MCP 2025-11-25 only`, and shows the builder call that makes
  a server serve both. The line is informational and does not change the result
  of the check. `--format json` output is unchanged.
- A 2026-07-28 run now includes a CORS preflight check for the request headers
  that version adds (`mcp-protocol-version`, `mcp-method`, `mcp-name`). Run it
  against the public host name of a deployed server: a gateway or proxy in front
  of the server is what answers the preflight. A missing header is a warning, or
  a failure with `--strict`.

### Changed

- The help for `test conformance` no longer says it validates 2025-11-25 only,
  and lists the `transport` domain.
- Requires `mcp-tester` 0.9.2.

### Fixed

- **Scaffolded servers refused the 2026-07-28 request headers in a browser.** The
  Lambda and Cloudflare Workers entry points written by `cargo pmcp deploy init`
  answer the CORS preflight themselves, and did not allow `mcp-protocol-version`,
  `mcp-method`, `mcp-name` or `mcp-session-id`. New projects allow them. An
  existing project keeps its generated file: add the headers to its
  `access-control-allow-headers` value by hand.

## [0.32.0] - 2026-12-22

One way to say which environment a command uses, with a separate login for each.

### Changed (breaking)

- **`--target` always means a named target, `--target-type` always means a
  backend.** A type name on `--target` is an error that shows the right flag.
  - `deploy --target pmcp-run` is now `deploy --target-type pmcp-run`, or
    `deploy --target <name>`.
  - `landing deploy --target pmcp-run` is now the default; the flag is
    `--target-type`.
  - `secret --target pmcp` is now `secret --provider pmcp`. In
    `.pmcp/config.toml` the key `target` is now `provider`, and `api_url` in
    `[providers.pmcp]` is refused: the endpoint comes from the selected target.
- **Log in again once per environment.** Logins from earlier versions, in
  `~/.pmcp/credentials.toml`, are not read. The file is left in place.
- A command that needs a target stops when several fit and none is selected,
  instead of using a default. A selected target of the wrong type is an error.
- `PMCP_API_URL` and the `PMCP_RUN_*` overrides apply only when no target is
  selected. With one selected, a different value is refused.
- A target cannot be named after a target type. An existing one is listed but
  cannot be selected until it is renamed.
- `secret` no longer guesses a store when several targets are defined and none
  is selected. Use `--target <name>` or `--provider`.
- A pmcp.run endpoint must use `https`; `http` works for the local machine only.

### Added

- **Several logins at once.** Each pmcp.run deployment keeps its own login and
  discovery cache, so switching from dev to prod needs no new login and
  terminals can use different environments in parallel.
- **Project targets.** `configure add --project` writes `.pmcp/targets.toml`,
  to be committed. When a project has that file, only its targets can be
  selected there.
- `--target` works before and after any subcommand.
- `configure list` and `configure show` tell where a target is defined and
  whether it has a login.

### Fixed

- **`secret` commands use the selected target.** With an empty or expired
  discovery cache they sent the secret to `https://api.pmcp.run` whatever the
  target. Token refresh had the same defect.
- The rollback hint after a failed post-deploy check, and other printed
  follow-up commands, name the environment that was used.
- `secret` does not log or print secret values from requests or responses, and
  pmcp.run requests are not redirected to other hosts.

## [0.31.1] - 2026-12-16

### Changed

- Scaffolded servers depend on `pmcp` 2.26.

## [0.31.0] - 2026-12-14

Visual testing for MCP Apps: a scenario file can now open a real widget in
mcp-preview, tap it in Chrome, and check what it shows and what it sent to the
host. No model is involved. Requires `mcp-tester` 0.9.0 with its `visual`
feature, and `mcp-preview` 0.4.0.

### Added

- **`--oauth-trust-declared-issuer` lets OAuth login work behind an OAuth
  proxy.** The flag is on `cargo pmcp auth login` and on every command that
  uses the shared auth flags (`preview`, `test`, `connect`, `pentest`,
  `loadtest`, ...). It accepts a discovery document whose `issuer` differs
  from the origin it was fetched from. That is the shape of an OAuth proxy,
  such as pmcp.run in front of Amazon Cognito, that serves its endpoints on
  the MCP server's own host but declares the upstream provider's issuer.
  - It relaxes RFC 8414 section 3.3 for that origin only. The authorization,
    token, registration and device endpoints must all still be on it, and the
    declared issuer must be a valid issuer identifier. Otherwise the login is
    refused. All other discovery checks stay strict.
  - It is off by default and can only be set on the command line, never from
    an environment variable. Every sibling OAuth flag also reads a variable,
    but a variable set once in CI or a shell profile would silently weaken the
    OAuth mix-up defence for every login in that environment. Tests check that
    the flag has no environment binding.
  - `auth login` prints an "Issuer check: relaxed" line when the flag is set.
    The credentials are stored under the declared issuer, so cached-token use
    and `auth refresh` need no flag.
  - Requires the `pmcp` release that adds
    `OAuthHelper::with_issuer_mismatch_policy`. This crate's `pmcp`
    requirement must be raised to that release when both are published.
- **`cargo pmcp test run` drives visual scenarios.** A scenario with a UI step
  (`ui_open`, `ui_tap`, `ui_observe_*`, `ui_layout`, `model_turn`, `judge`)
  runs through mcp-preview, booted in-process on `127.0.0.1:0`, and one Chrome
  per run, with a fresh page per scenario. Other scenarios run as before.
  - `--scenarios` accepts a file or a directory. A directory contributes its
    `.yaml` and `.yml` files (so a stray `package.json` or saved report beside
    them is ignored); a file named explicitly is always run, whatever its
    extension.
  - `--format json` prints exactly one scenario report on stdout (every other
    line goes to stderr) and runs every file on the visual path. The
    report's keys are documented in the MCP Apps guide (`Running it`) and are
    stable: the report has `schema_version`, `run_id`, `run_dir`,
    `scenarios`, `totals`, `exit_code` and `warnings`; each scenario has
    `scenario_name` and `step_results`; each step has `step_name`,
    `status`, `assertion_results`, `artifacts` and the rest. A test ties the
    guide's list to the serializer, so a key cannot be renamed or added
    without the guide (G-130-R4-05).
  - `--headed` shows the browser window (headless by default).
  - `--artifacts on-failure|always` controls the per-step evidence (screenshot,
    DOM, bridge log) under `{target-dir}/pmcp-visual/{run-id}/`. The default
    writes it only for failing steps. That run directory is absolute (the
    report's `run_dir`), and each artifact path in the JSON report is relative
    to it and names the file written, also outside a Cargo project or with a
    relative `CARGO_TARGET_DIR` (G-130-R5-03). A `ui_layout` step's
    screenshot is taken at the width the step checked (its own `viewport`),
    and a frame wider than the preview's widget area is captured whole,
    through mcp-tester 0.9.0 (G-130-R4-02).
  - `--unsandboxed-widget` turns off the widget iframe sandbox, for legacy
    widgets that read `window.parent`.
  - `--chrome-no-sandbox` (or `PMCP_CHROME_NO_SANDBOX`) launches Chrome without
    its process sandbox, for CI runners that cannot use it.
  - Visual runs exit `0` when no step failed and at least one step executed
    (real-host-only steps do not count against it), `1` when a step failed or
    was blocked ("fix the app"), and `2` on a selector error, a parse error or
    a runner setup failure ("fix the test"), or when nothing ran (no scenario
    file, or no step executed on preview), because a run that tests nothing
    must not pass.
- **`cargo pmcp test generate --visual`** writes a visual scenario skeleton
  from a running server: one `ui_open` per widget-linked tool, a `selectors`
  block seeded from the widget's `data-testid` hooks, and `FILL IN` wherever
  the answer cannot be inferred. It uses no model.
- **`cargo pmcp preview --unsandboxed-widget`**, the same escape hatch as in
  `test run`. It prints a warning that a widget passing unsandboxed can still
  fail on a real host.
- **`cargo pmcp app new`** emits a widget with `data-testid` test hooks and an
  `AGENTS.md` that points at the MCP Apps guide's "Visual testing" section.
- The **`visual_shortlist` example** (`cargo run -p cargo-pmcp --example
  visual_shortlist`) runs the shortlist fixture's visual scenario in-process.
  With `--serve` it stands the fixture up for `cargo pmcp test run`.
- **`cargo pmcp test run --widgets-dir <dir>`** serves `ui://app/{name}`
  widgets from `{dir}/{name}.html`, as `cargo pmcp preview --widgets-dir`
  does.
- **`cargo pmcp test run` without a server.** With no URL and no `--server`,
  a run goes server-less when `--widgets-dir` is given or a scenario has a UI
  step and needs no server (its UI steps open widgets with synthetic results;
  see mcp-tester 0.9.0's widget form of `ui_open`). A scenario of only `wait`
  and `set_variable` steps is not server-less: with no URL it keeps the error
  below (G-130-R5-05). The banner reads `Target: no MCP server
  (server-less run)` and no MCP server is contacted. A scenario that would
  need one is refused before it runs, with exit `2`: a step that calls a tool
  (`scenario ... needs an MCP server: step ... is a ...; pass the server
  URL`), or a `ui://` widget when `--widgets-dir` is absent. Without a
  server-less scenario or `--widgets-dir`, a run with no URL fails as before
  (`Either a URL or --server must be specified`, exit `1`).
- **`cargo pmcp test run --strict`** turns `ui_layout` findings into failures:
  the step fails, the steps after it are blocked, and the run exits `1`.
  Without it each finding is printed as a warning and does not change the
  exit. A run with no `ui_layout` step is unchanged. Failing layout steps get
  their evidence through the existing `--artifacts` policy.
- **`cargo pmcp preview --width <px>` and `--dir ltr|rtl`.** `--width` sets
  the widget frame width in CSS pixels (100 to 4096; out of range is refused
  by the argument parser), which the widget sees as its window width and as
  `containerDimensions.width`. `--dir` sets the widget document's direction;
  an RTL `--locale` (he, ar, fa, ur) implies `rtl` unless `--dir` is given.
  The page's width presets (320, 390, 700) are provisional: real host widths
  are unmeasured. With neither flag, the startup header and `/api/config` are
  unchanged.
- **`cargo pmcp preview --scenarios <file>`** lists each server-less
  `ui_open` step of the files (by step name) in the page's synthetic-result
  selector; Deliver renders the chosen one the way `cargo pmcp test run`
  does. Other steps are ignored. `--scenarios` takes one file per flag; repeat
  the flag for more files (`--scenarios a.yaml --scenarios b.yaml`). The URL
  may come before or after it: `cargo pmcp preview --scenarios a.yaml <url>`
  previews against `<url>` (G-130-R5-06). A file with no server-less
  `ui_open` step, a missing file, or a `ui://` widget without `--widgets-dir`
  or a URL stops the preview before it starts, naming the cause.
- **The server URL of `cargo pmcp preview` is optional with `--widgets-dir`
  or `--scenarios`.** The preview then starts with no MCP server: the header
  reads `MCP Server: none (widgets and synthetic results only)`, no
  authentication or OAuth discovery runs (auth flags print a warning that
  they are ignored), and the page shows the disk widgets and synthetic
  results. A bare `cargo pmcp preview` still fails with the same error and
  exit `2`.
- **Shipped fixtures** under `examples/fixtures/visual/`:
  `episode-states.visual.yaml`, the Podcast Coach widget harness's eleven
  states (long title, long show name, long matched list, markup in text, no
  artwork, dead image URL, RTL title, empty, malformed, failed, loading) as
  synthetic results against `widgets/episode.html`, which pass 22 of 22 steps
  with no server; and the layout pair `layout-broken.visual.yaml` /
  `layout-fixed.visual.yaml` (`widgets/card-broken.html`,
  `widgets/card-fixed.html`). With `--strict` the broken card fails at 320 px
  with an `interactive_visible` finding on its Save button (exit `1`) and the
  fixed card passes (exit `0`).
- The **`visual_layout` example** (`cargo run -p cargo-pmcp --example
  visual_layout`) runs the layout pair in strict mode through the same runner
  and prints each summary, its findings, `broken: exit 1` and `fixed: exit 0`.
- `make visual-scenarios` (the CI `visual-scenarios` job) now runs four legs
  and asserts each one's counts: the shortlist fixture with its server (11
  passed, 4 real-host-only, exit `0`), the episode states with no server (22
  passed, exit `0`), the fixed card with `--strict` (4 passed, exit `0`) and
  the broken card with `--strict` (1 failed, 1 passed, 2 blocked, exit `1`,
  with the `interactive_visible` finding on the Save button).

### Changed

- **`cargo pmcp preview` loads widgets sandboxed by default**, through
  mcp-preview 0.4.0 (`sandbox="allow-scripts"`, as real hosts do). A widget
  that reaches into `window.parent` now fails there; `--unsandboxed-widget`
  restores the old behaviour.
- **`cargo pmcp test upload` skips visual scenarios.** The pmcp.run runner has
  no browser, so each visual file is listed as skipped with its reason, and
  the command fails if nothing is left to upload.
- **`cargo pmcp test run` exits `2` when it finds no scenario to run** (a
  missing `--scenarios` path or an empty directory), on every route, with
  and without `--format json`. Before, it printed "All tests passed!" and
  exited `0`.
- **An explicitly named `.json` scenario is now run.** Before, the legacy route
  silently skipped it and reported success.
- **A failing legacy step with `continue_on_failure` no longer makes a
  `--format json` or mixed-directory run exit `1`.** The report counts it in
  `totals.tolerated`, the pretty summary prints `N failing steps tolerated
  (continue_on_failure)`, and the exit agrees with the scenario's `success`.
- **Legacy scenarios report host-only steps, and a legacy run that ran
  nothing exits `2`.** A step whose `hosts` list excludes `preview` is no
  longer dropped without a word (through mcp-tester 0.9.0): a run with such a
  step prints `N step(s) need a real host and were not run`, with or without
  `--verbose`;
  the per-step `REAL HOST ONLY` label and the `Real host only: N` summary line
  stay verbose-only. A legacy run (scenarios without UI steps, without
  `--format json`) in which no scenario ran a main step on preview prints
  `Nothing ran on preview: every main step needs a real host` and exits `2`;
  it never prints "All tests passed!". Before, such a run printed "All tests
  passed!" and exited `0`. A scenario that ran no main step in a run where
  others did is reported (`N scenario(s) ran no main step on preview`) and
  does not change the exit, as on the report route.
- **`cargo pmcp preview` refuses a non-web OAuth endpoint from discovery.** An
  `authorization_endpoint` or `token_endpoint` taken from the MCP server's
  OIDC discovery document is accepted only when it is an `http` or `https`
  URL; anything else is refused with an error naming the field (`refusing
  OAuth authorization_endpoint ... from OIDC discovery: only http and https
  URLs are accepted`). The browser sign-in is then unavailable and the
  CLI-acquired token is used. Before, a server answering discovery with a
  `javascript:` endpoint could run script in the preview's sign-in popup.
  Accepted endpoints are passed through unchanged.

## [0.30.0] - 2026-12-08

Checks what a published ChatGPT plugin needs from each widget. Requires
`mcp-tester` 0.8.1 and `mcp-preview` 0.3.2.

### Added

- **`cargo pmcp test apps --mode chatgpt` checks the widget contents.** For
  every widget a tool links, it reads the widget and fails when the
  `resources/read` contents lack a widget domain (`openai/widgetDomain` or
  `ui.domain`, an `https` origin) or a widget CSP (`openai/widgetCSP` or
  `ui.csp`). It also prints the widget origin ChatGPT derives from the tested
  URL. Run it in CI against the URL registered with ChatGPT.
- **`cargo pmcp preview --mode chatgpt` runs the same checks** in the Protocol
  tab, and **enforces the declared CSP on the widget iframe**: every script,
  style, image, font, fetch or frame from an undeclared origin is blocked, as
  in ChatGPT, and listed as `ChatGPT CSP blocked <directive>` with the list to
  add it to. The policy approximates ChatGPT's sandbox, which OpenAI does not
  publish.
- The preview sets `<html lang>` in the widget document from its locale
  control, as hosts do.

### Changed

- **`test apps --mode chatgpt` can now exit 1 where it exited 0**, for a server
  whose widgets carry neither key on their contents. Hence the minor bump.
- The preview no longer expects the tool-descriptor keys
  (`openai/outputTemplate`, ...) on `resources/read` contents. They belong on
  `tools/list`; the contents get the domain and CSP checks instead.
- `cargo pmcp new --kind workbook-server` scaffolds `pmcp-server-toolkit`
  0.4.2, the release that ships the rusqlite 0.41 move.

## [0.29.1] - 2026-12-08

Ships with `pmcp` 2.24.0.

### Changed

- **Scaffolds pin `pmcp` 2.24.** `templates/workspace.rs` (`PMCP_VERSION_REQ`),
  `templates/workbook_server.rs` (`PMCP_VERSION`), and the `pmcp` line in
  `templates/sql_server.rs` and `templates/openapi_server.rs` move from 2.23 to
  2.24, so new projects can use `with_widget_meta` on typed tools.
- **The `mcp_app` README** explains the widget domain and CSP a published
  ChatGPT plugin needs on its widget's `resources/read` contents.

## [0.29.0] - 2026-10-27

Scaffolded servers no longer handle one request at a time. Requires `pmcp` 2.23.

### Changed

- **The server scaffolds use pmcp 2.23's concurrent constructors.** The
  `sql-server`, `openapi-server` and `workbook-server` templates, the generic
  server template and the `deploy init` Lambda wrapper used to wrap the server
  in `Arc<tokio::sync::Mutex<Server>>` and pass it to
  `StreamableHttpServer::with_config`. That constructor holds the mutex for a
  handler's whole duration, so one long `tools/call` stalled every other
  request, `initialize` included (pmcp field report F-4). They now pass
  `Arc<Server>` to `with_config_concurrent`, and the generated `Cargo.toml`
  requires `pmcp` 2.23. Projects generated earlier keep working; to get the
  fix, make the same two-line change in their `main.rs`.
- **The `pmcp` requirement the scaffolds emit moves to 2.23**
  (`PMCP_VERSION_REQ`, the workbook template's `PMCP_VERSION`, and the SQL and
  OpenAPI templates' `pmcp` lines).

### Security

- **zip 8.1 -> 9**, clearing RUSTSEC-2026-0367/0368/0369 (zip < 9 `extract`
  preserved SUID bits, followed archive symlinks and applied archive
  permissions). cargo-pmcp only writes zips, so it was not exposed, but the
  vulnerable version is no longer in its dependency tree.

### Known gap

- `cargo pmcp app new` still scaffolds against `pmcp` 1.10 and the legacy
  constructor. Moving that template to the 2.x line is a separate change.

## [0.28.1] - 2026-10-04

Fixes from the live re-check of 0.28.0 against real AWS and GCP
(forecast-coach spike 021): an unchanged redeploy is a CloudFormation no-op
again, `deploy destroy` leaves nothing behind, a passing post-deploy
verification says so, and a clean HTTP 404 from the deployed service is a
failed check. `cargo install cargo-pmcp` no longer installs a test helper.

### Fixed

- **The `aws-lambda` zip is deterministic, so an unchanged redeploy is a
  no-op (#405).** Every zip entry carried the build time, so each deploy
  uploaded a zip with a new digest: a new `{server}/bootstrap-<digest>.zip`
  key, a new `CodeSha256`, and a CloudFormation update of the function even
  when nothing changed ("No updates are to be performed" was unreachable).
  Every Lambda zip cargo-pmcp builds (the native engine's custom-Rust and
  built-in-server artifacts, and `deploy/.build/deployment.zip` with bundled
  assets, which `pmcp-run` uploads and `npx cdk deploy` packages from
  `.build`) now goes through one writer: entries sorted by name, the zip
  format's fixed epoch (1980-01-01) as every mtime, permissions fixed to 0755
  for executables (the `bootstrap` keeps its executable bit) and 0644 for the
  rest, recorded as Unix. The same binary gives the same zip bytes, S3 key
  and digest; one changed byte still changes them.
- **`deploy destroy` on `aws-lambda` removes the deploy artifacts it
  uploaded (#406).** The zips stayed in `pmcp-deploy-<account>-<region>`
  after the stack was gone. After the stack deletion succeeds, destroy
  deletes exactly the keys deploy writes for this server —
  `{server}/bootstrap-<hex>.zip`, a direct child of the `{server}/` prefix
  (so server `a` never matches `ab/` or `a-b/`), and nothing else under it.
  The bucket is shared by every server in the account and region and is
  never deleted. If listing or deleting fails, destroy warns and prints the
  exact `aws s3 rm` command, and still succeeds.
- **`deploy destroy` on `aws-lambda` leaves no `/aws/lambda/<function>` log
  group behind (#407).** Both engines' stacks already own the function's log
  group and delete it with the stack (the scaffold's `removalPolicy: DESTROY`;
  the native template's default `Delete`), but CloudFormation deletes it
  before the function (its name refers to the function), and Lambda can
  re-create it from a late log delivery in between — the likely source of the
  empty group the live check found. Destroy now reads which functions the
  stack owns just before deleting it, and once the stack is gone deletes each
  function's
  `/aws/lambda/<function>` group that still exists, except one the stack's
  template retains (`DeletionPolicy: Retain`, which it reports as kept). A
  failure warns with the exact `aws logs delete-log-group` command and never
  fails the destroy. New dependency: `aws-sdk-cloudwatchlogs` (the same SDK
  release as the `aws-sdk-*` crates already used).
- **A passing post-deploy verification prints a summary (#408).** It printed
  nothing, so success could not be told apart from verification not running.
  It now prints one line naming the endpoint and the checks that ran, e.g.
  `✓ Verified https://…/mcp: connectivity, conformance, apps`, and a skipped
  verification says why (`--no-post-deploy-test`, `[post_deploy_tests]
  enabled = false`, or no configured check applies). `--quiet` prints none of
  these; failures print the banner as before.
- **After a rename on the native engine, the unmodified `deploy/lib/stack.ts`
  and `deploy/bin/app.ts` follow the new name (#409).** The engine deploys
  from `.pmcp/deploy.toml` and never read them, so both kept the old name and
  a later fallback to `npx cdk deploy` would have targeted the old stack (and
  the stack guard refused it). After a successful native deploy, an
  unmodified `stack.ts` is regenerated from the config (as the `npx cdk
  deploy` path regenerates it) and an unmodified `app.ts` follows
  `[server] name`. `deploy/.pmcp-scaffold.toml` now records `bin/app.ts`
  beside `lib/stack.ts` (written by `deploy init` and whenever cargo-pmcp
  rewrites it); a 0.28.0 record without it is read as before, and an
  unmodified `app.ts` is adopted into it. Hand-modified files are preserved.
- **A reachable endpoint that answers an HTTP 4xx is a failed check, exit 3
  (#410).** `test apps` reports a failed connectivity check as an
  infrastructure error, so with `mcp_path = "/nope"` a clean 404 exited 2
  under `--on-test-failure fail`. The exit code now follows what the endpoint
  did: an HTTP 4xx (401, 403, 404, 405, …) is a failed check (3); an
  unreachable endpoint (connect, DNS or TLS error), a timeout, or an HTTP 5xx
  is an infrastructure error (2) — which also moves a refused connection or a
  5xx that `test check`/`test conformance` reported as a failed test from 3
  to 2. `warn` still exits 0. `test apps --format=json` now carries the
  connectivity check's own error in its infrastructure-error message. The
  403/404 hints are unchanged.
- **`cargo install cargo-pmcp` no longer installs `mock_test_binary` (#412).**
  The `post_deploy_orchestrator` tests' helper was declared as a `[[bin]]`,
  so every install since 0.13.0 put it into `~/.cargo/bin`. It now requires
  the non-default `test-fixtures` feature, as does the test that execs it;
  `make test-cargo-pmcp-integration` runs that test with the feature and
  requires a nonzero count (it ran in no gate before).

## [0.28.0] - 2026-10-03

The `aws-lambda` deployment's identity follows `[server] name`, and a rename can
no longer silently replace a running deployment. Field report against 0.27.0
(forecast-coach), findings #1-#4 and the adjacent defects found while fixing
them. (0.27.2 was never published; its stack guard ships here.) The same
release makes `.pmcp/deploy.toml` configure the `aws-lambda` function itself:
`[server]` sizing, `[environment]`, `[server] ephemeral_storage_mb` and
`[build]` cargo features (findings #13, #15, #16). Cloud Run deploys build the
declared binary, push to Artifact Registry and verify the MCP endpoint, and
`--on-test-failure warn` exits 0 as documented (#5-#12, #14).

### Fixed

- **`[server] memory_mb` is applied on `aws-lambda`.** The native
  CloudFormation engine pinned the function to 512 MB (and printed a warning
  saying so), and the `stack.ts` scaffold hardcoded 512 MB and a 30 s timeout,
  whatever `deploy.toml` declared. The engine now merges the declared
  `memory_mb`/`timeout_seconds` into the rendered template (the merge the
  `pmcp-run` target already used, now shared), and an unmodified scaffold is
  regenerated with them. A hand-modified `stack.ts` keeps its own literals and
  the preserved-stack warning says so; the old divergence warnings are gone.
- **`[environment]` reaches the `aws-lambda` function.** Both engines fixed
  the function's environment to `RUST_LOG=info`, so runtime configuration
  meant editing `stack.ts` (which then made it hand-modified). Now the native
  engine renders `[environment]` into the function's environment and the
  unmodified scaffold carries it as literals; `RUST_LOG=info` stays as a
  default that `[environment]` overrides. Variables the native engine sets to
  wire the runtime (the Lambda Web Adapter's for a built-in server, the
  Cognito wiring on an OAuth stack) win over a same-named key, with a warning.
  An `[environment]` key that is also a secret name is left out, with a
  warning, so it can never shadow the secret; no secret value is written to a
  template or `stack.ts`. (Delivering resolved `[secrets]` to an `aws-lambda`
  function is unchanged and still needs its own design.)

- **A `[server] name` rename can no longer silently update a different
  `aws-lambda` stack.** `deploy init` wrote the server name into
  `deploy/bin/app.ts` once, as a literal, while the CLI reports, reads outputs
  for and destroys `{[server] name}-stack`. After a rename, `npx cdk deploy`
  (run with no stack argument) deployed whatever stack `app.ts` still
  declared: it updated the OLD stack in place, and with `--regenerate-stack`
  it also replaced the old function. Now:
  - an unmodified `app.ts` follows `[server] name`: on the `npx cdk deploy`
    path, when `app.ts` and `stack.ts` are both still cargo-pmcp's own, the
    deploy rewrites `app.ts` for the current name, so a rename deploys a NEW
    stack;
  - before `cdk deploy`, cargo-pmcp runs `npx cdk list` in `deploy/` with the
    deploy's own environment and refuses unless the app declares
    `{[server] name}-stack` (a hand-edited `app.ts`, or one next to a
    hand-modified `stack.ts` whose `serverName` still names the old function).
    The refusal happens before any CloudFormation change and before
    `--regenerate-stack` rewrites a `stack.ts`; it names the expected and the
    declared stack and how to recover, and a refused deploy restores `app.ts`.
    If `cdk list` fails, the deploy is refused, because the stack cannot be
    verified;
  - `cdk deploy` names the stack explicitly.
- **`deploy destroy` on `aws-lambda` removes what deploy created.** It used to
  run `npx cdk destroy`, which reaches only a stack the CDK app declares and
  exits 0 when none matches (aws-cdk #27179): after a rename it printed
  "destroyed successfully", and `--clean` deleted `deploy/` and
  `.pmcp/deploy.toml`, while the stack kept running. A stack the native
  CloudFormation engine created was not reachable at all once `app.ts`
  disagreed, and destroy ran in the shell's region rather than `[aws] region`.
  Destroy now deletes `{[server] name}-stack` through CloudFormation
  (`DeleteStack` in `[aws] region`, then waits), whichever engine created it,
  with no Node.js. If that stack does not exist it reports "nothing to
  delete", unless `deploy/outputs.json` records another stack that still
  exists: then it refuses, naming both stacks and the recovery, so `--clean`
  cannot remove the files of a running deployment. A `DELETE_FAILED` stack
  fails the command with its recent failure events.
- **`deploy outputs` and the deploy summary read the outputs of
  `{[server] name}-stack` by name.** They took the first stack in
  `deploy/outputs.json` and labelled it with the configured name, so after a
  rename the old stack's URL was shown as the new stack's.
- **Deployment outputs are printed once.** The `aws-lambda` target printed
  them, and then the CLI printed them again.
- **The `npx cdk deploy` fallback no longer builds the Lambda binary a second
  time.** It deploys the binary `cargo pmcp deploy` already built.
- **The native CloudFormation engine recognizes CloudFormation's own error
  messages.** It classified errors with `to_string()`, which for AWS SDK
  errors is only "service error" / "unhandled error (ValidationError)", so a
  first deploy (stack not yet created) failed with "DescribeStacks failed"
  and a no-change redeploy failed with "UpdateStack failed". It now reads the
  service message.
- **`pmcp-run`: the synthesized template of the current stack is uploaded.**
  `cdk synth` leaves templates of earlier stack ids in `deploy/cdk.out`, and
  the first `*.template.json` in directory order was used. It now prefers
  `{[server] name}-stack.template.json`.
- **`google-cloud-run`: the generated Dockerfile builds the server binary by
  name** (findings #5/#6, issue #258). The workspace template built every
  package except those a text search over `cargo metadata` output matched for
  `lambda`; the search also matched dependency names (`lambda_http`) and the
  project's own `*-lambda` package, so cargo stopped with "no packages to
  compile". Both templates then copied whichever executable `find
  target/release` reached last, and `[server] binary` was ignored outside the
  multi-crate isolated layout. Now the workspace template runs
  `cargo build --release -p <package> --bin <binary>`, the single-crate one
  `cargo build --release --bin <binary>`, and both copy
  `target/release/<binary>`. `[workspace]` is detected by parsing
  `Cargo.toml` (a commented-out header no longer counts).
- **`google-cloud-run`: a commented-out absolute path no longer blocks the
  deploy** (finding #9). The absolute-path guard was a substring match over
  the raw manifest: it refused a commented-out `[patch]` line and missed
  `path="/x"`, `[target.<cfg>]` tables and member manifests. It now parses
  the dependency, `[patch]`, `[replace]` and `[workspace.dependencies]` tables
  of the root (or `[layout]` primary) manifest, the workspace members, and
  the crates relative path dependencies point at, and names each offending
  manifest and dependency.
- **`google-cloud-run`: `deploy init` writes `[gcp] region = "us-central1"`
  by default** (finding #10). `--region` defaulted to `AWS_REGION` or
  `us-east-1` for every target, so a new Cloud Run `deploy.toml` got an AWS
  region and the `us-central1` default was unreachable. The AWS targets keep
  `--region`, then `AWS_REGION`, then `us-east-1`.
- **`google-cloud-run`: `.dockerignore` ignores the host's `target/`
  wholesale** (finding #11); a field report's build context carried 899 MB
  of host binaries. It no longer ignores paths `cargo build` reads:
  `tests/` and `benches/` (a declared `[[test]]`/`[[bench]]` whose file is
  missing fails the build), `README.md` and `vendor/`. It now ignores
  `**/node_modules/`.
- **`google-cloud-run`: `deploy init` keeps an existing `Dockerfile`,
  `.dockerignore` and `cloudbuild.yaml`** (finding A1), as its docs said and
  as it already did for `.pmcp/deploy.toml`. It overwrote them. Init now says
  which files it kept; delete one and re-run init to regenerate it.
- **`--on-test-failure warn` exits 0** (finding #14), as its help and docs
  say, on every target. When a post-deploy check reported an infrastructure
  error (an unreachable endpoint, a timeout, a child that could not start) the
  verdict returned exit 2 before the `on_failure` policy was read; a Cloud Run
  deploy whose checks failed therefore exited 2 under `warn`. The failure is
  still printed, with a line saying the deploy continues. `fail` keeps its
  codes: 3 when a check failed, 2 when one hit an infrastructure error.
- **`google-cloud-run`: post-deploy verification and the printed endpoint use
  the MCP endpoint, not the bare service URL** (finding #8). A healthy server
  serving MCP at `/mcp` failed every check. The endpoint is now
  `<service URL><[server] mcp_path>`; see *Changed* for the default.
- **`google-cloud-run`: the server's origin policy is called out** (finding
  #12). `pmcp::axum::router_with_config` with `allowed_origins: None` accepts
  only localhost `Host` headers, so behind the Cloud Run ingress every request
  is a 403. `deploy init` now prints the requirement (bind `0.0.0.0:$PORT`, set
  `allowed_origins: Some(AllowedOrigins::any())` or an explicit list), as the
  `azure-container-apps` init already did, and when a post-deploy check gets a
  403 on a container target the failure banner names the fix (and, on Cloud
  Run, `allow_unauthenticated = false`). A 404 names `[server] mcp_path`. The
  SDK's default is unchanged.

### Changed

- **`deploy init` keeps an existing `.pmcp/deploy.toml`.** On `aws-lambda`,
  `azure-container-apps` and `pmcp-run`, re-running `deploy init` used to
  rewrite the whole file from defaults: `[server] name` went back to the
  package name, and `[environment]`, `[iam]`, `[secrets]`, `[metadata]` and
  sizing were dropped. Now the file is kept byte for byte, comments included.
  Init changes only what is asked for, each as a one-line edit that is
  re-parsed and checked: `--name` renames the server, an explicit
  `--target-type` that differs updates `[target] type`, and a missing `[aws]`
  section is appended on the AWS targets. The kept `[aws] region` wins over
  `--region`/`AWS_REGION`, and init says so. A `deploy.toml` that does not
  parse now stops init instead of being replaced. OAuth flags that would
  change a kept `[auth]` are refused; without flags, a kept Cognito `[auth]`
  drives the scaffold (re-init no longer swaps an OAuth `stack.ts` for the
  plain one).
- **New default server name: the package name with one trailing `-lambda`
  removed** (`forecast-coach-lambda` deploys as `forecast-coach`), on every
  target, for NEW deploy.toml files only. When the project root itself is the
  `<name>-lambda` package, init no longer scaffolds a wrapper package of the
  same name.
- **`google-cloud-run`: `deploy init` chooses the server binary when
  `[server] binary` is unset.** It picks the project's only binary that is
  not a Lambda binary (`bootstrap`, or a name with the word `lambda` in it),
  read with `cargo metadata --no-deps`, and records it as `[server] binary` in
  a new `deploy.toml` (package `x-lambda` with bins `bootstrap` + `serve`
  builds `serve`). With no such binary, or several, init writes the new
  `deploy.toml`, names the candidates, and stops before writing the
  Dockerfile. A declared `[server] binary` must be a binary of the project.
  A kept Dockerfile needs no choice. The multi-crate isolated layout keeps its
  rule (`[server] binary`, else `[server] name`).
- **"Hand-modified `stack.ts`" now means "differs from what cargo-pmcp last
  wrote".** `deploy init` and every deploy that writes `deploy/lib/stack.ts`
  record its SHA-256 in `deploy/.pmcp-scaffold.toml` (commit it with
  `deploy/`). It used to mean "differs from what the current deploy.toml would
  render", so a `[server] name` rename, an `[iam]`/`[metadata]` change, or a
  newer template sent an untouched scaffold to `npx cdk deploy`, which built
  the binary twice and ignored `[server]` sizing. An unmodified scaffold is
  now regenerated on deploy without `--regenerate-stack`; a hand-modified one
  is preserved, as before. Projects initialized earlier are recognized on
  their first deploy (current-config or init-time render, including the name
  in the file's own `serverName` literal) and recorded. The OAuth (Cognito)
  `stack.ts` is never recorded and keeps deploying through `npx cdk deploy`.
- The `npx cdk deploy` path runs one extra `cdk list` synth (a few seconds). A
  hand-written `deploy/bin/app.ts` that declares a stack under a name other
  than `{[server] name}-stack` is refused rather than deployed; that shape was
  already inconsistent with what `deploy outputs` and `deploy destroy` target.
- **The `aws-lambda` `stack.ts` scaffold renders `[server]` sizing and
  `[environment]`.** With the default sizing (512 MB, 30 s, no ephemeral
  storage) and `RUST_LOG=info` it renders byte-for-byte as before, and a
  scaffold written by 0.27.x or earlier 0.28.0 builds is still recognized as
  cargo-pmcp's own (recorded or not), so no project moves to the
  hand-modified path.
- **The deploy renderer path accepts `[build]` and
  `[server] ephemeral_storage_mb`** (cargo-pmcp applies them itself) instead
  of failing to parse `deploy.toml` and silently falling back to
  `npx cdk deploy`. `cargo pmcp package save` still refuses a `deploy.toml`
  whose keys the package's descriptor cannot carry, so nothing is dropped
  from a package silently. The same holds for `[server] mcp_path` and
  `[gcp] repository` (below).
- **`google-cloud-run`: a new `deploy init` pushes images to Artifact
  Registry** (finding #7). The image went to `gcr.io/<project>/<name>`;
  Container Registry stopped taking writes on 2025-03-18, and `gcr.io` pushes
  now need an Artifact Registry `gcr.io` repository, which a new project may
  not have. A new `deploy.toml` records `[gcp] repository = "pmcp"`, and the
  image is `<region>-docker.pkg.dev/<project>/pmcp/<name>:latest`. The deploy
  creates the repository in `[gcp] region` when it is missing ("already
  exists" is success; creating it needs `roles/artifactregistry.admin` once)
  and authenticates docker to `<region>-docker.pkg.dev`. A `deploy.toml`
  without the key keeps the exact `gcr.io` commands, and the deploy prints how
  to move. A new `cloudbuild.yaml` follows the key.
- **`google-cloud-run`: the post-deploy verification probes `<service
  URL>/mcp` by default** (finding #8, the pmcp.run convention). A server that
  serves MCP at the root needs `mcp_path = "/"` under `[server]`; a 404 in the
  failure banner says so. `deploy init` records `mcp_path = "/"` in a new
  `deploy.toml` when the binary is a `cargo pmcp new` server (its package
  depends on `server-common`, whose `run_http` serves at `/`). The other
  targets keep their URL: `aws-lambda`, `azure-container-apps` and
  `cloudflare-workers` append `mcp_path` only when it is set, and `pmcp-run`
  never does (its URL already ends in `/mcp`; a different `mcp_path` there is
  ignored with a note).

### Added

- **`deploy init --name <NAME>`** sets `[server] name` (validated: ASCII
  letters, digits and hyphens, starting with a letter, at most 64
  characters). On an existing deploy.toml it renames the server and keeps
  everything else.
- **Before CREATING a stack, the native CloudFormation engine checks that no
  other live stack owns the Lambda function name.** A rename that an earlier
  cargo-pmcp deployed with `--regenerate-stack` renamed the function inside
  the old stack; creating `{new}-stack` then failed with "already exists" and
  left it in `ROLLBACK_COMPLETE`. The deploy now refuses first, naming the
  owning stack and the two ways out (rename back, or delete the old stack).
  The check is advisory: if `DescribeStackResources` is not allowed, the
  deploy proceeds.
- **`[server] ephemeral_storage_mb`** sets the function's `/tmp` size
  (`EphemeralStorage`, 512-10240 MB) on `aws-lambda` (both engines) and
  `pmcp-run`. A value outside the range fails the deploy before the build
  starts, and fails `cargo pmcp validate deploy`.
- **`[build] features = [...]` / `no_default_features = true`** are passed to
  `cargo lambda build` (`--features=<list>`, `--no-default-features`) on
  `aws-lambda` and `pmcp-run`. Feature names cargo would misread (empty,
  leading `-`, a comma or whitespace) are refused before the build, and a
  misspelled `[build]` key fails to load instead of being ignored.
- **`[server] mcp_path`**: the URL path the server serves MCP at, appended to
  the deployed URL for the post-deploy verification and the printed endpoint
  (`deploy outputs` too; the URL the target reported stays in the
  `service_url` output). It must start with `/` and carry no query, fragment,
  whitespace or control characters; an invalid value fails the deploy before
  the build, and fails `cargo pmcp validate deploy`.
- **`[gcp] repository`**: the Artifact Registry repository Cloud Run images
  go to (lowercase letters, digits and `-`, starting with a letter, at most 63
  characters; checked before anything is built and by `validate deploy`).

## [0.24.3] - 2026-09-18

### Fixed

- **`--oauth-issuer` now takes effect on `auth login`** (issue #368). The flag
  was documented and accepted but inert: the discovery path in `pmcp` tested
  `mcp_server_url` before `issuer`, and `login.rs` always sets the server URL
  (it is a required positional), so an explicit issuer could never change where
  discovery went. The failure message meanwhile advised passing this very flag.
  The functional fix is in `pmcp` 2.20.3; this crate now also prints the issuer
  when it is set explicitly, so an operator can see the override took effect
  rather than having to infer it.

### Changed

- **`PMCP_VERSION` 2.20.0 -> 2.20.3** (`src/templates/workbook_server.rs`), so a
  scaffold pins the `pmcp` shipping at this tag. Caught by its own drift guard
  (`emitted_pmcp_version_matches_workspace_pin`) rather than by review.
  `PMCP_VERSION_REQ` (`src/templates/workspace.rs`) stays `"2.20"` — it is a
  minor-level requirement and `2.20` already admits `2.20.3`.

- **`pmcp` dependency pin 2.19.0 -> 2.20.3** (`Cargo.toml`). This is deliberately
  tighter than the caret rule in the root `CLAUDE.md` requires: `^2.19.0` would
  *permit* the fixed `pmcp` but not *require* it, so a stale lockfile could
  install this version against a `pmcp` whose `--oauth-issuer` is still inert.
  The flag's behaviour depends on the patch, so the requirement names it.

## [0.24.1] - 2026-09-04

### Changed

- **`PMCP_VERSION` 2.19.3 -> 2.20.0** (`src/templates/workbook_server.rs`) and
  **`PMCP_VERSION_REQ` "2.19" -> "2.20"** (`src/templates/workspace.rs`), so a
  scaffold pins the `pmcp` shipping at this tag. Both were caught by their own
  drift guards (`emitted_pmcp_version_matches_workspace_pin`,
  `emitted_pmcp_requirement_matches_workspace_major_minor_line`) rather than by
  review — the guards are the reason a `pmcp` bump cannot silently ship a stale
  scaffold.

  This crate is bumped rather than left alone because it is already published at
  0.24.0: the release workflow skips a version that exists on crates.io, so the
  scaffold change would otherwise never reach users. `cargo-pmcp` publishes well
  after `pmcp` in the release order, so the emitted `pmcp = "2.20"` resolves by
  the time this crate is published.

## [0.24.0] - 2026-08-29

### Added (R1, folded into this unreleased version)

- **`package load`/`pull` render a *"Supplied by the host at deploy time"*
  section.** Slots a config declares as `supplied_by = "platform"` or
  `"runtime"` are excluded from *"Required slots"* — no operator fills them —
  but are still shown, attributed, with their tested value. A slot nobody is
  asked for and nothing displays is invisible, and a reader could not otherwise
  tell "this package needs nothing here" from "this package never said".

- **`package save` carries a declaration's `supplied_by` into the package.** The
  config document is the source of truth for who fills a slot; the CLI does not
  infer it.

### Changed

- `pmcp-package` pin moves `0.3` -> `0.4`, `pmcp-agent` `0.3` -> `0.4`,
  `pmcp-team-servers` `0.2` -> `0.3`, `pmcp-cfn-renderer` `0.2` -> `0.3`. The
  scaffold emitters `PMCP_PACKAGE_VERSION_REQ`, `PMCP_AGENT_VERSION` and
  `TOOLKIT_VERSION` move with them; each has a drift test, and
  `PMCP_AGENT_VERSION`/`TOOLKIT_VERSION` are invisible to the compiler because
  they are emitted into scaffolded projects.

### Added

- **`package save` learns where the binary is.** Three mutually-exclusive inputs
  — `--binary <path>` (embeds the bytes), `--binary-from <path>` (references,
  digest derived from the file) and the existing `--binary-digest sha256:<hex>`
  (references, digest supplied) — defaulting to `deploy/.build/bootstrap`, which
  is where `cargo pmcp deploy` leaves the artifact it uploads. The common case is
  now a bare `cargo pmcp package save`.

  Deriving the digest from bytes removes the class of error where the digest and
  the binary disagree because a human typed one of them. Before this, packing
  meant hand-computing a `shasum` even though `deploy` had just produced the
  exact bytes.

  **Referencing remains the default.** A configuration server should name its
  runtime rather than carry it, and a team package sharing one MCP server across
  N agents would otherwise carry that binary N times. Embedding is opt-in.

  The trade is documented in `--binary`'s long help: an embedded package's digest
  moves on every rebuild, including a byte-identical-source rebuild on a
  different toolchain, while a referenced one's does not.

### Changed

- **`--binary-digest` is no longer required.** Existing invocations are
  unaffected; it is now one of three ways to answer the same question.

## [0.23.1] - 2026-08-28

Ships with `pmcp` 2.19.2 / `pmcp-package` 0.3.1 (tag `v2.19.2`). Scaffold-output
change only — no CLI surface moved, so no consumer pin changes.

### Changed

- **`cargo pmcp new --kind sql-server|openapi-server` now teaches the declared
  config shape.** `pmcp-package` 0.3.1 refuses to pack a config that defers a
  value to the environment without a `[[config_slots]]` entry naming its key, and
  both templates' own advice ("replace with a secrets ref
  `token_secret = \"env:CODE_MODE_SECRET\"`") walked the reader straight into that
  refusal. Both now show the matching `[[config_slots]]` declaration beside it.

  The out-of-box scaffold was never broken: it emits a dev-only *literal*
  `token_secret`, which the gate does not touch. The break was one step later, at
  the documented "productionize your config" move.
- **`PMCP_VERSION` 2.19.1 -> 2.19.2** (`src/templates/workbook_server.rs`), so a
  workbook scaffold pins the `pmcp` shipping at this tag. Caught by its own
  `emitted_pmcp_version_matches_workspace_pin` drift guard rather than by review
  — the guard is the reason a `pmcp` bump cannot silently ship a stale scaffold.

## [0.22.0] - Unreleased

Phase 120 (config-server packaging). Re-pins onto the crates whose versions
moved with it: `pmcp-package` 0.2, `pmcp-agent` 0.3, `pmcp-team-servers` 0.2,
`pmcp-cfn-renderer` 0.2.

### Changed (BREAKING for scaffolds)

- `cargo pmcp agent new` emits `pmcp-agent = "0.3.0"` + `pmcp-package = "0.2"`.
  A scaffold generated by 0.21.0 pins the 0.1-format package types and will not
  compile against the new agent crate — regenerate it. (There are no consumers
  of 0.1.x AI-Packages, so no migration shim is provided by design.)

### Fixed

- `cargo pmcp package inspect` recognizes all nine server layer media types
  when detecting a package kind. Four typed sections — deploy-descriptor,
  Cedar policy set, tool metadata, config slots — were missing, so a manifest
  without an `artifactType` whose only recognizable layers were those sections
  failed with "unknown package kind".

## [0.21.0] - 2026-08-07

Published as part of the `v2.19.0` release train (PR #299) without its own
changelog entry at the time. See `git log v0.20.0..v2.19.0 -- cargo-pmcp/`
for the change set (auth integration, agent/mcp-app templates, deploy).

## [0.20.0] - 2026-07-22

### Added

- **Node/CDK dropped for standard scaffolds** — `cargo pmcp deploy` on the
  `pmcp-run` and `aws-lambda` targets now synthesizes CloudFormation directly
  via the new `pmcp-cfn-renderer` crate (a pure `DeployDescriptor ->
  CloudFormation` renderer) instead of shelling out to `npx cdk synth`,
  whenever `deploy/lib/stack.ts` is byte-identical to the regenerated
  scaffold. The `aws-lambda` target goes further: it also **applies** the
  rendered template directly against `aws-sdk-cloudformation` (create/update,
  poll-to-terminal, `Outputs` → `deploy/outputs.json`), so a plain, HTTP-API,
  or Cognito+DCR/OAuth `aws-lambda` deploy needs **no Node.js, npm, or CDK
  installed at all**. A hand-modified `stack.ts` is detected and always falls
  back to the legacy `cdk synth`/`cdk deploy` path unchanged (see the
  `custom_stack` taint note below) — this is additive, not a breaking
  removal of the CDK path.
- **Zero-tooling built-in-server deploys** — an `aws-lambda` project that
  declares `[metadata].server_type` (`sql-server`/`openapi-server`/
  `workbook-server`) now fetches the matching prebuilt Shape A binary
  (`pmcp-sql-server`/`pmcp-workbook-server`/`pmcp-openapi-server`) from
  GitHub Releases instead of requiring a local Rust build, wraps it in a
  Lambda-deployable zip with a generated `bootstrap` shim, and attaches the
  AWS Lambda Web Adapter layer so the plain HTTP server can run under the
  Lambda Runtime API unmodified. No `cargo lambda` / Rust toolchain required
  for this path.
- **Custom-stack `cdk` fallback with taint** — any project whose
  `deploy/lib/stack.ts` no longer matches the regenerated scaffold
  transparently falls back to the pre-existing `cdk synth`/`cdk deploy`
  path (unchanged behavior) and is tainted (`McpMetadata::custom_stack`) so
  downstream tooling/platform can see that a deploy took the custom path.
  The CLI only warns and records this — it does not enforce any policy
  based on the taint.

### Notes

- See `docs/runbooks/cfn-renderer-switch-gate.md` for the pre-production
  real-deploy gate, the required pmcp.run platform-validator acceptance
  check, and known operational gaps (unbounded stack-poll loop, no
  `ROLLBACK_COMPLETE` auto-recovery, inline `TemplateBody` size headroom,
  the pinned Lambda Web Adapter layer version, and more) before relying on
  this path in production.

## [0.19.0] - 2026-07-20

### Added

- **Remote package-lifecycle verbs** — `cargo pmcp package capture` (plus its
  `import` / `approve` siblings). These are **thin clients** of pmcp.run's
  remote, already-deployed platform API: `capture` submits a team's workflow
  dependency graph as an async job (`submitPackageCapture`) and polls
  `getPackageCaptureStatus` to a terminal status, printing the resulting
  `pmcp-package` manifest digest. All substantive work (graph walk, config-slot
  extraction, OCI pack, ECR push) runs server-side; the CLI never performs the
  walk. Verified end-to-end against the dev platform (deterministic manifest
  digest across re-runs).
- **Package-capture contract seam** — a versioned, platform-owned GraphQL
  contract (`contracts/pmcp-run/capture-v1.graphql`, exported from the live
  platform schema) plus an **offline blocking contract test**
  (`tests/package_capture_contract.rs`, `apollo-compiler` dev-dependency) that
  validates the CLI's two capture operations and their response structs against
  the vendored SDL. A future platform schema change that the CLI hasn't tracked
  fails the SDK build, so the thin client can never silently drift from the
  platform API (the Phase-110 failure class). The online drift check is
  platform-owned (the platform re-exports and PRs the SDL on change).

### Changed

- **`capture_contract` internal introspection tool is now feature-gated** behind
  a non-default `capture-contract-tool` feature, so `cargo install cargo-pmcp`
  no longer installs it onto users' `PATH`. Its pure SDL-extraction logic + unit
  tests moved into the library so they still run under the default test gate.

### Fixed

- **`package capture <TEAM_ID>` help text** no longer claims the id is a UUID.
  The argument is an AgentTeam **slug** id (e.g. `day-trip-planner-team`); the
  corrected `--help` / `long_help` say so.

## [0.17.2] - 2026-07-08

### Changed

- Bumped the `workbook-server` scaffold's hardcoded `PMCP_VERSION` pin from
  `2.13.0` to `2.14.0` to track the workspace-root `pmcp` release (the
  `emitted_pmcp_version_matches_workspace_pin` drift guard enforces this). The
  emitted `Cargo.toml` now declares `pmcp = "2.14.0"`; older-pin scaffolds still
  resolved via caret, so this is a cosmetic sync, not a behavior fix.

## [0.16.0] - 2026-06-08

### Added
- **Azure Container Apps deploy target** — the fifth `cargo pmcp deploy`
  target, alongside pmcp.run, AWS Lambda, Google Cloud Run, and Cloudflare
  Workers. Deploys via `az containerapp up --source` (ACR cloud-build — **no
  local Docker required**, a UX win over the Google Cloud Run target which needs
  a local `docker buildx`). `is_available()` requires only the `az` CLI.
- **Typed `[azure]` deploy.toml section** — `resource_group`, `location`
  (default `eastus`), `environment`, `target_port` (default `8080`), and
  `min_replicas` (default `1`). Backward-compatible: an empty/absent `[azure]`
  section serialises byte-identically to a pre-0.16 deploy.toml (the same
  `#[serde(default, skip_serializing_if = ...)]` pattern as `[iam]`/`[widgets]`).
  Precedence is **ENV (`AZURE_*`) > `[azure]` section > built-in defaults**.
- **`init` scaffolding** — generates the proven Dockerfile
  (`rust:1-slim-bookworm` builder → `debian:bookworm-slim` runtime, non-root,
  `ENV PORT=8080`, no `--locked`), a `.dockerignore`, and a
  `[target] type = "azure-container-apps"` deploy.toml stub.
- **Server-template defaults** — `cargo pmcp new`-scaffolded servers now set
  `allowed_origins: Some(AllowedOrigins::any())` and bind `0.0.0.0:$PORT`
  (honoring `$PORT`, default `8080`), closing the two spike-007 traps (a `None`
  allow-list = localhost-only = `403 Forbidden: Host header not in allowed
  origins` behind any ingress).
- **Lifecycle trait methods wired to `az`** — `destroy` (`group delete
  --no-wait`), `outputs`/`test` (FQDN probe), `logs` (`containerapp logs show
  [--follow] --tail N`), and `rollback` (executes `containerapp ingress traffic
  set --revision-weight`). The deploy long-poll re-checks `provisioningState` on
  `RemoteDisconnected` rather than treating an intermittent poll drop as a hard
  failure.

## [0.15.0] - 2026-05-28

### Added

- **Google Cloud Run deploy target.** Multi-crate Dockerfile generation +
  local `docker buildx` → `gcloud run deploy` flow. `cargo pmcp deploy init`
  now writes a `[gcp]`-shaped `deploy.toml` (region, project_id) for GCR
  targets, and `destroy`/`outputs`/`logs` route through the resolved
  `config.gcp` rather than ambient `gcloud` config.
- **`cargo pmcp new --kind sql-server`** — single-crate scaffold for the
  config-driven SQL toolkit (first built-in server type). Pairs with a
  config-only deploy path that emits a `pmcp-run`-shaped `deploy.toml`.
- **`--target` unification** — accepts either a backend type or a named
  target; unknown values hard-error instead of silently falling back.
- **`find_deploy_root()`** anchors the deploy project root on
  `.pmcp/deploy.toml` (+ `--manifest-path` override), so deploy commands
  resolve the same workspace regardless of the invoking CWD.

### Fixed

- **Scaffold templates now compile against current `pmcp`.** The
  `mcp_app`, `server_common`, and `deploy init` templates emitted a
  `StreamableHttpServerConfig { … }` literal that enumerated only six
  fields — missing `allowed_origins` (and, going forward,
  `server_initiated`) — so freshly scaffolded projects failed to build
  with `error[E0063]`. The templates now close the literal with
  `..Default::default()`, which fills any field the literal does not set
  and stays forward-compatible as new config fields land.

### Changed

- **Version bumped 0.14.0 → 0.15.0.** The published `0.14.0` predates all
  of the above; this bump makes locally-built binaries (e.g. the one
  distributed to the pmcp.run team) self-identify distinctly from the
  crates.io `0.14.0` artifact rather than colliding on the same version
  string.

## [0.14.0] - 2026-05-16

### Changed

- **pmcp dep bumped 2.7.0 → 2.8.0** (pulls in the
  `AuthProvider::on_unauthorized()` hook + transport retry-once-on-401).
- **mcp-tester dep bumped 0.6.0 → 0.7.0** (companion bump for the pmcp
  ripple).
- **MSRV bumped to Rust 1.91** to align with the workspace; CI MSRV gate
  pinned to `dtolnay/rust-toolchain@1.91`.

### Internal

- **`commands::test::apps::execute_pretty`** cog 27 → ≤25 via P1 helper
  extraction per Phase 75 patterns. Functional behavior preserved.
- Minor stylistic cleanups from `clippy::unnecessary_duration_constructor`
  fired by the MSRV bump (Duration::from_secs round-number → from_mins/
  from_hours rewrites). Semantically equivalent.

### Notes

- Bump from 0.13.0 → 0.14.0 is **minor** because the pmcp dep gained a new
  public trait method (`on_unauthorized`) and mcp-tester gained a new public
  module (`post_deploy_report`, since 0.6.0). cargo-pmcp itself does not
  override `on_unauthorized` and continues to use the default no-op.

## [0.13.0] - 2026-05-10

### Security
- **RUSTSEC-2026-0098/0099/0104** — `aws-sdk-secretsmanager` and `aws-config`
  now use `default-features = false` and opt into the modern
  `default-https-client` TLS path. Eliminates the transitive `rustls 0.21` /
  `rustls-webpki 0.101.7` advisories. Only affects builds with
  `--features aws-secrets`.

### Added (Phase 79)
- **Widget pre-build orchestrator (Step 2.5).** `cargo pmcp deploy` now runs an
  ahead-of-deploy widget build hook with 4 CLI flags + a `WidgetsConfig` /
  `WidgetConfig` / `PackageManager` schema.
- **Post-deploy verifier orchestrator.** New post-deploy verifier hook with 4
  CLI flags, consumes the `mcp-tester::post_deploy_report::PostDeployReport`
  machine-readable contract (`schema_version: "1"`).
- **`--format=<pretty|json>` flag** on `cargo pmcp test {check, conformance, apps}`
  (default `pretty`).
- **`PostDeployTestsConfig` + `OnFailure(Fail|Warn)` + `TestRunner` schema types.**
- **`doctor widget-rerun` check.**
- **`--embed-widgets` scaffold** on `cargo pmcp deploy`.
- **`widget_prebuild_demo` example** and **`fuzz_widgets_config` fuzz target**.

### Fixed (carried from 0.12.1 / 0.12.2)
- Widget pre-build no longer hard-crashes on raw-HTML / CDN-import widgets.
- Tooling-only metadata-stub `package.json` (no `scripts` block) is now
  recognised as a raw-HTML widget and skips the Node pipeline.

## [0.12.2] - 2026-05-03

### Fixed
- **Widget pre-build now also recognises raw-HTML / CDN-import widgets that
  ship a tooling-only metadata-stub `package.json`.** Extends the 0.12.1
  raw-HTML guard: previously, a `widgets/` directory with a stub
  `package.json` (name/version/description, no `scripts` block) still
  entered the Node pipeline and bailed at `verify_build_script_exists` with
  `package.json at <path> has no 'build' script`. Now, when `package.json`
  declares no `scripts` block at all AND the operator did not supply an
  explicit `widget.build` argv, the directory is treated as raw-HTML and
  both `npm install` and the build step are skipped (zero subprocesses).
- Reproduction: `Scientific-Calculator-MCP-App/widgets/` containing
  `keypad.html` (CDN import) plus a stub manifest like
  `{ "name": "...", "version": "1.0.0", "private": true }`.

### Notes
- Operator-misconfig contract preserved: a `package.json` with a `scripts`
  block that lacks `build` (e.g. `scripts: { test: "..." }`) STILL bails
  with the verbatim REQ-79-03 message — that case is treated as a forgotten
  build script, not a tooling stub. To opt out, supply explicit
  `widget.build` argv or remove the `scripts` block.
- Explicit `widget.build` argv takes precedence over auto-detection — operator
  opt-in still runs the Node pipeline against any `package.json` shape.
- Malformed `package.json` continues to defer to `verify_build_script_exists`
  for diagnostic-rich bailing rather than silently skipping.

## [0.12.1] - 2026-05-03

### Fixed
- **Widget pre-build no longer hard-crashes on raw-HTML / CDN-import widgets.**
  Fixes the regression where `cargo pmcp deploy` aborted with raw `io::Error`
  ("No such file or directory", `os error 2`) when the auto-detected `widget/`
  or `widgets/` directory contained only `*.html` files importing the SDK from
  a CDN (e.g. `https://esm.sh/@modelcontextprotocol/ext-apps`). The Phase 45
  zero-build MCP Apps archetype is now correctly detected as raw-HTML and the
  Node pipeline (`npm install`, `npm run build`) is skipped entirely.
- **Eliminates the `npm install` parent-walk side effect.** Previously, when
  `package.json` was missing from `widgets/`, the CLI still spawned `npm
  install`; npm walked UP the directory tree, found a `package.json` in a
  parent workspace, and audited 1839 packages — risking writes to
  `node_modules/` or `package-lock.json` outside the project. The fix bails
  before any subprocess is spawned.
- **Defense-in-depth diagnostic** at `verify_build_script_exists`: missing
  `package.json` now produces an actionable error naming the widget directory
  and three remediation paths (add `package.json`, configure `[[widgets]]`
  with a non-Node build, or remove the override). Replaces the unactionable
  raw OS error.

### Notes
- HIGH-C1 invariant preserved: raw-HTML widget directories are still appended
  to `PMCP_WIDGET_DIRS` (colon-list), so the generated `build.rs`
  `cargo:rerun-if-changed` chain still rebuilds the binary on `*.html` edits.
- HIGH-G1 invariant preserved: `discover_local_widget_dirs()` build.rs
  fallback unchanged.
- HIGH-G2 invariant preserved: `ROLLBACK_REJECT_MESSAGE` unchanged.
- Reference reproduction fixed: `~/projects/mcp/Scientific-Calculator-MCP-App`
  (UAT Test 3, severity: major).

## [0.12.0] - 2026-05-03

### Added
- **`cargo pmcp deploy` now pre-builds widgets and post-deploy-verifies the live endpoint** (Phase 79).

#### Build half (closes Failure Modes A + B)
- Auto-detect `widget/` or `widgets/` at workspace root (NOT `ui/` or `app/`).
- Lockfile-driven package-manager runner (bun > pnpm > yarn > npm).
- New `[[widgets]]` section in `.pmcp/deploy.toml` with explicit `embedded_in_crates`.
- `[[widgets]].build` and `.install` are argv arrays (`Vec<String>`) — REVISION 3 (Codex MEDIUM): replaces the pre-revision string form which broke quoting on flags like `--silent`.
- Yarn PnP detection (`.pnp.cjs` / `.pnp.loader.mjs`) skips the `node_modules` install heuristic — REVISION 3 (Codex MEDIUM).
- **`cargo pmcp app new --embed-widgets`** opts into `include_str!` widget embedding; default scaffold uses `WidgetDir` (run-time file serving). REVISION 3 (Codex MEDIUM scaffold target alignment).
- When `--embed-widgets` is set, `cargo pmcp app new` scaffolds a `build.rs` that consumes **`PMCP_WIDGET_DIRS`** (colon-separated list, Unix `PATH` convention) for multi-widget cache invalidation — REVISION 3 (HIGH-C1 supersession of pre-revision single `PMCP_WIDGET_DIR`).
- The generated `build.rs` includes a **local-discovery fallback** (walks `CARGO_MANIFEST_DIR + ../widget|widgets/dist` up to 3 parents) when `PMCP_WIDGET_DIRS` is unset, restoring the `cargo run` direct-invocation dev loop — REVISION 3 (HIGH-G1 supersession).
- `cargo pmcp doctor` warns when an `include_str!` crate lacks the matching `build.rs`. WidgetDir crates do NOT trigger the warning (run-time file serving doesn't have the Cargo cache problem). REVISION 3 (Codex MEDIUM).
- New flags: `--no-widget-build`, `--widgets-only`.

#### Verify half (closes Failure Mode C)
- After Lambda hot-swap, runs warmup-grace → `cargo pmcp test check` → `cargo pmcp test conformance` → `cargo pmcp test apps --mode claude-desktop` (last only when widgets are present) before reporting deploy success.
- **`cargo pmcp test {check, conformance, apps} --format=json`** (NEW) emits a structured `mcp_tester::PostDeployReport` JSON document. The post-deploy verifier consumes this typed report — NO regex parsing of pretty terminal output — REVISION 3 (HIGH-1 supersession; requires mcp-tester 0.6.0).
- New `[post_deploy_tests]` section in `.pmcp/deploy.toml`.
- `on_failure="fail"` (default): CLI exits **3** (broken-but-live, REVISION 3 HIGH-2 — distinct from infra exit 2 and pre-cutover failures); the deployed broken Lambda revision STAYS LIVE.
- `on_failure="warn"`: CLI exits 0 with banner.
- `on_failure="rollback"` is **HARD-REJECTED** at config-validation time AND at clap parse time with an actionable error — REVISION 3 (HIGH-G2 supersession of pre-revision parse-but-warn behavior).
- **GitHub Actions / GitLab `::error::` annotation** auto-emitted to stderr when `CI=true` env detected — REVISION 3 (HIGH-2 supersession; augments the loud banner, doesn't replace it).
- Distinct exit codes: 0 success, 2 infra-error, 3 broken-but-live (REVISION 3 HIGH-2 renumbered from pre-revision 1).
- Auth pass-through: subprocesses **inherit parent env** (Tokio Command default) and resolve via the existing `AuthMethod::None` path which already supports Phase 74 OAuth cache + automatic refresh. NO parent-side `MCP_API_KEY` injection. NO `--api-key` argv (T-79-04 mitigation, REVISION 3 HIGH-C2 supersession of pre-revision `resolve_auth_token` helper).
- New flags: `--no-post-deploy-test`, `--post-deploy-tests=connectivity,conformance,apps`, `--on-test-failure=warn|fail` (rejects `rollback` at clap parse), `--apps-mode=standard|chatgpt|claude-desktop`.

### Changed
- `cargo pmcp deploy --help` now mentions widgets verbatim and points to the verification suite.
- **Bumped `mcp-tester` dependency to 0.6.0** for the new `PostDeployReport` machine-readable contract.

### Security
- T-79-01 — TOML parser DoS mitigated via `fuzz_widgets_config` (now also exercises OnFailure rollback-rejection path per HIGH-G2).
- T-79-02 — `[[widgets]].path` traversal rejected at validation time.
- T-79-04 — Auth tokens routed via subprocess env inheritance, NOT argv flags or parent-side injection.
- T-79-05 — `OnFailure::Rollback` user-expectation gap eliminated via HARD-REJECT at parse time (REVISION 3 HIGH-G2).
- T-79-17 — argv-array build/install closes the pre-revision whitespace-split injection vector.

### Notes
- Pre-existing projects scaffolded before 0.12.0 should run `cargo pmcp doctor` to learn whether they need the new `build.rs`. WidgetDir scaffolds don't need it.
- Multi-widget projects now correctly invalidate ALL widget output dirs via `PMCP_WIDGET_DIRS` colon-list (REVISION 3 HIGH-C1 fixes the pre-revision last-widget-wins bug).
- Direct `cargo run` / `cargo build` (without the deploy wrapper) now correctly invalidates on widget changes via the build.rs local-discovery fallback (REVISION 3 HIGH-G1).

## [0.11.0] - 2026-04-26

### Added
- `cargo pmcp configure {add,use,list,show}` command group for managing named deployment targets (dev / prod / staging / …) — modeled on `aws configure`. Targets are defined in `~/.pmcp/config.toml` (typed-per-variant TOML schema with `pmcp-run`, `aws-lambda`, `google-cloud-run`, `cloudflare-workers` variants). A workspace selects a target via `.pmcp/active-target` (single-line marker file). Resolution precedence: `PMCP_TARGET` env > `--target` flag > `.pmcp/active-target` > none.
- New global `--target <name>` flag on the top-level `Cli` for one-off named-target overrides.
- Header banner emitted to stderr before each AWS API / CDK / upload call: `→ Using target: <name> (<type>)` + fixed-order field block (api_url / aws_profile / region / source). Suppressible with `--quiet` (except the `PMCP_TARGET` override note, which always fires as a safety signal).
- `~/.pmcp/config.toml` parser fuzz target (`pmcp_config_toml_parser`) and property tests for atomic-write round-trip and field-precedence resolution.
- Working example: `cargo run --example multi_target_monorepo -p cargo-pmcp` — demonstrates a monorepo with two sibling servers (one `pmcp-run`, one `aws-lambda`) each carrying their own `.pmcp/active-target`.

### Changed
- **DEPRECATED**: `cargo pmcp deploy --target <type>` (where `<type>` is `aws-lambda`, `cloudflare-workers`, `pmcp-run`, `google-cloud-run`) — renamed to `--target-type <type>`. The old spelling continues to work via `#[arg(alias = "target")]` for one release cycle and will be removed in 0.12.0. The bare `--target <name>` flag now refers to a NAMED target from `~/.pmcp/config.toml`.

### Security
- `configure add` rejects raw-credential patterns (AWS access keys `AKIA[0-9A-Z]{16}`, AWS session keys `ASIA[0-9A-Z]{16}`, GitHub tokens `ghp_*` / `github_pat_*`, Stripe live keys `sk_live_*`, Google API keys `AIza*`) at insertion time with actionable error messages pointing at AWS profile names, env-var references, or Secrets Manager ARNs. `~/.pmcp/config.toml` itself never stores raw secrets — only references.
- Config writes are atomic (`tempfile::NamedTempFile::persist`); on Unix, file mode is `0o600` and parent directory is `0o700`.

## [0.10.0] — 2026-04

### Added
- **Declarative IAM in `.pmcp/deploy.toml`** (Phase 76, closes pmcp-run CR
  `CLI_IAM_CHANGE_REQUEST.md`). New optional `[iam]` section with three
  repeated tables: `[[iam.tables]]`, `[[iam.buckets]]`, `[[iam.statements]]`.
  Sugar keywords `read` / `write` / `readwrite` map to per-CR action lists;
  `[[iam.statements]]` is passthrough after validation. See
  `DEPLOYMENT.md#iam-declarations-iam-section`.
- **Stable `McpRoleArn` CfnOutput.** Both `pmcp-run` and `aws-lambda` stack
  templates now emit `new cdk.CfnOutput(this, 'McpRoleArn', ...)` with
  `exportName: pmcp-${serverName}-McpRoleArn`. Bolt-on CDK stacks can switch
  from `iam.Role.fromRoleName` to `iam.Role.fromRoleArn(Fn.importValue(...))`.
- **`cargo pmcp validate deploy` subcommand.** Pre-flights `.pmcp/deploy.toml`
  and rejects IAM footguns (wildcard Allow on `*:*`, malformed actions, bad
  effects, sugar-keyword typos).
- **`examples/deploy_with_iam.rs`** — runnable walkthrough of parse →
  validate → render, plus a demonstration of the validator rejecting an
  Allow-*-* configuration.
- **`fuzz_iam_config` libfuzzer target** covering `toml::from_str::<DeployConfig>`
  + `cargo_pmcp::deployment::iam::validate` with three corpus seeds (empty,
  cost-coach, wildcard). 10-second smoke run: 170K executions, zero panics.

### Changed
- `cargo pmcp deploy` now runs `iam::validate(&config.iam)` immediately after
  `DeployConfig::load`. Deploys with invalid IAM fail-fast before touching AWS.
- `aws-lambda` stack template now imports `aws-cdk-lib/aws-iam`. Pure addition;
  existing templates unaffected when no `[iam]` section is present.
- Library-visible surface widened: `deployment::config` and `deployment::iam`
  are now `pub` through a narrow `#[path]`-mounted view in `src/lib.rs` so the
  fuzz target and the `deploy_with_iam` example can compile against the real
  public API. The rest of `deployment::*` remains bin-only.

### Fixed
- N/A

### Security
- T-76-02 (wildcard escalation) mitigated by hard-error validation of
  Allow + `*:*` + `*` in any `[[iam.statements]]` entry (blocks
  `cargo pmcp deploy` fail-closed).
- T-76-03 (parser DoS) mitigated by the new `fuzz_iam_config` libfuzzer
  target — continuous coverage of `toml::from_str::<DeployConfig>()` plus
  `iam::validate()` on arbitrary UTF-8 input.
