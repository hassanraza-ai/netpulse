#!/usr/bin/env bash
# Launch an isolated synthetic NetPulse demo; no sudo or installed service.
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd -- "$root"
target="$root/target"
cargo build --locked --target-dir "$target" -p netpulse-daemon -p netpulse-gui

demo_dir="$(mktemp -d "${TMPDIR:-/tmp}/netpulse-demo.XXXXXX")"
daemon_pid=""
cleanup() {
  if [[ -n "$daemon_pid" ]]; then
    kill "$daemon_pid" 2>/dev/null || true
    wait "$daemon_pid" 2>/dev/null || true
  fi
  rm -rf -- "$demo_dir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

socket="$demo_dir/daemon.sock"
"$target/debug/netpulse-daemon" --mock --socket "$socket" --db "$demo_dir/usage.db" \
  >"$demo_dir/daemon.log" 2>&1 &
daemon_pid=$!

for _ in {1..50}; do
  [[ -S "$socket" ]] && break
  kill -0 "$daemon_pid" 2>/dev/null || break
  sleep 0.1
done
if [[ ! -S "$socket" ]]; then
  printf "%s\n" "The demo collector did not start:" >&2
  cat -- "$demo_dir/daemon.log" >&2
  exit 1
fi

"$target/debug/netpulse-gui" "--socket=$socket"
