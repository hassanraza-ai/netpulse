//! JSON-lines wire protocol between the NetPulse daemon and GUI clients.
//!
//! Every message on the Unix socket is one JSON object followed by `\n`.
//! Clients send [`Command`] lines; the daemon answers with [`Event`] lines
//! (unsolicited `Event::Snapshot` streams flow to every subscribed client).

use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// One second-resolution rate sample for a single interface.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct IfRate {
    pub ifindex: u32,
    /// Human-readable interface name (`wlan0`, `tun0`, …), resolved by the
    /// daemon; empty when unknown.
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

/// One second-resolution rate sample for a single process.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProcRate {
    pub pid: u32,
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    /// Cumulative bytes since daemon start (approximate for processes that
    /// were already running when it started).
    pub rx_bytes_total: u64,
    pub tx_bytes_total: u64,
}

/// A full one-second view of system network activity.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Milliseconds since the Unix epoch.
    pub ts_ms: u64,
    pub rx_bps_total: f64,
    pub tx_bps_total: f64,
    /// Sorted by (rx + tx) descending.
    pub processes: Vec<ProcRate>,
    pub interfaces: Vec<IfRate>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AlertKind {
    /// System-wide monthly quota; `percent` is how much of the budget is used.
    MonthlyQuota { percent: u32 },
    /// A per-app daily cap was exceeded.
    AppDailyCap { pid: u32, name: String },
    /// A process crossed a speed or short-window volume threshold.
    Spike { pid: u32, name: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Alert {
    /// Monotonic id so the GUI can deduplicate.
    pub id: u64,
    pub kind: AlertKind,
    pub message: String,
}

/// Bucket size for history queries.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Granularity {
    Minute,
    Hour,
    Day,
    Month,
}

/// One history query: a time window plus bucket size.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryQuery {
    pub since_ts_ms: u64,
    pub until_ts_ms: u64,
    pub granularity: Granularity,
}

/// System-total traffic for one history bucket.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryPoint {
    pub ts_ms: u64,
    pub rx: u64,
    pub tx: u64,
}

/// One process's traffic for one history bucket (top-N processes only).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ProcessHistoryPoint {
    pub ts_ms: u64,
    pub pid: u32,
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// One live socket, as shown in the Connections view.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub pid: u32,
    pub name: String,
    /// "tcp" | "udp"
    pub proto: String,
    /// "ipv4" | "ipv6"
    pub family: String,
    pub laddr: String,
    pub lport: u16,
    pub raddr: String,
    pub rport: u16,
    /// TCP state name ("ESTAB", "LISTEN", …); UDP: "CONN"/"UNCONN".
    pub state: String,
    /// Kernel socket inode — the handle the daemon uses for SOCK_DESTROY.
    pub inode: u64,
}

/// Alert + monitoring settings (Settings view source of truth).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AlertSettings {
    /// Monthly system quota in GB; None = disabled.
    pub monthly_quota_gb: Option<f64>,
    /// Per-process daily caps in GB, keyed by process name.
    pub app_caps: Vec<(String, f64)>,
    /// Spike threshold: MB/s sustained speed; None = disabled.
    pub spike_speed_mbps: Option<f64>,
    /// Spike threshold: MB within 5 minutes; None = disabled.
    pub spike_window_mb: Option<f64>,
    /// History retention in days.
    pub retention_days: u32,
}

/// Reply payload for `Command::GetSettings`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AlertSettingsPayload {
    pub settings: AlertSettings,
}

/// Reply payload for `Command::QueryHistory`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HistoryData {
    pub query: HistoryQuery,
    /// System totals per bucket.
    pub series: Vec<HistoryPoint>,
    /// Per-process rows for the top-N processes in the window.
    pub per_process: Vec<ProcessHistoryPoint>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    Hello { version: u32, paused: bool },
    Snapshot(Snapshot),
    Paused { paused: bool },
    Alert(Alert),
    HistoryData(HistoryData),
    /// Full live connection list, pushed on a slower cadence than snapshots.
    Connections(Vec<ConnectionInfo>),
    /// Reply to `Command::GetSettings`.
    Settings(AlertSettings),
    /// Direct reply to a [`Command`].
    Reply { ok: bool, message: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "cmd", content = "data", rename_all = "snake_case")]
