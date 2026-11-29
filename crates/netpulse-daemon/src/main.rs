//! NetPulse daemon entry point.
//!
//! Phase 0: mock collector + UDS JSON-lines server. The real eBPF collector
//! plugs in behind the same `Collector` trait in phase 1.

mod aggregate;
mod alerts;
mod collector;
mod commands;
mod connections;
mod ipc;
mod store;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::Parser;
use tokio::sync::broadcast;

use netpulse_common::protocol::Event;

#[derive(Parser)]
#[command(name = "netpulse-daemon", about = "NetPulse privileged collector daemon")]
struct Args {
    /// Unix socket path clients connect to.
    #[arg(long, default_value = "/run/netpulse/daemon.sock")]
    socket: PathBuf,

    /// SQLite usage database (parent dirs are created).
    #[arg(long, default_value = "/var/lib/netpulse/usage.db")]
    db: PathBuf,

    /// Path to the compiled eBPF object (see scripts/build-ebpf.sh).
    #[arg(long, default_value = collector::ebpf::OBJECT_PATH_DEFAULT)]
    ebpf_object: PathBuf,

    /// Force the mock collector (skip the eBPF attempt entirely).
    #[arg(long)]
    mock: bool,

    /// Log filter, e.g. `debug` or `netpulse_daemon=debug`.
    #[arg(long, default_value = "info")]
    log: String,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(&args.log))
        .init();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(run(args))
}

async fn run(args: Args) -> anyhow::Result<()> {
    let socket_path = args.socket;
    let listener = ipc::bind_socket(&socket_path).map_err(|e| {
        anyhow::anyhow!(
            "cannot bind {socket_path:?}: {e} — if this is a permission error, \
             try --socket /tmp/netpulse-dev.sock for development"
        )
    })?;
    tracing::info!(socket = %socket_path.display(), "listening");

    let paused = Arc::new(AtomicBool::new(false));
    let (events, _) = broadcast::channel::<Event>(64);

    // Collector selection: real eBPF when it loads (needs privileges),
    // mock otherwise. --mock short-circuits for development and tests.
    let collector: Box<dyn collector::Collector> = if args.mock {
        tracing::warn!("mock collector forced via --mock");
        Box::new(collector::mock::MockCollector::new())
    } else {
        match collector::ebpf::EbpfCollector::try_create(&args.ebpf_object) {
            Ok(c) => Box::new(c),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "eBPF collector unavailable — falling back to mock data \
                     (run with privileges and build the object via scripts/build-ebpf.sh)"
                );
                Box::new(collector::mock::MockCollector::new())
            }
        }
    };

    tokio::spawn(aggregate::run(collector, Arc::clone(&paused), events.clone()));

    // Persistence: optional at runtime — a failed database open degrades to
    // a no-history monitor instead of a dead daemon.
    let store: store::SharedStore = match store::Store::open(&args.db) {
        Ok(s) => {
            let s = Arc::new(s);
            tokio::spawn(store::run_flusher(events.subscribe(), Arc::clone(&s)));
            tokio::spawn(store::run_pruner(Arc::clone(&s)));
            tracing::info!(db = %args.db.display(), "persistence enabled");
            Some(s)
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                db = %args.db.display(),
                "cannot open database — running WITHOUT persistence \
                 (create the parent directory or pass --db)"
            );
            None
        }
    };

    // Connections view feed: a slower-cadence full socket table.
    tokio::spawn(connections::run_broadcaster(events.clone()));

    // Alerts engine (quota / caps / spikes) — only with persistence.
    if let Some(store) = &store {
        tokio::spawn(alerts::run_evaluator(events.clone(), Arc::clone(store)));
    }

    let ctx = commands::CommandCtx {
        paused: Arc::clone(&paused),
        events: events.clone(),
        store,
    };
    ipc::run_until_shutdown(listener, ctx, Arc::clone(&paused)).await?;

    // Best-effort cleanup so the next start doesn't hit a stale socket.
    let _ = std::fs::remove_file(&socket_path);
    tracing::info!("shutdown complete");
    Ok(())
}
