#!/usr/bin/env bash
# D-10: run the visual scenarios end to end, the same way locally
# (`make visual-scenarios`) and in CI (the `visual-scenarios` job). Four legs:
#
#   1. W6-W8 (the shortlist fixture, against its MCP server): build cargo-pmcp
#      and the `visual_shortlist` example, start the fixture with
#      `--serve --port 0`, read its FIXTURE_URL line, run
#      `cargo-pmcp test run {url} --scenarios {scenario} --format json` in real
#      Chrome with the report on target/pmcp-visual/ci-report.json, and assert
#      it with jq;
#   2. states (G-130-R3-03): the Podcast Coach episode states, server-less
#      (`--widgets-dir`, synthetic results), report ci-states.json;
#   3. layout_fixed (G-130-R3-04): the fixed card, `--strict`, report
#      ci-layout_fixed.json;
#   4. layout_broken (G-130-R3-04): the broken card, `--strict`, report
#      ci-layout_broken.json. This leg is a NEGATIVE leg: it passes only when
#      the run fails, with exit 1, for the right reason.
#
# Exact counts, not "it passed". The runner exits 2 when nothing ran (plan
# 130-15, D-10), so a run that executed ZERO steps no longer looks green; this
# script still asserts `.totals.executed > 0` on every leg, as defence in depth
# against the vacuity class this repository keeps measuring in its own gates.
# The reports must show:
#   W6-W8:         executed > 0, pass == 11, real_host_only == 4,
#                  exit_code == 0, and the process exited 0;
#   states:        pass == 22, executed == 22, exit_code == 0, process exit 0;
#   layout_fixed:  pass == 4, executed == 4, exit_code == 0, process exit 0;
#   layout_broken: fail == 1, pass == 1, blocked == 2, executed == 2,
#                  exit_code == 1, process exit EXACTLY 1 (2 would be a setup
#                  or selector error, not the layout failure), and the failed
#                  step has an `interactive_visible` finding naming the Save
#                  button (T-130-110).
# The 11/4 split is W6-W8's measured shape (plan 130-08): 11 steps the preview
# host can prove, 4 that only a real host can. The other counts are the
# shipped fixtures' measured shapes (plans 130-24 and 130-28). A change to any
# number is a change to a fixture and must be made here deliberately.
#
# Each leg's process exit status is written to target/pmcp-visual/ci-exit.txt
# BEFORE its assertions, on success and failure alike: `RUN_EXIT=N` (W6-W8) is
# always the FIRST line, then `STATES_EXIT=N`, `LAYOUT_FIXED_EXIT=N` and
# `LAYOUT_BROKEN_EXIT=N`. So a negative control can prove a run failed for the
# right reason (2 is the selector-error code) rather than because a build broke
# or Chrome was missing. A W6-W8 failure stops the script before the other legs,
# as it always has, so its exit line stays the only one.
#
# Environment:
#   PMCP_VISUAL_SCENARIO  the W6-W8 leg's scenario file (default: the W6-W8
#                         fixture copy); it replaces ONLY that leg's scenario,
#                         never the server-less legs' fixtures
#   CARGO                 cargo binary (default: cargo)
#   CARGO_TARGET_DIR      honoured for the build products and the reports
#
# Exit 0: every assertion held. Exit 1: an assertion failed, the fixture did
# not start, or the build failed.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO="${CARGO:-cargo}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
SCENARIO="${PMCP_VISUAL_SCENARIO:-$ROOT/cargo-pmcp/examples/fixtures/visual/shortlist-w6-w8.visual.yaml}"
OUT_DIR="$TARGET_DIR/pmcp-visual"
REPORT="$OUT_DIR/ci-report.json"
EXIT_FILE="$OUT_DIR/ci-exit.txt"

EXPECT_PASS=11
EXPECT_REAL_HOST_ONLY=4
# The server-less legs (plans 130-24 and 130-28).
EXPECT_STATES_PASS=22
EXPECT_LAYOUT_FIXED_PASS=4
EXPECT_LAYOUT_BROKEN_FAIL=1
EXPECT_LAYOUT_BROKEN_PASS=1
EXPECT_LAYOUT_BROKEN_BLOCKED=2
FIXTURES="$ROOT/cargo-pmcp/examples/fixtures/visual"

command -v jq >/dev/null 2>&1 || { echo "FAIL: jq is required to assert the report" >&2; exit 1; }
[ -s "$SCENARIO" ] || { echo "FAIL: scenario file missing or empty: $SCENARIO" >&2; exit 1; }

