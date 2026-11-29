# Build & Run

All commands from repo root unless noted. 2026-11-29.

## Rust (stable parts)
```bash
cargo build                          # workspace (ebpf crate excluded)
cargo test -p netpulse-common -p netpulse-daemon
cargo clippy --workspace
cargo fmt
```

## Frontend
```bash
cd gui && npm install                # first time only
npm run build                        # vite production build
npm run check                        # svelte-check
npx tauri icon packaging/icon.svg    # regenerate icon set (input must be png 1024)
```

## eBPF crate (nightly, separate)
```bash
scripts/build-ebpf.sh                # wraps: cargo +nightly build --release \
                                     #   --target bpfel-unknown-none -Z build-std=core \
                                     #   (run inside crates/netpulse-ebpf)
# object lands at crates/netpulse-ebpf/target/bpfel-unknown-none/release/netpulse-ebpf
```

## Run end-to-end (dev, mock or eBPF)
```bash
cargo run -p netpulse-daemon -- --socket /tmp/netpulse-dev.sock [--mock]
NETPULSE_SOCKET=/tmp/netpulse-dev.sock cargo run -p netpulse-gui   # needs webkit dev pkgs
```
Debug a client without the GUI:
```bash
socat - UNIX-CONNECT:/tmp/netpulse-dev.sock    # then send: {"cmd":"subscribe"}
```

## Privileged eBPF run
eBPF attach needs CAP_BPF+CAP_PERFMON+CAP_NET_ADMIN (or root):
```bash
sudo env "PATH=$PATH" cargo run -p netpulse-daemon -- --socket /tmp/netpulse-dev.sock
```

## Packaging
Phase 6: `packaging/install.sh`, systemd unit, .deb via tauri bundler + daemon files.
See packaging/README when it lands.
