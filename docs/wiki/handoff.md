# HANDOFF — read this first (2026-11-29, session end)

This is the active work-state handoff. The wiki (index.md → decisions/architecture/
environment/build/conventions/progress) has the full background; this file is the
**current debugging frontier** and the exact next steps.

## Project in one paragraph

NetPulse — Linux per-process internet monitor. Rust Cargo workspace:
`netpulse-common` (protocol + pod types), `netpulse-daemon` (privileged eBPF
collector + SQLite + UDS JSON-lines server + alerts + actions),
`netpulse-gui` (egui/eframe 0.37, std threads), `netpulse-ebpf` (tc
classifiers, nightly, excluded from workspace). Repo:
**github.com/hassanraza-ai/netpulse** (public, user `hassanraza-ai`, gh CLI
authed). License MIT. All work committed/pushed through `9786a14`.

## What works (verified end-to-end)

- Daemon: mock collector, UDS server, 1-min SQLite rollups + pruner, history
  queries, connections listing + SOCK_DESTROY, alerts (quota/caps/spikes),
  kill/pause actions — **50 tests green**.
- egui GUI: dashboard (live chart), connections (on-demand DNS, close
  sockets), history (+CSV export), settings, kill dialogs — connects,
  subscribes, streams (verified with mock).
- eBPF object builds via `scripts/build-ebpf.sh` (bpf-linker 0.13.0 prebuilt
  musl binary in ~/.cargo/bin — do NOT cargo-install it, it needs LLVM 22).