mkdir -p "$OUT_DIR"
rm -f "$REPORT" "$EXIT_FILE" "$OUT_DIR"/ci-states.json "$OUT_DIR"/ci-layout_fixed.json "$OUT_DIR"/ci-layout_broken.json

echo "ci-visual-scenarios: building cargo-pmcp and the visual_shortlist example"
"$CARGO" build --manifest-path "$ROOT/Cargo.toml" -p cargo-pmcp --bin cargo-pmcp --example visual_shortlist

FIXTURE_BIN="$TARGET_DIR/debug/examples/visual_shortlist"
PMCP_BIN="$TARGET_DIR/debug/cargo-pmcp"
[ -x "$FIXTURE_BIN" ] || { echo "FAIL: fixture binary not built: $FIXTURE_BIN" >&2; exit 1; }
[ -x "$PMCP_BIN" ] || { echo "FAIL: cargo-pmcp binary not built: $PMCP_BIN" >&2; exit 1; }

FIXTURE_LOG="$(mktemp "${TMPDIR:-/tmp}/pmcp-visual-fixture.XXXXXX")"
FIXTURE_PID=""
cleanup() {
    if [ -n "$FIXTURE_PID" ] && kill -0 "$FIXTURE_PID" 2>/dev/null; then
        kill "$FIXTURE_PID" 2>/dev/null || true
        wait "$FIXTURE_PID" 2>/dev/null || true
    fi
    rm -f "$FIXTURE_LOG"
}
trap cleanup EXIT

"$FIXTURE_BIN" --serve --port 0 >"$FIXTURE_LOG" 2>&1 &
FIXTURE_PID=$!

URL=""
for _ in $(seq 1 120); do
    URL="$(sed -n 's/^FIXTURE_URL=//p' "$FIXTURE_LOG" | head -n 1)"
    [ -n "$URL" ] && break
    if ! kill -0 "$FIXTURE_PID" 2>/dev/null; then
        cat "$FIXTURE_LOG" >&2
        echo "FAIL: the fixture exited before printing FIXTURE_URL" >&2
        exit 1
    fi
    sleep 0.5
done
if [ -z "$URL" ]; then
    cat "$FIXTURE_LOG" >&2
    echo "FAIL: no FIXTURE_URL line within 60 seconds" >&2
    exit 1
fi
echo "ci-visual-scenarios: fixture at $URL; scenario $SCENARIO"

set +e
"$PMCP_BIN" test run "$URL" --scenarios "$SCENARIO" --format json >"$REPORT"
RUN_EXIT=$?
set -e
echo "RUN_EXIT=$RUN_EXIT" >"$EXIT_FILE"
echo "ci-visual-scenarios: test run exited $RUN_EXIT (recorded in $EXIT_FILE)"

failures=0
fail() {
    echo "FAIL: $1"
    failures=$((failures + 1))
}

if ! jq -e . "$REPORT" >/dev/null 2>&1; then
    fail "the report is not a JSON document ($REPORT)"
else
    jq -e '.totals.executed > 0' "$REPORT" >/dev/null || fail "totals.executed is not > 0 (a run that executed nothing never passes)"
    jq -e ".totals.pass == $EXPECT_PASS" "$REPORT" >/dev/null || fail "totals.pass is not $EXPECT_PASS"
    jq -e ".totals.real_host_only == $EXPECT_REAL_HOST_ONLY" "$REPORT" >/dev/null || fail "totals.real_host_only is not $EXPECT_REAL_HOST_ONLY"
    jq -e '.exit_code == 0' "$REPORT" >/dev/null || fail "report exit_code is not 0"
fi
[ "$RUN_EXIT" -eq 0 ] || fail "cargo-pmcp test run exited $RUN_EXIT"

if [ "$failures" -ne 0 ]; then
    echo "---- report ($REPORT) ----"
    cat "$REPORT" || true
    echo "---- fixture log ----"
    cat "$FIXTURE_LOG" || true
    echo "ci-visual-scenarios: $failures assertion(s) failed"
    exit 1
fi

echo "ci-visual-scenarios: W6-W8 OK $(jq -c '.totals' "$REPORT")"

# ---- the server-less legs ---------------------------------------------------

