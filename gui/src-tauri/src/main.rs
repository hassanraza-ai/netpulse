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

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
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

/// On-demand reverse DNS for the Connections view. Runs on a blocking
/// thread (glibc resolver is blocking); returns None on failure. The
/// frontend caches results — this is never called per-frame.
#[tauri::command]
async fn resolve_host(ip: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(addr) = ip.parse::<std::net::IpAddr>() else {
            return Ok(None);
        };
        Ok(reverse_lookup(addr))
    })
    .await
    .map_err(|e| e.to_string())
}

/// getnameinfo-based reverse lookup. None when the resolver has no name
/// (private/literal addresses) or on any error — the GUI shows the IP.
fn reverse_lookup(addr: std::net::IpAddr) -> Option<String> {
    use std::net::IpAddr;

    let (sa, sa_len) = match addr {
        IpAddr::V4(v4) => {
            let mut s = libc::sockaddr_in {
                sin_family: libc::AF_INET as u16,
                sin_port: 0,
                sin_addr: libc::in_addr {
                    s_addr: u32::from_ne_bytes(v4.octets()),
                },
                ..unsafe { std::mem::zeroed() }
            };
            (
                (&mut s as *mut libc::sockaddr_in).cast::<libc::sockaddr>(),
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        }
        IpAddr::V6(v6) => {
            let mut s = libc::sockaddr_in6 {
                sin6_family: libc::AF_INET6 as u16,
                sin6_port: 0,
                sin6_addr: libc::in6_addr {
                    s6_addr: v6.octets(),
                },
                ..unsafe { std::mem::zeroed() }
            };
            (
                (&mut s as *mut libc::sockaddr_in6).cast::<libc::sockaddr>(),
                std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
            )
        }
    };

    let mut host = [0u8; 256];
    let ret = unsafe {
        libc::getnameinfo(
            sa,
            sa_len,
            host.as_mut_ptr().cast(),
            host.len() as u32,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        )
    };
    if ret != 0 {
        return None;
    }
    let end = host.iter().position(|&b| b == 0).unwrap_or(host.len());
    let name = String::from_utf8_lossy(&host[..end]).into_owned();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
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
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(for_state())
        .setup(move |app| {
            tauri::async_runtime::spawn(link_loop(app.handle().clone(), for_state()));

            // Tray: show/hide + quit. Closing the window hides it; the
            // collector keeps running as a service either way.
            let show = MenuItem::with_id(app, "show", "Show / Hide", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            TrayIconBuilder::with_id("netpulse-tray")
                .icon(app.default_window_icon().cloned().ok_or("no icon")?)
                .tooltip("NetPulse")
                .menu(&menu)
                .on_menu_event(|app, ev| match ev.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            if w.is_visible().unwrap_or(false) {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                                let _ = w.set_focus();
                            }
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Close = hide to tray (decision #10: GUI autostarts hidden,
            // daemon is the always-on part).
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![daemon_command, resolve_host])
        .run(tauri::generate_context!())
        .expect("error while running NetPulse GUI");
}