pub enum Command {
    /// Start receiving `Snapshot` events. Idempotent.
    Subscribe,
    SetPaused(bool),
    KillProcess { pid: u32, force: bool },
    CloseProcessSockets { pid: u32 },
    QueryHistory(HistoryQuery),
    /// Persisted history retention in days (1..=3650, clamped).
    SetRetention { days: u32 },
    /// Monthly system quota in GB; 0 disables. Triggers 80/95/100% alerts.
    SetMonthlyQuota { gb: f64 },
    /// Daily cap for one process name in GB; 0 removes the cap.
    SetAppCap { name: String, daily_gb: f64 },
    /// Spike thresholds; 0 disables either.
    SetSpikeThresholds { speed_mbps: f64, window_mb: f64 },
    /// Current alert/monitoring settings.
    GetSettings,
    Ping,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PROTOCOL_VERSION;

    fn roundtrip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(v: &T) {
        let json = serde_json::to_string(v).unwrap();
        let back: T = serde_json::from_str(&json).unwrap();
        assert_eq!(back, *v);
    }

    #[test]
    fn snapshot_roundtrips() {
        roundtrip(&Snapshot {
            ts_ms: 1_764_000_000_000,
            rx_bps_total: 1234.5,
            tx_bps_total: 12.0,
            processes: vec![ProcRate {
                pid: 4242,
                name: "firefox".into(),
                rx_bps: 1000.0,
                tx_bps: 10.0,
                rx_bytes_total: 1 << 20,
                tx_bytes_total: 1 << 10,
            }],
            interfaces: vec![IfRate {
                ifindex: 2,
                name: "wlan0".into(),
                rx_bps: 1234.5,
                tx_bps: 12.0,
            }],
        });
    }

    #[test]
    fn command_roundtrips() {
        roundtrip(&Command::Subscribe);
        roundtrip(&Command::SetPaused(true));
        roundtrip(&Command::KillProcess { pid: 7, force: true });
        roundtrip(&Command::CloseProcessSockets { pid: 9 });
        roundtrip(&Command::Ping);
    }

    #[test]
    fn event_roundtrips_all_variants() {
        roundtrip(&Event::Hello { version: PROTOCOL_VERSION, paused: false });
        roundtrip(&Event::Paused { paused: true });
        roundtrip(&Event::Alert(Alert {
            id: 3,
            kind: AlertKind::MonthlyQuota { percent: 80 },
            message: "80% of monthly quota used".into(),
        }));
        roundtrip(&Event::Reply { ok: true, message: String::new() });
        roundtrip(&Event::HistoryData(HistoryData {
            query: HistoryQuery {
                since_ts_ms: 1_764_000_000_000,
                until_ts_ms: 1_764_086_400_000,
                granularity: Granularity::Day,
            },
            series: vec![HistoryPoint { ts_ms: 1_764_000_000_000, rx: 1 << 20, tx: 1 << 10 }],
            per_process: vec![ProcessHistoryPoint {
                ts_ms: 1_764_000_000_000,
                pid: 4242,
                name: "firefox".into(),
                rx: 1 << 19,
                tx: 1 << 9,
            }],
        }));
    }

    #[test]
    fn settings_roundtrip() {
        roundtrip(&Event::Settings(AlertSettings {
            monthly_quota_gb: Some(100.0),
            app_caps: vec![("qbittorrent".into(), 5.0)],
            spike_speed_mbps: None,
            spike_window_mb: Some(500.0),
            retention_days: 90,
        }));
        roundtrip(&Command::SetMonthlyQuota { gb: 100.0 });
        roundtrip(&Command::SetAppCap { name: "app".into(), daily_gb: 2.5 });
        roundtrip(&Command::SetSpikeThresholds { speed_mbps: 10.0, window_mb: 500.0 });
        roundtrip(&Command::GetSettings);
    }

    #[test]
    fn connections_event_roundtrips() {
        roundtrip(&Event::Connections(vec![ConnectionInfo {
            pid: 4242,
            name: "firefox".into(),
            proto: "tcp".into(),
            family: "ipv4".into(),
            laddr: "192.168.1.10".into(),
            lport: 52100,
            raddr: "142.250.74.68".into(),
            rport: 443,
            state: "ESTAB".into(),
            inode: 12345,
        }]));
    }

    #[test]
    fn new_commands_roundtrip() {
        roundtrip(&Command::QueryHistory(HistoryQuery {
            since_ts_ms: 1,
            until_ts_ms: 2,
            granularity: Granularity::Month,
        }));
        roundtrip(&Command::SetRetention { days: 90 });
    }

    #[test]
    fn tags_are_stable_and_readable() {
        // The GUI string-matches nothing, but stable tags keep debugging with
        // socat sane.
        assert_eq!(
            serde_json::to_string(&Command::SetPaused(false)).unwrap(),
            r#"{"cmd":"set_paused","data":false}"#
        );
        assert_eq!(
            serde_json::to_string(&Event::Paused { paused: false }).unwrap(),
            r#"{"event":"paused","data":{"paused":false}}"#
        );
    }
}
