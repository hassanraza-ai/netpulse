//! Command handling: translate a client [`Command`] into state changes and a
//! reply [`Event`]. Kept separate from the IPC plumbing so actions (kill,
//! close sockets) can grow into privileged syscalls without touching the
//! transport layer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::broadcast;

use netpulse_common::protocol::{AlertSettings, Command, Event};

use crate::store::SharedStore;

/// Assemble the settings view from the store's key/value table.
async fn current_settings(store: &Arc<crate::store::Store>) -> AlertSettings {
    let raw = store.clone().get_settings_raw().await;
    AlertSettings {
        monthly_quota_gb: raw.get("monthly_quota_gb").and_then(|v| v.parse().ok()),
        app_caps: raw
            .get("app_caps")
            .and_then(|v| serde_json::from_str(v).ok())
            .unwrap_or_default(),
        spike_speed_mbps: raw.get("spike_speed_mbps").and_then(|v| v.parse().ok()),
        spike_window_mb: raw.get("spike_window_mb").and_then(|v| v.parse().ok()),
        retention_days: raw
            .get("retention_days")
            .and_then(|v| v.parse().ok())
            .unwrap_or(90),
    }
}

pub struct CommandCtx {
    pub paused: Arc<AtomicBool>,
    pub events: broadcast::Sender<Event>,
    pub store: SharedStore,
}

pub async fn handle(cmd: Command, ctx: &CommandCtx) -> Event {
    match cmd {
        Command::Ping => Event::Reply { ok: true, message: "pong".into() },
        Command::Subscribe => Event::Reply { ok: true, message: "subscribed".into() },
        Command::SetPaused(p) => {
            ctx.paused.store(p, Ordering::Relaxed);
            // The aggregator observes the transition and broadcasts the
            // `Paused` event, so every client hears about it exactly once.
            Event::Reply { ok: true, message: if p { "paused" } else { "resumed" }.into() }
        }
        Command::QueryHistory(q) => match &ctx.store {
            Some(store) => match store.clone().query_history(q).await {
                Some(data) => Event::HistoryData(data),
                None => Event::Reply { ok: false, message: "history query failed".into() },
            },
            None => Event::Reply {
                ok: false,
                message: "persistence unavailable (database not opened)".into(),
            },
        },
        Command::SetRetention { days } => match &ctx.store {
            Some(store) => {
                let ok = store.clone().set_retention(days).await;
                Event::Reply {
                    ok,
                    message: if ok {
                        format!("retention set to {days} days")
                    } else {
                        "failed to set retention".into()
                    },
                }
            }
            None => Event::Reply {
                ok: false,
                message: "persistence unavailable (database not opened)".into(),
            },
        },
        Command::SetMonthlyQuota { gb } => {
            if let Some(store) = &ctx.store {
                let value = if gb <= 0.0 { String::new() } else { gb.to_string() };
                store.clone().set_setting("monthly_quota_gb", value).await;
                let settings = current_settings(store).await;
                Event::Reply { ok: true, message: format!("quota: {:?}", settings.monthly_quota_gb) }
            } else {
                Event::Reply { ok: false, message: "persistence unavailable".into() }
            }
        }
        Command::SetAppCap { name, daily_gb } => {
            if let Some(store) = &ctx.store {
                let mut caps: Vec<(String, f64)> = store
                    .clone()
                    .get_settings_raw()
                    .await
                    .get("app_caps")
                    .and_then(|v| serde_json::from_str(v).ok())
                    .unwrap_or_default();
                caps.retain(|(n, _)| n != &name);
                if daily_gb > 0.0 {
                    caps.push((name.clone(), daily_gb));
                }
                let json = serde_json::to_string(&caps).unwrap_or_default();
                store.clone().set_setting("app_caps", json).await;
                let settings = current_settings(store).await;
                Event::Reply {
                    ok: true,
                    message: format!("caps: {:?}", settings.app_caps),
                }
            } else {
                Event::Reply { ok: false, message: "persistence unavailable".into() }
            }
        }
        Command::SetSpikeThresholds { speed_mbps, window_mb } => {
            if let Some(store) = &ctx.store {
                store
                    .clone()
                    .set_setting("spike_speed_mbps", if speed_mbps > 0.0 { speed_mbps.to_string() } else { String::new() })
                    .await;
                store
                    .clone()
                    .set_setting("spike_window_mb", if window_mb > 0.0 { window_mb.to_string() } else { String::new() })
                    .await;
                let settings = current_settings(store).await;
                Event::Reply {
                    ok: true,
                    message: format!("spike: {:?}/{:?}", settings.spike_speed_mbps, settings.spike_window_mb),
                }
            } else {
                Event::Reply { ok: false, message: "persistence unavailable".into() }
            }
        }
        Command::GetSettings => match &ctx.store {
            Some(store) => Event::Settings(current_settings(store).await),
            None => Event::Reply { ok: false, message: "persistence unavailable".into() },
        },
        Command::KillProcess { pid, force } => {
            let result = tokio::task::spawn_blocking(move || kill_process(pid, force))
                .await
                .expect("spawn_blocking panicked");
            match result {
                Ok(()) => Event::Reply {
                    ok: true,
                    message: format!("{} pid {pid}", if force { "SIGKILLed" } else { "SIGTERMed" }),
                },
                Err(e) => Event::Reply {
                    ok: false,
                    message: format!("kill pid {pid} failed: {e}"),
                },
            }
        }
        Command::CloseProcessSockets { pid } => {
            // Blocking netlink work goes to the blocking pool.
            let result = tokio::task::spawn_blocking(move || {
                crate::connections::close_process_sockets(pid, std::path::Path::new("/proc"))
            })
            .await
            .expect("spawn_blocking panicked");
            match result {
                Ok(n) => Event::Reply {
                    ok: true,
                    message: format!("closed {n} socket(s) of pid {pid}"),
                },
                Err(e) => Event::Reply {
                    ok: false,
                    message: format!("close sockets failed: {e}"),
                },
            }
        }
    }
}

