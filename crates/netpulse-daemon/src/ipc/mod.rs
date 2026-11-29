//! Unix-socket JSON-lines transport.
//!
//! One socket, many clients. Each client gets every broadcast [`Event`] as a
//! JSON line, and may send [`Command`] JSON lines, which are answered inline
//! (the reply is written to that client only, not broadcast).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, broadcast};

use netpulse_common::protocol::{Command, Event};

use crate::commands::{self, CommandCtx};

pub async fn serve(listener: UnixListener, ctx: CommandCtx) -> std::io::Result<()> {
    loop {
        let (stream, _addr) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                continue;
            }
        };
        tracing::debug!("client connected");
        let ctx = CommandCtx {
            paused: Arc::clone(&ctx.paused),
            events: ctx.events.clone(),
            store: ctx.store.clone(),
        };
        tokio::spawn(handle_client(stream, ctx));
    }
}

async fn handle_client(stream: UnixStream, ctx: CommandCtx) {
    let (read_half, write_half) = stream.into_split();
    let writer = Arc::new(Mutex::new(write_half));
    let mut rx = ctx.events.subscribe();

    // Forward broadcast events to this client.
    let fwd_writer = Arc::clone(&writer);
    let forwarder = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let line = match serde_json::to_string(&event) {
                        Ok(l) => l,
                        Err(e) => {
                            tracing::warn!(error = %e, "event serialization failed");
                            continue;
                        }
                    };
                    let mut w = fwd_writer.lock().await;
                    if w.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                        break; // client gone
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!(skipped = n, "client fell behind; skipping events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Read commands and answer inline.
    let mut lines = BufReader::new(read_half).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Command>(&line) {
            Ok(cmd) => {
                tracing::debug!(?cmd, "command");
                commands::handle(cmd, &ctx).await
            }
            Err(e) => Event::Reply { ok: false, message: format!("bad command: {e}") },
        };
        let mut w = writer.lock().await;
        let out = serde_json::to_string(&reply)
            .unwrap_or_else(|_| r#"{"event":"reply","data":{"ok":false,"message":"serialize error"}}"#.into());
        if w.write_all(format!("{out}\n").as_bytes()).await.is_err() {
            break;
        }
    }

    forwarder.abort();
    tracing::debug!("client disconnected");
}

/// Bind a UDS path, preparing the parent directory and clearing stale sockets.
pub fn bind_socket(path: &std::path::Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    set_world_accessible(path)?;
    Ok(listener)
}

/// GUI runs unprivileged; the socket must be reachable (dir + file).
fn set_world_accessible(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() {
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o777));
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))
}

/// Remove the socket file on shutdown so restarts don't hit stale binds.
pub async fn run_until_shutdown(
    listener: UnixListener,
    ctx: CommandCtx,
    paused: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = serve(listener, ctx) => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = sigterm.recv() => Ok(()),
    }
    .map(|_| {
        paused.store(true, Ordering::Relaxed);
    })
}
