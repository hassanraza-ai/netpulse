# Decisions

Settled 2026-11-29 through a grilling interview with the user. Do not re-litigate;
change only via a new dated decision entry.

| # | Decision | Choice |
|---|----------|--------|
| 1 | Platform | Linux-first; collector behind a trait so Windows (ETW) can come later |
| 2 | Traffic attribution | eBPF via aya (pure Rust, no libpcap) |
| 3 | GUI stack | Tauri 2 + Svelte 5 + uPlot |
| 4 | V1 scope | live monitor + connections table + history & graphs + alerts + actions — ALL in v1 |
| 5 | Topology | privileged daemon + unprivileged GUI over JSON-lines on a Unix socket |
| 6 | Wire protocol | JSON-lines over UDS (`/run/netpulse/daemon.sock`), typed serde structs in netpulse-common |
| 7 | History | per-process 1-minute rollups in SQLite, 90-day retention (configurable) |
| 8 | Alerts | monthly quota (80/95/100%), per-app daily caps, spike alerts |
| 9 | Actions | kill process (confirm dialog), close connections (SOCK_DESTROY), pause monitoring |
| 10 | Lifecycle | always-on systemd service; tray + autostart-hidden live in the GUI, daemon headless |
| 11 | Packaging | .deb |
| 12 | Name | NetPulse (`netpulse-daemon`, `netpulse-gui`, `netpulse-common`, `netpulse-ebpf`) |
| 13 | License | MIT only |
| 14 | Units | bytes/s default, bits/s toggle (decimal SI units) |
| 15 | Hostnames | remote IPs by default; per-row on-demand resolve, cached; never bulk-resolve |
| 16 | Interfaces/VPN | ifindex in the eBPF key; interface names + VPN visibility in UI |
| 17 | Export | CSV export of history rollups |
| 18 | First run | guided setup screen; "daemon not connected" state with auto-retry (2 s) |
| 19 | Icon | original SVG (pulse over network globe, cyan→violet) — `packaging/icon.svg` |
| 20 | Language | English-only v1; strings centralized in the frontend |
| 21 | Swarm | work executed by background agents; coordination via this wiki (2026-11-29) — SUPERSEDED same day: sequential development after crashes |
| 22 | Hardware budget | Target: THIS 7.2 GB RAM machine and other low-end PCs. Daemon RSS budget < 25 MB; GUI webview only when window open. Build discipline: cargo jobs=2 (.cargo/config.toml), no parallel heavy builds, minimal deps (2026-11-29, after gnome-shell SIGSEGV crashes from build-time memory exhaustion) |
| 24 | Internet-only accounting | Count ONLY internet traffic: eBPF drops flows to loopback/RFC1918/link-local/ULA/multicast/broadcast peers (is_private_remote in netpulse-common, unit-tested); daemon skips lo+docker*/br-*/veth*/virbr* interfaces. Rationale: user's meter compares against internet usage; LAN/container traffic must not inflate numbers (2026-11-29) |
| 23 | GUI layer redesign | Tauri 2 + Svelte + WebKitGTK REPLACED by egui/eframe 0.37 (glow, std threads, no tokio in GUI, getnameinfo DNS). Reasons: webkit build/runtime weight on this machine + repeated desktop crashes made the Tauri build chain impractical; egui = no system GUI libs, daemon measured 11.6 MB RSS. Tauri frontend recoverable from git history (commits 3870fe1, c141a9c). (2026-11-29) |

## Ownership decisions (agent waves, 2026-11-29)
- Wave 1: eBPF collector agent (crates/netpulse-ebpf, daemon collector/ebpf.rs, scripts/),
  persistence agent (daemon store.rs, protocol history types, main.rs wiring), packaging
  agent (packaging/, README).
- Wave 2: connections agent (daemon+GUI), alerts/actions/settings agent (daemon+GUI).
- Wave 3: integration agent (build, clippy, e2e mock run).
- File ownership is exclusive per active agent (see conventions.md).
