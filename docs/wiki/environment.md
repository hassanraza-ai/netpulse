# Environment

Machine facts (verified 2026-11-29 by fact-finding agents):

- Ubuntu 25.10, GNOME Wayland, kernel 6.17.0-41-generic (eBPF fully supported)
- Rust: rustup-managed, stable 1.95.0 default; nightly installed but **incomplete**
  (see below)
- Node 24.22.2 + npm 11.19.1 (NodeSource); no pnpm/yarn/bun; corepack available
- clang 20 + libclang-20 present; gcc 15.2 present; rsvg-convert + ImageMagick present
- bpftool present; nethogs/wireshark not installed (irrelevant — aya approach)
- GNOME AppIndicator tray support built into Ubuntu GNOME

## Blockers / one-time setup state

| Item | State (2026-11-29) |
|------|--------------------|
| apt dev packages (`libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`, `libssl-dev`, `build-essential`) | **MISSING — user must run** (sudo needs password). Blocks `gui/src-tauri` compile. |
| nightly toolchain | Installed but **broken**: cargo reports `Missing manifest in toolchain 'nightly-x86_64-unknown-linux-gnu'`. Fix: `rustup toolchain uninstall nightly && rustup toolchain install nightly --component rust-src,llvm-tools-preview` |
| bpf-linker | Install failed as a consequence (exit 0 but no binary — watch for this trap: cargo's stderr said the manifest error). Install after nightly is fixed: `cargo +nightly install bpf-linker` |
| sqlite dev | Not needed (rusqlite `bundled`) |
| libpcap | Not needed (aya approach) |

## Constraints

- **Disk is tight**: `/` had 9.8 GB free at session start, 8.3 GB after toolchains+npm.
  Keep `target/` pruned; if a build fails on space, report — do not force.
- Parallel cargo builds serialize on the target-dir lock (expected, not an error).
- Root/sudo is unavailable to agents: user runs privileged installs.
