//! NetPulse GUI — Tauri 2 shell.
//!
//! Owns the Unix-socket link to the daemon: forwards every daemon [`Event`]
//! to the webview as a `netpulse-event`, and lets the webview send
//! [`Command`]s via the `daemon_command` invoke. Socket path is
//! `$NETPULSE_SOCKET` or `/run/netpulse/daemon.sock`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::UnixStream;
use tokio::sync::Mutex;

use netpulse_common::protocol::{Command, Event};

struct DaemonLink {
    socket_path: PathBuf,
    connected: Arc<AtomicBool>,
    writer: Arc<Mutex<Option<OwnedWriteHalf>>>,
}

/// Webview → daemon command. The reply arrives as a normal `netpulse-event`
/// (`Event::Reply`) since replies and broadcasts share the one socket.
#[tauri::command]
async fn daemon_command(cmd: Command, link: State<'_, DaemonLink>) -> Result<(), String> {
    let line = serde_json::to_string(&cmd).map_err(|e| e.to_string())?;
    let mut guard = link.writer.lock().await;
    match guard.as_mut() {
        Some(w) => {
            if let Err(e) = w.write_all(format!("{line}\n").as_bytes()).await {
                link.connected.store(false, Ordering::Relaxed);
                return Err(format!("write to daemon failed: {e}"));
            }
            Ok(())
        }
        None => Err("daemon not connected".into()),
    }
}

async fn send_line(
    writer: &Arc<Mutex<Option<OwnedWriteHalf>>>,
    cmd: &Command,
) -> Result<(), String> {
    let line = serde_json::to_string(cmd).map_err(|e| e.to_string())?;
    let mut guard = writer.lock().await;
    match guard.as_mut() {
        Some(w) => {
            w.write_all(format!("{line}\n").as_bytes())
                .await
                .map_err(|e| e.to_string())
        }
        None => Err("writer gone".into()),
    }
}

/// Connect → subscribe → pump events → reconnect on failure, forever.
async fn link_loop(app: AppHandle, link: DaemonLink) {
    let mut last_emitted: Option<bool> = None;
    let emit_status = |app: &AppHandle, connected: bool, last: &mut Option<bool>| {
        if *last != Some(connected) {
            *last = Some(connected);
            let _ = app.emit("netpulse-status", serde_json::json!({ "connected": connected }));
        }
    };

    loop {
        match UnixStream::connect(&link.socket_path).await {
            Ok(stream) => {
                tracing::info!(path = %link.socket_path.display(), "daemon connected");
                emit_status(&app, true, &mut last_emitted);
                link.connected.store(true, Ordering::Relaxed);
                let (read_half, write_half) = stream.into_split();
                *link.writer.lock().await = Some(write_half);
                if send_line(&link.writer, &Command::Subscribe).await.is_err() {
                    // fall through to disconnect handling below
                }

                let mut lines = BufReader::new(read_half).lines();
                loop {
                    match lines.next_line().await {
                        Ok(Some(line)) => match serde_json::from_str::<Event>(&line) {
                            Ok(ev) => {
                                let _ = app.emit("netpulse-event", &ev);
                            }
                            Err(e) => tracing::debug!(error = %e, "bad event line"),
                        },
                        _ => break, // EOF / error → disconnected
                    }
                }

                *link.writer.lock().await = None;
                link.connected.store(false, Ordering::Relaxed);
                emit_status(&app, false, &mut last_emitted);
                tracing::warn!("daemon disconnected");
            }
            Err(_) => {
                emit_status(&app, false, &mut last_emitted);
                link.connected.store(false, Ordering::Relaxed);
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn main() {
    let socket_path: PathBuf = std::env::var("NETPULSE_SOCKET")
        .unwrap_or_else(|_| "/run/netpulse/daemon.sock".to_string())
        .into();

    // One set of shared Arcs, two DaemonLink instances: one for Tauri's
    // managed State<DaemonLink>, one moved into the link task.
    let connected = Arc::new(AtomicBool::new(false));
    let writer = Arc::new(Mutex::new(None));
    let for_state = || DaemonLink {
        socket_path: socket_path.clone(),
        connected: Arc::clone(&connected),
        writer: Arc::clone(&writer),
    };

    tauri::Builder::default()
        .manage(for_state())
        .setup(move |app| {
            tauri::async_runtime::spawn(link_loop(app.handle().clone(), for_state()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![daemon_command])
        .run(tauri::generate_context!())
        .expect("error while running NetPulse GUI");
}
