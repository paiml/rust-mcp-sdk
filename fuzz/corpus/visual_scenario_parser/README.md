# Seed corpus: `visual_scenario_parser`

Hand-written seeds for `fuzz/fuzz_targets/visual_scenario_parser.rs` (Phase 130,
plan 10, VIS-22).

## Why seeds matter for this target

The input is a STRUCTURED YAML document. From an empty corpus libFuzzer spends
almost all of its budget inside the YAML tokenizer: a random byte string almost
never parses as a `TestScenario`, so the parts this target exists for (the
`selectors` map and its `{key}` placeholders, the `ui_*` operation tags, the
step `with` maps, `${...}` tokens in intents and arguments, and assertion paths)
are reached only by luck. Each seed below is a valid scenario that the fuzzer can
mutate from the inside, so its mutations land on those parts directly.

Every seed was checked to parse as `mcp_tester::TestScenario` and to pass
`validate()` when it was written.

| Seed | What it reaches |
|------|-----------------|
| `01_w6_w8.yaml` | A byte copy of the canonical W6-W8 fixture (`crates/mcp-tester/tests/fixtures/visual/shortlist-w6-w8.visual.yaml`): every visual operation type, `hosts`, `store_result`, dotted `${first_title.text}` and `${second_card.value}`, numeric path segments (`messages.0.params.name`). |
| `02_minimal_tap.yaml` | The smallest visual scenario: two selectors, one `ui_open`, one `ui_tap` with no `with` (so the target's `{n: 1}` default is used), and a bracketed `items[0].id` path. |
| `03_selector_params.yaml` | Multi-parameter selectors (`{row}`, `{col}`), malformed placeholder shapes (`{{n}}`, `{n{n}}`, `{}`), dotted interpolation through arrays (`${episode.tags.1}`), an unknown variable, a non-ASCII step name longer than the slug limit, a malformed bracket path (`a[`), an index past `usize::MAX`, `array_length` / `numeric` comparisons, a `model_turn` preview script, and a cleanup step. |
| `04_ui_layout.yaml` | The `ui_layout` step (130-27): all five checks with their explicit thresholds (`min_tap_px`, `max_lines`), a `clamp` target that is a selector name, a step `viewport` under a scenario `viewport`, and a step `target` with a `with` map filling a `{n}` placeholder; assertions on `count` and `findings[0].measured`. |
| `05_synthetic_environment.yaml` | The round-3 format fields (130-23, 130-25): a scenario `viewport`, `theme` and `dir`; widget-form `ui_open` steps delivering `result` (with `structuredContent`, `content`, `_meta` and `isError`), `malformed_result` and `loading: true`; a `${s}` token inside a synthetic result; and a path-form `widget` (`widgets/cards.html`). |

## What is tracked

Only this README and the numbered `[0-9][0-9]_*` seeds are tracked (see the
exception block in `fuzz/.gitignore`). Anything else libFuzzer writes into this
directory is a unit it discovered at runtime and stays ignored, so a local
fuzzing session never dirties the working tree.

Keep `01_w6_w8.yaml` in step with the canonical fixture when the fixture changes.
