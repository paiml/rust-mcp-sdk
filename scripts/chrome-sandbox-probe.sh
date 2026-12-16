#!/usr/bin/env bash
# CI-only probe: can this runner start Chrome WITH its process sandbox?
#
# Prints `PMCP_CHROME_NO_SANDBOX=1` on stdout when, and only when, all three hold:
#   1. `CI` is set (outside CI this script prints nothing and exits 0, so a
#      developer machine never loses Chrome's sandbox through this path);
#   2. a system Chrome is found (`CHROME`, then google-chrome,
#      google-chrome-stable, chromium, chromium-browser on PATH);
#   3. a sandboxed headless launch of that Chrome FAILS with output that
#      mentions the sandbox (the hosted-runner case: no unprivileged user
#      namespaces, or a missing setuid chrome-sandbox helper).
#
# Anything else prints nothing on stdout. A launch that fails for a reason
# unrelated to the sandbox keeps the sandbox on, so the visual run fails with
# its own, more precise error instead of quietly running unsandboxed.
#
# Callers capture stdout and export it inside ONE shell (Makefile one-shell
# rule), for example:
#   probe=$(scripts/chrome-sandbox-probe.sh); [ -n "$probe" ] && export $probe
#
# What the flag turns off is Chrome's PROCESS sandbox, not the widget iframe
# sandbox. The visual fixture is loopback-only and loads only repository
# content, which is the threat-model justification (T-130-31) for allowing it
# in CI at all. The reason is always announced on stderr.
set -euo pipefail

if [ -z "${CI:-}" ]; then
    exit 0
fi

find_chrome() {
    if [ -n "${CHROME:-}" ] && [ -x "${CHROME}" ]; then
        printf '%s\n' "${CHROME}"
        return 0
    fi
    local candidate
    for candidate in google-chrome google-chrome-stable chromium chromium-browser; do
        if command -v "$candidate" >/dev/null 2>&1; then
            command -v "$candidate"
            return 0
        fi
    done
    return 1
}

if ! chrome=$(find_chrome); then
    echo "chrome-sandbox-probe: no system Chrome found (CHROME, google-chrome, google-chrome-stable, chromium, chromium-browser); the visual driver will try to fetch Chromium, which it refuses under CI unless PMCP_VISUAL_ALLOW_DOWNLOAD=1" >&2
    exit 0
fi

limiter=()
if command -v timeout >/dev/null 2>&1; then
    limiter=(timeout 30)
elif command -v gtimeout >/dev/null 2>&1; then
    limiter=(gtimeout 30)
fi

set +e
probe_out=$("${limiter[@]}" "$chrome" --headless=new --disable-gpu --dump-dom about:blank 2>&1)
probe_status=$?
set -e

if [ "$probe_status" -eq 0 ]; then
    echo "chrome-sandbox-probe: $chrome starts with its process sandbox; keeping it on" >&2
    exit 0
fi

if printf '%s\n' "$probe_out" | grep -qi 'sandbox'; then
    {
        echo "================================================================"
        echo "chrome-sandbox-probe: DISABLING Chrome's process sandbox for this CI run."
        echo "  Why: a sandboxed headless launch of $chrome exited $probe_status"
        echo "  with output that names the sandbox (the runner cannot provide it):"
        printf '%s\n' "$probe_out" | grep -i 'sandbox' | head -n 3 | sed 's/^/    /'
        echo "  Scope: this CI job only. The fixture is loopback-only."
        echo "================================================================"
    } >&2
    echo "PMCP_CHROME_NO_SANDBOX=1"
    exit 0
fi

echo "chrome-sandbox-probe: $chrome failed to start (exit $probe_status) for a reason unrelated to the sandbox; keeping the sandbox on so the visual run reports its own error" >&2
exit 0
