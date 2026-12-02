#!/usr/bin/env bash
# GATE-TRUTH-001 A: the gate aggregator prints exactly one verdict line.
#   PASS                 the lane succeeded
#   DEFECT <path:line>   the lane failed and its log names a file:line inside the PR diff
#   INFRA                anything else: lane skipped or cancelled, no location, or a location outside the diff
# Usage: gate-truth.sh --lane <success|failure|skipped|cancelled> --log <file> --diff <file>
# An INFRA red is re-run once by the workflow; that retry lives in ci, not here.
set -u
lane="" log="" diff=""
while [ $# -gt 0 ]; do
  case "$1" in
    --lane) lane="$2"; shift 2 ;;
    --log) log="$2"; shift 2 ;;
    --diff) diff="$2"; shift 2 ;;
    *) echo "INFRA"; exit 0 ;;
  esac
done

if [ "$lane" = "success" ]; then
  echo "PASS"
  exit 0
fi

if [ "$lane" = "failure" ] && [ -f "$log" ] && [ -f "$diff" ]; then
  while IFS= read -r line; do
    loc="$(printf '%s\n' "$line" | sed -n -e 's/.*--> \([^ :]*\):\([0-9][0-9]*\):.*/\1:\2/p' -e 's/.*panicked at \([^ :]*\):\([0-9][0-9]*\):.*/\1:\2/p' -e 's/^\([^ :]*\):\([0-9][0-9]*\):.*/\1:\2/p')"
    [ -n "$loc" ] || continue
    path="${loc%:*}"
    if grep -qxF "$path" "$diff"; then
      echo "DEFECT $loc"
      exit 0
    fi
  done < "$log"
fi

echo "INFRA"
