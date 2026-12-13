#!/usr/bin/env bash
# The W6-W8 visual scenario has three copies, and they must be byte-identical.
#
#   canonical: crates/mcp-tester/tests/fixtures/visual/shortlist-w6-w8.visual.yaml
#   copy:      cargo-pmcp/examples/fixtures/visual/shortlist-w6-w8.visual.yaml
#   copy:      fuzz/corpus/visual_scenario_parser/01_w6_w8.yaml (the fuzz seed)
#
# Why a repository-level script and not a cargo-pmcp test: cargo-pmcp publishes
# its examples and tests, and a test that read a file in a sibling crate would
# break inside the extracted package. This script needs only the repository.
# The visual_shortlist example serves the copy; mcp-tester's own tests run the
# canonical file.
#
# Paths resolve from this script's own location, so it can be run by absolute
# path from any directory. Exit 0: the copies match. Exit 1: a copy is missing,
# empty, or differs.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CANONICAL_REL="crates/mcp-tester/tests/fixtures/visual/shortlist-w6-w8.visual.yaml"
COPY_RELS=(
  "cargo-pmcp/examples/fixtures/visual/shortlist-w6-w8.visual.yaml"
  "fuzz/corpus/visual_scenario_parser/01_w6_w8.yaml"
)
CANONICAL="$ROOT/$CANONICAL_REL"

if [ ! -s "$CANONICAL" ]; then
  echo "check-visual-fixture-sync: missing or empty: $CANONICAL" >&2
  exit 1
fi

for COPY_REL in "${COPY_RELS[@]}"; do
  COPY="$ROOT/$COPY_REL"
  if [ ! -s "$COPY" ]; then
    echo "check-visual-fixture-sync: missing or empty: $COPY" >&2
    exit 1
  fi
  if ! cmp -s "$CANONICAL" "$COPY"; then
    echo "check-visual-fixture-sync: the W6-W8 scenario copies differ:" >&2
    echo "  canonical: $CANONICAL_REL" >&2
    echo "  copy:      $COPY_REL" >&2
    echo "Edit the canonical file, then copy it over the copy:" >&2
    echo "  cp $CANONICAL_REL $COPY_REL" >&2
    exit 1
  fi
done

echo "check-visual-fixture-sync: OK (${#COPY_RELS[@]} copies match $CANONICAL_REL)"
