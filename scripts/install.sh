#!/usr/bin/env bash
# NetPulse installer: binaries, systemd service, tmpfiles, desktop entry.
# Usage: sudo scripts/install.sh  (run from the repo root or anywhere)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RELEASE="$REPO_ROOT/target/release"

if [[ $EUID -ne 0 ]]; then
    echo "Run with sudo: sudo $0" >&2
    exit 1
fi
for bin in "$RELEASE/netpulse-daemon" "$RELEASE/netpulse-gui"; do
    [[ -f "$bin" ]] || { echo "missing $bin — build first: cargo build --release (and npx tauri build for the GUI)"; exit 1; }
done

echo "==> creating netpulse system user"
id netpulse &>/dev/null || useradd --system --no-create-home --shell /usr/sbin/nologin netpulse

echo "==> installing binaries"
install -Dm755 "$RELEASE/netpulse-daemon" /usr/bin/netpulse-daemon
install -Dm755 "$RELEASE/netpulse-gui" /usr/bin/netpulse-gui

echo "==> installing systemd unit + tmpfiles"
install -Dm644 "$REPO_ROOT/packaging/netpulse-daemon.service" /etc/systemd/system/netpulse-daemon.service
install -Dm644 "$REPO_ROOT/packaging/tmpfiles.conf" /etc/tmpfiles.d/netpulse.conf
systemd-tmpfiles --create

echo "==> installing desktop entry"
install -Dm644 "$REPO_ROOT/packaging/netpulse.desktop" /usr/share/applications/netpulse.desktop
if [[ -f "$REPO_ROOT/packaging/icon.png" ]]; then
    install -Dm644 "$REPO_ROOT/packaging/icon.png" /usr/share/icons/hicolor/512x512/apps/netpulse.png
    install -Dm644 "$REPO_ROOT/packaging/icon.png" /usr/share/icons/hicolor/256x256/apps/netpulse.png
    install -Dm644 "$REPO_ROOT/packaging/icon.png" /usr/share/icons/hicolor/128x128/apps/netpulse.png
    install -Dm644 "$REPO_ROOT/packaging/icon.png" /usr/share/icons/hicolor/32x32/apps/netpulse.png
fi
update-desktop-database /usr/share/applications 2>/dev/null || true

echo "==> enabling netpulse-daemon"
systemctl daemon-reload
systemctl enable --now netpulse-daemon.service

echo
echo "NetPulse installed."
echo "  daemon: systemctl status netpulse-daemon"
echo "  gui:    netpulse-gui  (or the desktop launcher)"
