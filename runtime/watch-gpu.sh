#!/bin/bash
# Browser restarts are checked again; do not silently retain software fallback.
set -euo pipefail
failures=0
# A browser at rest (BPANE_IDLE_SUSPEND_AFTER_S) is frozen, not lost: it is not checked, and a check that a rest
# interrupted does not count. A check after the resume does, so a GPU lost in the resume still ends the session.
resting=/tmp/bpane/browser-resting
while sleep 5; do
  [ ! -f "$resting" ] || continue
  if node /app/server/check-gpu.js; then failures=0; elif [ ! -f "$resting" ]; then failures=$((failures + 1)); fi
  [ "$failures" -lt 3 ] || exit 1
done
