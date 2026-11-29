#!/usr/bin/env bash
# NetPulse uninstaller. Pass --keep-data to preserve /var/lib/netpulse.
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
    echo "Run with sudo: sudo $0" >&2
    exit 1
fi

echo "==> stopping and disabling the daemon"
systemctl disable --now netpulse-daemon.service 2>/dev/null || true

echo "==> removing files"
rm -f /usr/bin/netpulse-daemon /usr/bin/netpulse-gui
rm -f /etc/systemd/system/netpulse-daemon.service /etc/tmpfiles.d/netpulse.conf
rm -f /usr/share/applications/netpulse.desktop
for size in 32x32 128x128 256x256 512x512; do
    rm -f "/usr/share/icons/hicolor/${size}/apps/netpulse.png"
done

systemctl daemon-reload
update-desktop-database /usr/share/applications 2>/dev/null || true

if [[ "${1:-}" != "--keep-data" ]]; then
    echo "==> removing usage database (/var/lib/netpulse)"
    rm -rf /var/lib/netpulse
else
    echo "==> keeping /var/lib/netpulse (--keep-data)"
fi

id netpulse &>/dev/null && userdel netpulse 2>/dev/null || true

echo "NetPulse uninstalled."