# serverless_leg NAME SCENARIO EXPECT_EXIT [--strict]
#
# Run `test run --widgets-dir {fixtures}/widgets --scenarios {fixtures}/SCENARIO
# --format json [--strict]` with no MCP server into $OUT_DIR/ci-NAME.json,
# append `NAME_EXIT=N` (NAME upper-cased) to the exit file BEFORE asserting,
# and assert what every leg must show: a JSON report, executed > 0, the
# report's exit_code and the process exit both EXPECT_EXIT. Sets LEG_REPORT
# for the caller's leg-specific counts.
serverless_leg() {
    local name="$1" scenario="$2" expect_exit="$3" code upper
    shift 3
    LEG_REPORT="$OUT_DIR/ci-$name.json"
    upper="$(printf '%s' "$name" | tr '[:lower:]' '[:upper:]')"
    [ -s "$FIXTURES/$scenario" ] || { fail "$name: scenario file missing or empty: $FIXTURES/$scenario"; return 0; }
    set +e
    "$PMCP_BIN" test run --widgets-dir "$FIXTURES/widgets" --scenarios "$FIXTURES/$scenario" \
        --format json "$@" >"$LEG_REPORT"
    code=$?
    set -e
    echo "${upper}_EXIT=$code" >>"$EXIT_FILE"
    echo "ci-visual-scenarios: $name ($scenario $*) exited $code (recorded in $EXIT_FILE)"
    [ "$code" -eq "$expect_exit" ] || fail "$name: cargo-pmcp test run exited $code, expected exactly $expect_exit"
    if ! jq -e . "$LEG_REPORT" >/dev/null 2>&1; then
        fail "$name: the report is not a JSON document ($LEG_REPORT)"
        return 0
    fi
    leg_assert "$name" '.totals.executed > 0' "totals.executed is not > 0 (a run that executed nothing never passes)"
    leg_assert "$name" ".exit_code == $expect_exit" "report exit_code is not $expect_exit"
}

# leg_assert NAME JQ_EXPR MESSAGE: one jq assertion on the last leg's report.
leg_assert() {
    jq -e "$2" "$LEG_REPORT" >/dev/null 2>&1 || fail "$1: $3"
}

serverless_leg states episode-states.visual.yaml 0
leg_assert states ".totals.pass == $EXPECT_STATES_PASS" "totals.pass is not $EXPECT_STATES_PASS"
leg_assert states ".totals.executed == $EXPECT_STATES_PASS" "totals.executed is not $EXPECT_STATES_PASS"
leg_assert states '.totals.fail == 0' "totals.fail is not 0"

serverless_leg layout_fixed layout-fixed.visual.yaml 0 --strict
leg_assert layout_fixed ".totals.pass == $EXPECT_LAYOUT_FIXED_PASS" "totals.pass is not $EXPECT_LAYOUT_FIXED_PASS"
leg_assert layout_fixed ".totals.executed == $EXPECT_LAYOUT_FIXED_PASS" "totals.executed is not $EXPECT_LAYOUT_FIXED_PASS"
leg_assert layout_fixed '.totals.fail == 0' "totals.fail is not 0"

serverless_leg layout_broken layout-broken.visual.yaml 1 --strict
leg_assert layout_broken ".totals.fail == $EXPECT_LAYOUT_BROKEN_FAIL" "totals.fail is not $EXPECT_LAYOUT_BROKEN_FAIL"
leg_assert layout_broken ".totals.pass == $EXPECT_LAYOUT_BROKEN_PASS" "totals.pass is not $EXPECT_LAYOUT_BROKEN_PASS"
leg_assert layout_broken ".totals.blocked == $EXPECT_LAYOUT_BROKEN_BLOCKED" "totals.blocked is not $EXPECT_LAYOUT_BROKEN_BLOCKED"
leg_assert layout_broken ".totals.executed == $((EXPECT_LAYOUT_BROKEN_FAIL + EXPECT_LAYOUT_BROKEN_PASS))" \
    "totals.executed is not $((EXPECT_LAYOUT_BROKEN_FAIL + EXPECT_LAYOUT_BROKEN_PASS))"
# The negative leg must fail for the right reason: the failed step's findings
# name the clipped Save button (interactive_visible), not anything else.
leg_assert layout_broken \
    'any(.scenarios[].step_results[] | select(.status == "fail") | .response.findings[]?; .check == "interactive_visible" and (.element | contains("data-testid=\"save\"")))' \
    "no failed step has an interactive_visible finding naming the save button"

if [ "$failures" -ne 0 ]; then
    for leg in states layout_fixed layout_broken; do
        echo "---- report ($OUT_DIR/ci-$leg.json) ----"
        cat "$OUT_DIR/ci-$leg.json" || true
    done
    echo "---- exit lines ($EXIT_FILE) ----"
    cat "$EXIT_FILE" || true
    echo "ci-visual-scenarios: $failures assertion(s) failed"
    exit 1
fi

for leg in states layout_fixed layout_broken; do
    echo "ci-visual-scenarios: $leg OK $(jq -c '.totals' "$OUT_DIR/ci-$leg.json")"
done
echo "ci-visual-scenarios: OK (4 legs)"
