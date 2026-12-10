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

`--format json` prints one report on stdout. Each step result carries its
`status`, its `intent`, the `response` its assertions saw, the assertion results
and, when evidence was written, its `artifacts`: a screenshot of the widget, its
HTML, the bridge messages for the step and the recorded states. Evidence goes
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