- Real eBPF attach **works**: daemon (root) attached to `enx0e80995477c0` +
  `eno1` at 18:16 (docker0 correctly excluded — decision #24).
- Daemon RSS: 8.4 MB (release). RAM discipline: cargo jobs=2, offline=true,
  scripts/ram-safe.sh hard MemoryMax scope.

## THE OPEN ISSUE (top priority)

**GUI shows no data with real eBPF attached.** Daemon logs say
`eBPF collector attached interfaces=["enx0e80995477c0","eno1"]` (no errors),
but the FLOWS map appears empty → empty snapshots → GUI shows nothing.
The mock path proves the entire daemon→UDS→GUI pipeline works; only the
eBPF-side data is suspect.

### Diagnostics already prepared (in working tree, binary BUILT)

- `EbpfCollector::sample()` logs `ebpf sample read` with
  `flows=<count> bytes_total=<cumulative>` at DEBUG level.
- The running daemon (started 18:16, root) **predates** this patch and runs
  at INFO level — it must be restarted to produce the evidence.

### Exact next steps (in order)

1. The sampler-diagnostics binary is already built in
   `target/release/netpulse-daemon` (verify: binary mtime > 18:20).
2. Ask the user to run **in their own terminal** (polkit password dialogs are
   UNRELIABLE on this machine — user confirmed entering passwords with
   nothing happening; prefer sudo in terminal):
   ```bash
   cd "/media/mrgeek/Games/hassanraza-ai Github/Internet Monitor"
   sudo sh -c 'pkill -x netpulse-daemon; sleep 1; { tc filter show dev eno1 ingress; tc filter show dev eno1 egress; bpftool prog show; bpftool map list; } > /tmp/tc-diag2.log 2>&1; exec ./target/release/netpulse-daemon --socket /tmp/netpulse-dev.sock --db /tmp/netpulse-dev.db --log debug'
   ```
3. Read `/tmp/tc-diag2.log` (are tc filters/pinned progs visible?) and
   `/tmp/netpulse-daemon.log` (`ebpf sample read` lines — flows=0 vs >0 is
   THE decisive split).
4. **If flows=0, bytes=0**: kernel programs see no packets. Check in order:
   - aya 0.16 `TcAttach::Auto` → TCX backend (kernel 6.17 supports it).
     Try forcing netlink clsact instead of TCX (see
     `aya::programs::tc::TcAttach::Netlink` with `TcHandle`/`NlOptions`),
     or attach to a clsact qdisc explicitly.
   - Parse offsets: `ethertype_offset()` assumes 14-byte Ethernet header.
     eno1 is physical Ethernet (fine); enx0 is USB Ethernet (fine).
   - Byte-count floor: `bytes < 34` skip — fine for TCP/IP.
   - `is_private_remote` false-positives: it's unit-tested
     (`netpulse-common/src/pod.rs`) — public v4 (8.8.8.8) and global v6
     (2606:4700::) pass. If the user's traffic goes through a VPN/tunnel
     interface that appeared AFTER daemon start, late-attach covers it
     (`attach_new_interfaces` every 15 s).
5. **If flows>0 but rates stay 0 in the GUI**: userspace delta bug — check
   `EbpfCollector::sample` prev/delta logic and `aggregate::run` dt math
   (both unit-tested, so suspect the live wiring).
6. After the fix: `scripts/build-ebpf.sh` if ebpf crate changed, rebuild
   daemon, restart (user sudo), confirm real speeds in GUI, commit, push.

### Things that were fixed today (do not re-break)

- tc program load-once-per-object, attach-many per interface
  (`attach_interface(bpf, ifindex, iface, load_once)`).
- clsact qdisc EEXIST tolerated across the error source chain
  (`chain_has_eexist` — the error arrives as a netlink-wrapped
  `File exists (os error 17)`, NOT `TcError::IoError`).
- `#[net] offline = true` in .cargo/config.toml (user is data-capped).
- Glyph fix: egui default_fonts feature + all exotic unicode (⬢ ◈ ⏸ ☾ ⋮)
  replaced with font-safe labels (tofu boxes complaint).
- Internet-only accounting: `is_private_remote()` in netpulse-common/pod.rs
  filters loopback/RFC1918/link-local/ULA/multicast/broadcast peers
  IN KERNEL; daemon skips lo+docker*/br-*/veth*/virbr* interfaces.

## User constraints (respect these or the user will be justifiably angry)

- **RAM**: 7.2 GB machine, 4 CPU. cargo jobs=2 (.cargo/config.toml), heavy
  builds via `scripts/ram-safe.sh` (hard MemoryMax). Do NOT run parallel
  builds or agent swarms — they crashed the desktop (decision #22).
- **Internet data**: capped. cargo offline=true. Any download needs explicit
  user consent with a size estimate.
- **Desktop crashes**: multiple gnome-shell/nautilus/chrome SIGSEGVs today
  (predates the project; suspect bad RAM or Ubuntu 25.10 Wayland/Intel).
  Advise: Xorg session test, memtest86+, ZCode GPU-accel off.
- **polkit/pkexec dialogs are unreliable** since the crashes — user entered
  passwords with nothing happening. Always prefer: user runs sudo commands
  in their own terminal.
- **Disk**: /media/mrgeek/Games at ~95% full (48G, shared with games).
  target/ is gitignored; clean target/debug if space runs out.

## User preferences (communication)

- Wants verbose progress ("show me the receipts") — explain what/why/how
  long for anything long-running.
- Hates surprise downloads and RAM spikes.
- Responds to short, direct status tables + exact next commands.

## Verification commands that are known-good

```bash
cargo test -p netpulse-common -p netpulse-daemon   # 50 tests
scripts/build-ebpf.sh                              # eBPF object
scripts/ram-safe.sh cargo build --release          # binaries
# mock e2e (no privileges):
cargo run -p netpulse-daemon -- --socket /tmp/x.sock --mock --db /tmp/x.db &
cargo run -p netpulse-gui -- --socket=/tmp/x.sock
# wire debug:
socat - UNIX-CONNECT:/tmp/x.sock   # send: {"cmd":"subscribe"}
```

## Repo state

- HEAD `9786a14` pushed. Working tree: sampler-diagnostics patch applied +
  release binary built (verify mtime). Uncommitted: possibly nothing else.
- The Tauri/Svelte GUI was fully replaced by egui (decision #23) — old gui/
  recoverable from git history (commits 3870fe1, c141a9c, 1e224e2).
- `scripts/install.sh` is ready but NOT yet run — it makes the daemon a
  boot service (capability-scoped, MemoryMax=64M) and ends all password
  dialogs permanently. Offer it once the no-data bug is fixed.
