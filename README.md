# NetPulse

Per-process internet monitor for Linux. See **which** process is using your
internet, **how much**, live — plus connections, history, alerts, and control
(kill a process, cut its connections).

Built for low-end machines: the always-on collector daemon runs in a few MB
of RSS; the GUI is a small webview that only exists while the window is open.

```
┌────────────────────────────────────────────────────────────┐
│  eBPF (tc egress/ingress per interface)                    │
│      │  byte counters per flow tuple                       │
│      ▼                                                     │
│  netpulse-daemon (system service, CAP_BPF/PERFMON/NET_ADMIN)│
│      │  pid attribution (procfs) · 1-min SQLite rollups     │
│      │  alerts (quota/caps/spikes) · actions (kill/close)  │
│      ▼  JSON-lines over /run/netpulse/daemon.sock          │
│  netpulse-gui (Tauri 2 + Svelte 5 + uPlot, unprivileged)   │
└────────────────────────────────────────────────────────────┘
```

## Features

- **Live monitor** — per-process download/upload speeds, totals, per-interface
  breakdown (wifi / ethernet / VPN tunnels), sortable process list.
- **Connections** — every socket with remote address; on-demand hostname
  resolve; **close connections** (SOCK_DESTROY) without killing the app.
- **History** — 1-minute rollups in SQLite, hourly/daily/monthly charts,
  90-day retention (configurable), CSV export.
- **Alerts** — monthly quota (80/95/100 %), per-app daily caps, traffic-spike
  detection.
- **Actions** — kill a process (confirm dialog), pause/resume monitoring.
- **Tray + autostart** — daemon is an always-on systemd service; the GUI
  lives in the tray and starts hidden at login (optional).

## Requirements

- Linux with a recent kernel (≥ 5.8; tested on 6.17), systemd
- For the daemon: `CAP_BPF`, `CAP_PERFMON`, `CAP_NET_ADMIN` (granted by the
  unit — no root daemon)
- GUI deps: WebKitGTK 4.1 (`libwebkit2gtk-4.1`), libayatana-appindicator

## Install from source

```bash
# toolchain (once)
sudo apt install -y build-essential libwebkit2gtk-4.1-dev \
    libayatana-appindicator3-dev librsvg2-dev patchelf libssl-dev llvm-21-dev
rustup toolchain install nightly --component rust-src,llvm-tools-preview
PATH=/usr/lib/llvm-21/bin:$PATH cargo +nightly install bpf-linker

# build (RAM-aware: cargo is capped at 2 jobs by .cargo/config.toml)
scripts/build-ebpf.sh          # eBPF object
cargo build --release          # daemon + gui rust
cd gui && npm install && npx tauri build   # GUI bundle

# install (system user, systemd service, tray autostart optional)
sudo scripts/install.sh
```

A `.deb` is also produced by `npx tauri build` (ships the daemon binary +
systemd unit + tmpfiles); after `dpkg -i` run:
`sudo systemd-tmpfiles --create && sudo systemctl enable --now netpulse-daemon`.

## Development quickstart

```bash
cargo run -p netpulse-daemon -- --socket /tmp/netpulse-dev.sock --mock
NETPULSE_SOCKET=/tmp/netpulse-dev.sock cargo run -p netpulse-gui
```

`--mock` streams synthetic traffic so UI work never needs privileges.
Debug the wire protocol with `socat - UNIX-CONNECT:/tmp/netpulse-dev.sock`
and send `{"cmd":"subscribe"}`.

Real eBPF attribution needs privileges:

```bash
sudo env "PATH=$PATH" cargo run -p netpulse-daemon -- --socket /tmp/netpulse-dev.sock
```

## Troubleshooting

- **GUI says "Daemon not connected"** — start the daemon (`systemctl status
  netpulse-daemon`) or point `NETPULSE_SOCKET` at the right socket.
- **eBPF attach fails** — run the daemon privileged (the systemd unit grants
  the caps) and make sure the object exists (`scripts/build-ebpf.sh`).
- **Tray icon missing** — GNOME needs the AppIndicator integration (built
  into Ubuntu GNOME; install `gnome-shell-extension-appindicator` elsewhere).
- **Builds feel heavy** — they are capped (`.cargo/config.toml`,
  `scripts/ram-safe.sh`); on 8 GB machines also consider `zram-tools`.

## License

MIT — see [LICENSE](LICENSE).
