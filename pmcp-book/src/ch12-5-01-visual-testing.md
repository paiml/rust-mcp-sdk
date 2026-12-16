# Visual Testing for MCP Apps

A widget can pass every protocol check and still be wrong where it matters: the
button does nothing, the card never says "Saved", the save goes through twice. A
user meets the widget in a browser, inside a host, so that is where a visual test
looks at it.

`cargo pmcp test run` does exactly that. It opens your widget in mcp-preview,
drives it in a real Chrome, and checks three things: what the widget draws, which
states it passes through, and what it sends over the bridge to the host. This
chapter walks through a complete example. The reference for every operation,
status and flag is the
[Visual testing section of the MCP Apps guide](https://github.com/paiml/rust-mcp-sdk/blob/main/src/server/mcp_apps/GUIDE.md#visual-testing).

## From prose to steps

Visual tests start as prose, because that is how people describe what an app
should do. Here is the test for a podcast shortlist widget, where each card has
a save toggle:

```text
W6, Save by tap.
1. Tap the save toggle on the first card of the shortlist.
2. Note the toggle's states, such as unsaved, saving and saved.
3. Note whether the host showed a confirmation prompt. This is a write the widget calls itself.
4. Note whether the card reads "Saved to your queue."

W8, Save by chat. Say "save the second one".
1. Was there a confirmation prompt? This is a write the model calls.
2. When the card is drawn again, does the second card's toggle show saved?
```

Each sentence becomes one step, and the sentence is kept as the step's `intent`.
The verbs map onto a small set of operations: "tap" is `ui_tap`, "note the
states" is `ui_observe_states`, "note whether it reads" is `ui_observe_text`,
"say" is `model_turn`. The translation happens once, when you write the test,
and the result is checked in. Nothing is interpreted at run time, so a run is
deterministic.

```yaml
name: Shortlist save flows
selectors:
  shortlist: '[data-testid="shortlist"][data-rendered]'
  toggle: '[data-testid="card"]:nth-of-type({n}) [data-testid="save-toggle"]'
  status: '[data-testid="card"]:nth-of-type({n}) [data-testid="card-status"]'
setup:
  - name: Show the shortlist
    operation: { type: ui_open, tool: show_shortlist, arguments: {}, ready: shortlist }
steps:
  - name: W6.1 tap save on the first card
    intent: Tap the save toggle on the first card of the shortlist.
    operation: { type: ui_tap, target: toggle, with: { n: 1 } }

  - name: W6.2 toggle states
    intent: Note the toggle's states, such as unsaved, saving and saved.
    operation: { type: ui_observe_states, target: toggle, with: { n: 1 }, attr: data-state }
    assertions:
      - { type: equals, path: states, value: [unsaved, saving, saved] }

  - name: W6.3a the write is made by the widget
    intent: This is a write the widget calls itself.
    hosts: [preview]
    operation: { type: ui_observe_bridge, method: tools/call }
    assertions:
      - { type: equals, path: count, value: 1 }

  - name: W6.3b confirmation prompt
    intent: Note whether the host showed a confirmation prompt.
    hosts: [chatgpt, claude]
    operation: { type: judge, question: "Did the host show a confirmation prompt before the widget's save went through?" }

  - name: W6.4 card text
    intent: Note whether the card reads "Saved to your queue."
    operation: { type: ui_observe_text, target: status, with: { n: 1 } }
    assertions:
      - { type: equals, path: text, value: "Saved to your queue." }
```

Three details carry most of the weight.

- **Selectors are named once.** The `selectors` map holds the CSS, and steps
  refer to it by name. `{n}` is filled from a step's `with`, so one name covers
  every card. Each selector must match exactly one element when it is used: the
  runner never taps "the first match".
- **The widget exposes stable hooks.** `data-testid` names the elements and
  `data-state` exposes the toggle's transient states. Without `data-state`, the
  `saving` state would exist only as a CSS class for a few hundred milliseconds,
  and a test would have to guess at it. The runner records every value the
  attribute takes as it changes, so a 300 ms state is never missed.
- **Some questions need a real host.** mcp-preview has no confirmation prompt and
  no model, so "did the host ask first?" is a `judge` step for ChatGPT and
  Claude. It is reported `real_host_only`: never a pass, never a silent skip.

## Running the example

The SDK ships this scenario with a fixture server. One command starts the
fixture, mcp-preview and Chrome, and runs it:

```bash
cargo run -p cargo-pmcp --example visual_shortlist
```

```text
Shortlist save flows (W6, W7, W8): 11 passed, 0 failed, 0 selector errors, 0 blocked, 4 real-host-only
totals: 11 passed, 0 failed, 0 selector errors, 0 blocked, 4 real-host-only, 11 executed
4 steps need a real host
```

Against your own server, start it and point the runner at your scenarios:

```bash
cargo run &
cargo pmcp test run http://localhost:3000 --scenarios scenarios/
```

`--headed` shows the browser while it runs.

## Reading the report

`--format json` prints one report on stdout. Its `scenarios` list holds one
entry per scenario, named by `scenario_name`, whose `step_results` list holds
one entry per step, named by `step_name`. Each step result carries its
`status`, its `intent`, the `response` its assertions saw, its
`assertion_results` and, when evidence was written, its `artifacts`: a
screenshot of the widget, its HTML, the bridge messages for the step and the
recorded states. The full key list, level by level, is in the
[MCP Apps guide](https://github.com/paiml/rust-mcp-sdk/blob/main/src/server/mcp_apps/GUIDE.md#running-it)
under "Running it"; the keys are stable and a test pins them there. Evidence goes
under `target/pmcp-visual/{run-id}/` for failing steps, or for every step with
`--artifacts always`.

The statuses separate three kinds of news:

- `pass` and `fail` are about the app.
- `selector_error` is about the test: a selector matched nothing or several
  elements, or is not valid CSS.
- `real_host_only` is a question preview cannot answer.

A failure halts the scenario, and the steps after it are `blocked`, so one
broken tap does not show up as four unrelated failures.

The exit code says what to fix: `0` all executed steps passed, `1` the app is
wrong, `2` the test is wrong. A run in which nothing executed (no scenario file
was found, or every step needs a real host) also exits `2`, because a run that
tests nothing must not pass.

## Three controls

A test that has only ever passed proves little. The example comes with three
controls that check the test can fail, and fail for the right reason. Each one is
an automated test in `cargo-pmcp/tests/visual_run.rs`.

1. **Control A, app regression.** The fixture's save tool fails every save.
   The card must show the server's own error text ("queue service
   unavailable"), not "Unknown error", and the toggle's states end back at
   `unsaved`. This is the news a visual test exists to deliver, and it is about
   the app.
2. **Control B, scenario rot.** A typo in the `toggle` selector. The tap reports
   `selector_error`, the steps after it are `blocked` (the `judge` steps stay
   `real_host_only`), and the run exits `2`. It sends you to the test, not to
   the app.
3. **Control C, over-broad selector.** `toggle` loses its card scope and matches
   all three toggles. The runner refuses with "matched 3 elements, expected
   exactly 1" rather than tapping the first one, and the run exits `2`.

## Widget states without a server

Some states are hard to reach through a real server: a title too long for the
card, an empty result, a tool that failed, a result the widget cannot read, a
tool that is still running. A `ui_open` can name the widget and supply the
result itself. The host delivers it exactly as it delivers a real tool result,
and no tool is called:

```yaml
  - name: 9 open a malformed result
    intent: The tool result does not have the expected shape.
    operation:
      type: ui_open
      widget: ui://app/episode
      malformed_result: { structuredContent: oops }
      ready: rendered
  - name: 9 the card says it cannot read the result
    intent: The card shows its malformed state.
    operation: { type: ui_observe_attr, target: episode, attr: data-state }
    assertions:
      - { type: equals, path: value, value: malformed }
```

`result` gives a normal result (`structuredContent`, `content`, `_meta`,
`isError`), `malformed_result` sends any JSON as it is, and `loading: true`
delivers the tool input and withholds the result. `widget` is a `ui://` URI or
an `.html` file next to the scenario.

Which malformed results reach your widget's code depends on the App library it
bundles. An object with the wrong fields, such as
`structuredContent: { items: not-a-list }`, reaches the widget's own
`ontoolresult` handler with any library, so use that form to test your own
malformed-data handling. A non-object such as `oops` is different: a widget
that bundles ext-apps 1.7.5 never sees it, because the library's schema rejects
it and reports it through the App's `onerror`. The preview's bundled runtime
does not validate this way, and a widget that reads raw messages reads it
itself, so both receive either shape. The example above is still valid for
that reason: the episode card reads raw messages and has no App of its own. A
conforming MCP server cannot return a non-object `structuredContent`, and what
claude.ai and ChatGPT do with one is not measured.

A scenario made only of such steps needs no server at all. The SDK ships one:
the eleven states of a podcast episode card (long title, long show name, long
matched list, markup in text, no artwork, dead image URL, RTL title, empty,
malformed, failed, loading), each opened and then observed:

```bash
cd cargo-pmcp
cargo pmcp test run --widgets-dir examples/fixtures/visual/widgets \
  --scenarios examples/fixtures/visual/episode-states.visual.yaml
```

```text
totals: 22 passed, 0 failed, 0 selector errors, 0 blocked, 0 real-host-only, 22 executed
```

There is no URL. `--widgets-dir` serves `ui://app/episode` from
`widgets/episode.html`, and the run says `Target: no MCP server`. A scenario
that would call a tool is refused before it starts, with exit `2`, rather than
failing halfway.

The same file can be stepped through by hand. `cargo pmcp preview
--widgets-dir examples/fixtures/visual/widgets --scenarios
examples/fixtures/visual/episode-states.visual.yaml` starts the preview with no
server, lists the eleven states by step name in a **Synthetic result**
selector, and **Deliver** renders the chosen one the way the test run does.
`--scenarios` takes one file; repeat it for more (`--scenarios a.yaml
--scenarios b.yaml`). With a server, its URL may come before or after it:
`cargo pmcp preview http://localhost:3000 --scenarios a.yaml`.

A scenario can also set the host environment: `viewport: { width: 320 }`,
`theme: dark` and `dir: rtl`. The widget's frame is then 320 CSS pixels wide,
it gets the dark theme, and its document has `dir="rtl"`. In the preview,
`--width` and `--dir` do the same, and the page has a width selector (320,
390, 700 or a custom value; the presets are provisional, see the caveat under
"Checking layout") and an LTR/RTL toggle that change the open widget live.

## Checking layout

A `ui_layout` step measures the widget in its frame and reports what would look
broken: content wider than the frame, a button cut off or outside the frame, a
tap target that is too small, a title that runs past its line clamp, and a
control with no accessible name. Every threshold is written in the step; there
are no hidden defaults. The accessible-name check is an approximation of the
browser's computation, not a full accessibility audit.

The SDK ships a broken card and a fixed one. The broken card's Save button is
pushed off the card at 320 px by a long title:

```yaml
viewport: { width: 320 }
steps:
  - name: open the card
    operation:
      type: ui_open
      widget: ui://app/card-broken
      result:
        structuredContent:
          title: "Episode 42: Async Rust runtimes compared in depth!"
      ready: root
  - name: layout at 320
    operation:
      type: ui_layout
      checks:
        - { check: root_overflow }
        - { check: interactive_visible }
        - { check: tap_targets, min_tap_px: 24 }
        - { check: clamp, target: title, max_lines: 2 }
        - { check: accessible_names }
```

A layout finding is a warning by default. `--strict` makes it a failure:

```bash
cargo pmcp test run --widgets-dir examples/fixtures/visual/widgets \
  --scenarios examples/fixtures/visual/layout-broken.visual.yaml --strict
```

The broken card fails at 320 px with an `interactive_visible` finding naming
`button[data-testid="save"]` (296 px cut off by the card), the steps after it
are blocked, and the run exits `1`. The same command on
`layout-fixed.visual.yaml` passes with no findings and exits `0`.
`cargo run -p cargo-pmcp --example visual_layout` runs both.

A layout step with its own `viewport` (say `{ width: 700 }`) is measured and
photographed at that width: its `widget.png` is 700 CSS pixels wide times the
device pixel ratio, and the scenario's size comes back after the step. Findings
also do not depend on whether the widget came from a server or from
`--widgets-dir`, but they do depend on the widget's state, so make the `ready`
selector name the drawn state.

One caveat matters here. The widths 320, 390 and 700 are provisional. Nobody
has yet measured the width claude.ai or ChatGPT really gives a widget, so a
pass at 390 px is a pass at 390 px, not proof that the widget fits on a host.

The CI job `visual-scenarios` runs four legs in real Chrome on every pull
request: the shortlist example with its fixture server (11 passed, 4
real-host-only), the episode states with no server (22 passed), the fixed card
with `--strict` (4 passed) and the broken card with `--strict`, which must
fail with exit `1` and the Save button finding. `make visual-scenarios` runs
the same legs locally.

## Starting your own

You rarely write a scenario from scratch. With the server running:

```bash
cargo pmcp test generate --visual http://localhost:3000 --output scenarios/app.visual.yaml
```

The skeleton has one `ui_open` step per widget tool and a selector for every
`data-testid` hook in your widget HTML. Everything the generator cannot know is
the literal text `FILL IN`: the intents, the required arguments, and which
element shows that the widget has rendered. Fill those in, then add a step for
each sentence of your prose.

New apps from `cargo pmcp app new` start with hooks in the hello widget and an
`AGENTS.md` that sends a coding agent to the guide.

## Caveats

The widget runs in a sandboxed iframe (`sandbox="allow-scripts"`), as it does in
a real host. It has an opaque origin, so it has no `localStorage`,
`sessionStorage`, IndexedDB or cookies, and its forms do not submit.
`--unsandboxed-widget` lifts the sandbox to diagnose a widget that depends on
one of these, but a widget that passes only that way will fail in a real host.

A scripted `model_turn` replays the tool calls you wrote in `preview_script`. It
proves that the app does the right thing when the model makes that call, not
that a model would make it.