/// SIGTERM (or SIGKILL when forced) a process. Privileged daemon action.
fn kill_process(pid: u32, force: bool) -> std::io::Result<()> {
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    let ret = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if ret != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(store: SharedStore) -> (CommandCtx, broadcast::Receiver<Event>) {
        let (tx, rx) = broadcast::channel(16);
        let c = CommandCtx { paused: Arc::new(AtomicBool::new(false)), events: tx, store };
        (c, rx)
    }

    #[tokio::test]
    async fn ping_replies_pong() {
        let (c, _) = ctx(None);
        let e = handle(Command::Ping, &c).await;
        assert_eq!(e, Event::Reply { ok: true, message: "pong".into() });
    }

    #[tokio::test]
    async fn set_paused_updates_flag_without_broadcasting() {
        let (c, mut rx) = ctx(None);
        let e = handle(Command::SetPaused(true), &c).await;
        assert!(matches!(e, Event::Reply { ok: true, .. }));
        assert!(c.paused.load(Ordering::Relaxed));
        // Aggregator owns the broadcast; nothing here.
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn history_requires_store() {
        let (c, _) = ctx(None);
        let e = handle(
            Command::QueryHistory(netpulse_common::protocol::HistoryQuery {
                since_ts_ms: 0,
                until_ts_ms: 1,
                granularity: netpulse_common::protocol::Granularity::Day,
            }),
            &c,
        )
        .await;
        assert!(matches!(e, Event::Reply { ok: false, .. }));
    }

    #[tokio::test]
    async fn history_query_returns_data() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let (c, _) = ctx(Some(Arc::new(store)));
        let e = handle(
            Command::QueryHistory(netpulse_common::protocol::HistoryQuery {
                since_ts_ms: 0,
                until_ts_ms: u64::MAX / 2,
                granularity: netpulse_common::protocol::Granularity::Minute,
            }),
            &c,
        )
        .await;
        assert!(
            matches!(e, Event::HistoryData(_)),
            "empty store still yields a HistoryData event"
        );
    }

    #[tokio::test]
    async fn settings_commands_roundtrip_through_store() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let (c, _) = ctx(Some(Arc::new(store)));
        let e = handle(Command::SetMonthlyQuota { gb: 250.0 }, &c).await;
        assert!(matches!(e, Event::Reply { ok: true, .. }));
        let e = handle(Command::SetAppCap { name: "qb".into(), daily_gb: 5.0 }, &c).await;
        assert!(matches!(e, Event::Reply { ok: true, .. }));
        let e = handle(Command::GetSettings, &c).await;
        match e {
            Event::Settings(s) => {
                assert_eq!(s.monthly_quota_gb, Some(250.0));
                assert_eq!(s.app_caps, vec![("qb".into(), 5.0)]);
                assert_eq!(s.retention_days, 90);
            }
            other => panic!("expected Settings event, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn kill_nonexistent_pid_fails_cleanly() {
        // A pid that cannot exist: libc::kill must fail with ESRCH.
        let (c, _) = ctx(None);
        let e = handle(Command::KillProcess { pid: u32::MAX, force: false }, &c).await;
        assert!(matches!(e, Event::Reply { ok: false, .. }));
    }
}
