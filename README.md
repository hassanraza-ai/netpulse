# NetPulse

![NetPulse: collect local traffic counters, attribute them to processes, and visualize the results.](docs/assets/netpulse-workflow.svg)

**See which Linux process is using your bandwidth, live.** NetPulse pairs a background collector with a desktop dashboard for per-process and per-interface rates, historical trends, and usage alerts.

[Try the synthetic demo](#try-the-demo-without-sudo) · [Install on Linux](#install-on-linux) · [How it works](#how-it-works)

## What you can do

- Find out whether an update, browser, or sync client is using most of your connection.
- Compare upload and download rates by process and interface, including VPN interfaces.
- Review hourly, daily, and monthly trends, export history to CSV, and configure quota or spike alerts.

NetPulse is a local monitor for a Linux system you administer. It measures traffic volume and connection metadata; it is not a packet-payload inspector. Attribution depends on what the kernel and process table can observe.

## Try the demo without sudo

The synthetic collector works without eBPF privileges. You still need Rust and a Linux graphical session to launch the desktop window. Use the **same** socket path in both terminals:

```sh
# Terminal 1: use a private temporary directory and a demo-only database.
demo_dir="$(mktemp -d)"
printf 'Demo socket: %s\n' "$demo_dir/daemon.sock"
cargo run -p netpulse-daemon -- --mock \
  --socket "$demo_dir/daemon.sock" --db "$demo_dir/usage.db"
```

```sh
# Terminal 2: replace the example path with the one Terminal 1 printed.
cargo run -p netpulse-gui -- --socket=/tmp/REPLACE_ME/daemon.sock
```

Close the GUI, then press `Ctrl+C` in the first terminal to stop the demo collector.

## Install on Linux

Live collection needs Linux with eBPF support (the project targets kernel 5.8 or newer), systemd, and an OpenGL-capable desktop session. The GUI uses egui and runs as your normal user. The daemon runs separately as a service account with the kernel capabilities it needs for live collection.

```sh
git clone https://github.com/hassanraza-ai/netpulse.git
cd netpulse

# Example for a Debian/Ubuntu system with LLVM 21 packages available:
sudo apt install build-essential llvm-21-dev clang
rustup toolchain install nightly --component rust-src,llvm-tools-preview
PATH="/usr/lib/llvm-21/bin:$PATH" cargo +nightly install bpf-linker

./scripts/build-ebpf.sh
./scripts/ram-safe.sh cargo build --release
sudo ./scripts/install.sh
```

The installer creates and enables the collector service. Start **NetPulse** from the desktop menu, or run `netpulse-gui`. Closing the desktop window does not stop collection. If eBPF fails to initialize, the daemon logs that it fell back to synthetic data; check the service journal before relying on the readings. To inspect or stop the collector, use:

```sh
systemctl status netpulse-daemon
sudo systemctl stop netpulse-daemon
```

## How it works

| Layer | Responsibility |
| --- | --- |
| [Collector](crates/netpulse-ebpf) | Collects byte counters on network interfaces. |
| [Daemon](crates/netpulse-daemon) | Attributes flows to processes where possible, stores minute-level history in SQLite, and exposes updates over a local Unix socket. |
| [Desktop](crates/netpulse-gui) | Renders the live monitor and charts using egui. No privileged GUI process is required. |

## Troubleshooting

- **Daemon not connected:** check the service status and verify that the GUI is using the expected socket (`/run/netpulse/daemon.sock` by default).
- **Cannot attach the live collector:** verify the eBPF build output and inspect the service log. Use the synthetic demo to test the UI independently.
- **A build is running out of memory:** use the repository’s [RAM-capped build wrapper](scripts/ram-safe.sh) in a systemd user session.

## License

[MIT](LICENSE).

## Project status

See the [workflow and Kanban snapshot](docs/project-board.md) for work available on main, in review, and suggested next.
