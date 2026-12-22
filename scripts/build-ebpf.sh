#!/usr/bin/env bash
# Build the NetPulse eBPF object (nightly toolchain, bpfel-unknown-none).
# Must be run AFTER the nightly toolchain has rust-src and llvm-tools-preview
# and bpf-linker is installed (see README.md, Install on Linux).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EBPF_DIR="$REPO_ROOT/crates/netpulse-ebpf"

cd "$EBPF_DIR"
RUSTFLAGS="-C debuginfo=2" \
  cargo +nightly build --release --target bpfel-unknown-none -Z build-std=core

OBJECT="$EBPF_DIR/target/bpfel-unknown-none/release/netpulse-ebpf"
echo
echo "eBPF object ready: $OBJECT"
