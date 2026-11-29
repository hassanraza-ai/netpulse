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
- **Lightweight by design** — daemon ≈ a few MB of RSS; egui GUI opens
  instantly and costs a fraction of a webview. Optionally add the GUI to
  your session autostart (`scripts/install.sh` ships the desktop entry).

## Requirements

- Linux with a recent kernel (≥ 5.8; tested on 6.17), systemd
- For the daemon: `CAP_BPF`, `CAP_PERFMON`, `CAP_NET_ADMIN` (granted by the
  unit — no root daemon)
- The GUI (egui) needs no system GUI libraries — just OpenGL, with a
  software fallback

## Install from source

```bash
# toolchain (once; llvm-21 only needed for the eBPF object)
sudo apt install -y build-essential llvm-21-dev clang
rustup toolchain install nightly --component rust-src,llvm-tools-preview
PATH=/usr/lib/llvm-21/bin:$PATH cargo +nightly install bpf-linker

# build (RAM-aware: cargo is capped at 2 jobs by .cargo/config.toml,
# heavy steps run under a hard MemoryMax scope via scripts/ram-safe.sh)
scripts/build-ebpf.sh          # eBPF object
scripts/ram-safe.sh cargo build --release   # daemon + gui (one binary set)

# install (system user, systemd service, desktop entry)
sudo scripts/install.sh
```

The GUI is `netpulse-gui` (egui) — it talks to the daemon over a Unix socket
and runs entirely unprivileged. The daemon is `netpulse-daemon`, an
always-on systemd service; closing the GUI window never stops collection.

## Development quickstart

```bash
cargo run -p netpulse-daemon -- --socket /tmp/netpulse-dev.sock --mock
cargo run -p netpulse-gui -- --socket=/tmp/netpulse-dev.sock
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
- **Builds feel heavy** — they are capped (`.cargo/config.toml`,
  `scripts/ram-safe.sh`); on 8 GB machines also consider `zram-tools`.

## License

MIT — see [LICENSE](LICENSE).
