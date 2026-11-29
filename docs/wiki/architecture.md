# Architecture

As of 2026-11-29 (initial scaffold phase; reference the git log for the exact commits).

## Crates

```
Cargo workspace (stable toolchain)
├── crates/netpulse-common   protocol types (serde), repr(C) pod types, formatting
├── crates/netpulse-daemon   privileged collector + rollups + UDS server (tokio)
├── gui/src-tauri            Tauri 2 shell: UDS client → webview events
└── gui/src (Svelte 5)       Dashboard / Connections / History / Settings
crates/netpulse-ebpf         EXCLUDED from workspace; nightly, bpfel-unknown-none
packaging/                   systemd unit, tmpfiles, desktop entry, icon, scripts
```

## Data flow

eBPF tc classifiers → FLOWS map → daemon (1 s poll, delta → rates) → per-process
aggregation → Snapshot broadcast (tokio broadcast channel) → per-client JSON-lines on
UDS → Tauri link_loop → `netpulse-event` to webview → Svelte 5 stores → uPlot.

## eBPF design (the one that matters)

**tc classifiers (SchedCLS), egress + ingress per interface (skip `lo`).**

Why tc and not kprobes (decided 2026-11-29): tc gives ifindex + direction naturally,
covers TCP *and* UDP uniformly, and avoids kprobe signatures that churn across kernel
versions. Both programs parse eth(+VLAN)+IP(v4/v6)+ports from the skb.

**Key = flow tuple, not sock pointer.** The kernel map cannot hold PIDs; userspace maps
tuples → sockets → PIDs via procfs. Sock pointers also have no stable procfs mirror.

```rust
#[repr(C)] pub struct FlowKey {          // 48 bytes, in netpulse-common/src/pod.rs
    pub proto: u8,        // 0=tcp, 1=udp
    pub direction: u8,    // 0=ingress, 1=egress
    pub family: u8,       // 0=v4, 1=v6
    pub _pad: u8,
    pub ifindex: u32,
    pub laddr: [u8; 16],  // network-order bytes; v4 lives in first 4, rest zero
    pub raddr: [u8; 16],
    pub lport: u16,       // HOST byte order
    pub rport: u16,       // HOST byte order
}
```

Map: `FLOWS: HashMap<FlowKey, u64>` (cumulative bytes = skb->len). Userspace computes
deltas per second and deletes entries inactive > 60 s.

**PID attribution (userspace)**: parse `/proc/net/{tcp,tcp6,udp,udp6}` →
`(proto, laddr, lport)` → inode; scan `/proc/<pid>/fd/*` readlinks `socket:[inode]` →
inode → pid. Cache tuple→pid with a ~30 s TTL; fd-scan at most every 2 s.
Procfs quirks: tcp tables print addresses as little-endian hex u32 (network-order bytes
reversed); tcp6 prints 32 hex chars with each u32 group reversed; ports are host-order
hex.

## Protocol

`netpulse-common/src/protocol.rs`: `Command` (tag `cmd`) and `Event` (tag `event`),
JSON-lines, one object per line. `PROTOCOL_VERSION` bumps on breaking changes.
Existing: Hello, Snapshot, Paused, Alert, Reply / Subscribe, SetPaused, KillProcess,
CloseProcessSockets, Ping. History/connections types are added by their phases.

## Collector trait

`netpulse-daemon/src/collector/mod.rs`: `trait Collector { fn sample() -> io::Result<Sample> }`
with cumulative counters per process + per interface. Implementations: `mock.rs`
(deterministic synthetic traffic), `ebpf.rs` (phase 1). main.rs auto-selects: eBPF when
it loads successfully, mock fallback with a warning, `--mock` to force.

## GUI

- `gui/src/lib/store.svelte.ts` — Svelte 5 runes module state + 120 s chart ring buffer
- `gui/src/lib/ipc.ts` — event handling; wire shape documented there
- `gui/src/lib/format.ts` — JS mirror of netpulse-common format.rs (keep in sync)
- Theme: CSS variables in `app.css`, dark default, `[data-theme="light"]` swap
- Tauri socket path: `$NETPULSE_SOCKET` (dev: `/tmp/netpulse-dev.sock`) or
  `/run/netpulse/daemon.sock`
