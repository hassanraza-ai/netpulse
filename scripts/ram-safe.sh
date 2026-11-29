#!/usr/bin/env bash
# Run a command under a hard memory ceiling (systemd user scope).
# Usage: scripts/ram-safe.sh <command...>
#   e.g. scripts/ram-safe.sh cargo build --release
# The ceiling makes worst-case builds FAIL instead of taking the desktop
# down on low-RAM machines (decision #22). Tune MAX with RAM_SAFE_MAX_MB.
set -euo pipefail

MAX_MB="${RAM_SAFE_MAX_MB:-2560}"

if ! command -v systemd-run >/dev/null 2>&1; then
    exec "$@" # no systemd (e.g. containers): run unguarded
fi

exec systemd-run --user \
    --scope \
    -p "MemoryMax=${MAX_MB}K" \
    -p "MemorySwapMax=1536K" \
    -p "CPUQuota=90%" \
    --unit "netpulse-build-$$" \
    "$@"
