# Glance conformance cases

The contract is `docs/glance/contract-v1.md`. This folder is its executable form.

- `reference/glance.js`: the reference checker (`validate`, `plan`, `render`).
- `descriptors/`: three real-shaped examples (a queue, a status board, a reading with a forecast).
- `cases.json`: what the reference answers. `plans` holds the expected view of each accepted
  descriptor at each size, `refusals` the reasons for each broken one, `warnings` the texts
  that are cut. Generated; do not edit by hand.
- `generate.js`: writes `cases.json`. `node generate.js --check` fails when it is out of date.

`cargo test --features glance --test glance_conformance` checks the Rust implementation against
`cases.json` and runs the `--check` when `node` is installed. The phone apps copy this folder
and do not edit it.
