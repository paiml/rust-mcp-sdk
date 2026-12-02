#!/usr/bin/env bash
# GATE-TRUTH-001 A: planted-fixture test. Each state has one fixture and must print
# exactly one verdict line. A PASS/DEFECT/INFRA mismatch fails the script.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
gt="$here/gate-truth.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fails=0

check() { # name expected lane log diff
  local name="$1" expected="$2" lane="$3" log="$4" diff="$5"
  printf '%s\n' "$log" > "$work/log.txt"
  printf '%s\n' $diff > "$work/diff.txt"
  local out lines
  out="$("$gt" --lane "$lane" --log "$work/log.txt" --diff "$work/diff.txt")"
  lines="$(printf '%s\n' "$out" | grep -c .)"
  if [ "$out" != "$expected" ] || [ "$lines" -ne 1 ]; then
    echo "FAIL $name: want [$expected] got [$out] ($lines lines)"
    fails=$((fails + 1))
  else
    echo "ok   $name: $out"
  fi
}

check pass-on-success PASS success "all good" ""
check defect-in-diff "DEFECT src/lib.rs:12" failure "src/lib.rs:12: error[E0308]" "src/lib.rs"
check infra-no-location INFRA failure "error: linker cc not found" "src/lib.rs"
check infra-file-outside-diff INFRA failure "other/x.rs:3: boom" "src/lib.rs"
check infra-skipped INFRA skipped "" "src/lib.rs"
check infra-cancelled INFRA cancelled "" "src/lib.rs"
check defect-rustc-arrow "DEFECT src/lib.rs:12" failure "error[E0308]: mismatched types
 --> src/lib.rs:12:5
  |" "src/lib.rs"
check defect-rust-panic "DEFECT src/lib.rs:12" failure "thread 'main' panicked at src/lib.rs:12:5:
boom" "src/lib.rs"
check infra-panic-outside-diff INFRA failure "thread 'main' panicked at other/x.rs:3:1:
boom" "src/lib.rs"

if [ "$fails" -ne 0 ]; then echo "gate-truth-test: $fails FAILED"; exit 1; fi
echo "gate-truth-test: all states PASS"
