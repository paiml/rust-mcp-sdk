#!/usr/bin/env bash
# D-10: run the shortlist fixture's visual scenario end to end, the same way
# locally (`make visual-scenarios`) and in CI (the `visual-scenarios` job).
#
#   1. build cargo-pmcp and the `visual_shortlist` example;
#   2. start the fixture with `--serve --port 0` and read its FIXTURE_URL line;
#   3. run `cargo-pmcp test run {url} --scenarios {scenario} --format json`
#      against it in real Chrome, with the report on
#      target/pmcp-visual/ci-report.json;
#   4. assert the report with jq.
#
# Exact counts, not "it passed". The runner now exits 2 when nothing ran
# (plan 130-15, D-10), so a run that executed ZERO steps no longer looks green;
# this script still asserts `.totals.executed > 0` on its own, as defence in
# depth against the vacuity class this repository keeps measuring in its own
# gates. So the report must show:
#   .totals.executed > 0, .totals.pass == 11, .totals.real_host_only == 4,
#   .exit_code == 0, and the `test run` PROCESS must have exited 0.
# The 11/4 split is W6-W8's measured shape (plan 130-08): 11 steps the preview
# host can prove, 4 that only a real host can. A change to either number is a
# change to the fixture scenario and must be made here deliberately.
#
# The process exit status of `test run` is written to
# target/pmcp-visual/ci-exit.txt as `RUN_EXIT=N` BEFORE any assertion, on
# success and failure alike, so a negative control can prove the run failed
# for the right reason (2 is the selector-error code) rather than because a
# build broke or Chrome was missing.
#
# Environment:
#   PMCP_VISUAL_SCENARIO  scenario file (default: the W6-W8 fixture copy)
#   CARGO                 cargo binary (default: cargo)
#   CARGO_TARGET_DIR      honoured for the build products and the report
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

command -v jq >/dev/null 2>&1 || { echo "FAIL: jq is required to assert the report" >&2; exit 1; }
[ -s "$SCENARIO" ] || { echo "FAIL: scenario file missing or empty: $SCENARIO" >&2; exit 1; }

mkdir -p "$OUT_DIR"
rm -f "$REPORT" "$EXIT_FILE"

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

echo "ci-visual-scenarios: OK $(jq -c '.totals' "$REPORT")"
