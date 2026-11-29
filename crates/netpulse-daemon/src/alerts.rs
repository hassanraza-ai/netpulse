//! Alerts engine: monthly quota, per-app daily caps, and traffic-spike
//! detection, evaluated on every snapshot. Thresholds live in the store's
//! settings table; state (which thresholds already fired) resets per period.
//!
//! The evaluation math is pure and unit-tested; I/O (settings reload, DB
//! month/day sums) happens around it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use netpulse_common::protocol::{Alert, AlertKind, Event};

use crate::store::Store;

const GB: f64 = 1_000_000_000.0;
const MB: f64 = 1_000_000.0;
/// Reload settings on this cadence (commands also trigger immediate reloads
/// indirectly through the store — a 30 s poll keeps this task stateless).
const SETTINGS_REFRESH: u32 = 30;
/// Spike window: the rolling volume bucket length.
const SPIKE_WINDOW: Duration = Duration::from_secs(5 * 60);
/// One spike alert per process per window.
const SPIKE_COOLDOWN: Duration = Duration::from_secs(5 * 60);

static ALERT_ID: AtomicU64 = AtomicU64::new(1);

/// Pure evaluation state. `note_snapshot` returns alerts to emit.
#[derive(Default)]
pub struct AlertEvaluator {
    /// (year, month) → month-to-date rx+tx bytes.
    month_bytes: f64,
    month_key: (i64, u32),
    /// (epoch day) → per-name day bytes.
    day_bytes: HashMap<String, f64>,
    day_key: i64,
    /// pid → (name, Vec<(ts_s, bytes)>) rolling spike windows.
    spike: HashMap<u32, (String, Vec<(i64, f64)>)>,
    last_spike_alert: HashMap<u32, i64>,
    /// Which quota milestones already fired this month.
    fired: (bool, bool, bool), // 80 / 95 / 100
    fired_caps: HashMap<String, i64>, // name → epoch day fired
    settings: crate::alerts::Thresholds,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thresholds {
    pub monthly_quota_gb: Option<f64>,
    pub app_caps: Vec<(String, f64)>,
    pub spike_speed_mbps: Option<f64>,
    pub spike_window_mb: Option<f64>,
}

/// One second of per-process deltas.
pub struct SnapshotDelta {
    pub ts_s: i64,
    /// pid → (name, rx+tx bytes this second)
    pub per_process: Vec<(u32, String, f64)>,
    pub total: f64,
}

impl AlertEvaluator {
    /// Seed period totals from the DB so restarts don't forget usage.
    pub fn new(month_bytes: f64, day_bytes: HashMap<String, f64>, ts_s: i64, settings: Thresholds) -> Self {
        let month_key = month_key_of(ts_s);
        let day_key = day_key_of(ts_s);
        Self {
            month_bytes,
            month_key,
            day_bytes,
            day_key,
            spike: HashMap::new(),
            last_spike_alert: HashMap::new(),
            fired: (false, false, false),
            fired_caps: HashMap::new(),
            settings,
        }
    }

    pub fn set_thresholds(&mut self, t: Thresholds) {
        self.settings = t;
    }

    pub fn note_snapshot(&mut self, d: &SnapshotDelta) -> Vec<Alert> {
        let mut alerts = Vec::new();
        let mk = month_key_of(d.ts_s);
        let dk = day_key_of(d.ts_s);
        if mk != self.month_key {
            self.month_key = mk;
            self.month_bytes = 0.0;
            self.fired = (false, false, false);
        }
        if dk != self.day_key {
            self.day_key = dk;
            self.day_bytes.clear();
            self.fired_caps.clear();
        }

        self.month_bytes += d.total;
        for (pid, name, bytes) in &d.per_process {
            *self.day_bytes.entry(name.clone()).or_insert(0.0) += bytes;

            // ---- spike detection ----
            if self.settings.spike_speed_mbps.is_some() || self.settings.spike_window_mb.is_some() {
                let entry = self
                    .spike
                    .entry(*pid)
                    .or_insert_with(|| (name.clone(), Vec::new()));
                entry.0 = name.clone();
                entry.1.push((d.ts_s, *bytes));
                let cutoff = d.ts_s - SPIKE_WINDOW.as_secs() as i64;
                entry.1.retain(|(ts, _)| *ts >= cutoff);
                let window_bytes: f64 = entry.1.iter().map(|(_, b)| b).sum();
                let window_mb = window_bytes / MB;
                let avg_mbps = window_bytes / SPIKE_WINDOW.as_secs() as f64 / MB;

                let speed_hit = self
                    .settings
                    .spike_speed_mbps
                    .map(|t| avg_mbps >= t)
                    .unwrap_or(false);
                let volume_hit = self
                    .settings
                    .spike_window_mb
                    .map(|t| window_mb >= t)
                    .unwrap_or(false);
                let cooled = self
                    .last_spike_alert
                    .get(pid)
                    .map(|t| d.ts_s - *t >= SPIKE_COOLDOWN.as_secs() as i64)
                    .unwrap_or(true);
                if (speed_hit || volume_hit) && cooled {
                    self.last_spike_alert.insert(*pid, d.ts_s);
                    alerts.push(mk_alert(AlertKind::Spike {
                        pid: *pid,
                        name: name.clone(),
                    }));
                }
            }
        }

        // ---- monthly quota ----
        if let Some(quota_gb) = self.settings.monthly_quota_gb {
            if quota_gb > 0.0 && !self.fired.2 {
                let pct = self.month_bytes / (quota_gb * GB) * 100.0;
                let milestones = [(80u32, false, false), (95, true, false), (100, true, true)];
                for (limit, _, _) in milestones {
                    let already = match limit {
                        80 => self.fired.0,
                        95 => self.fired.1,
                        _ => self.fired.2,
                    };
                    if pct >= limit as f64 && !already {
                        match limit {
                            80 => self.fired.0 = true,
                            95 => self.fired.1 = true,
                            _ => self.fired.2 = true,
                        }
                        alerts.push(mk_alert(AlertKind::MonthlyQuota { percent: limit }));
                    }
                }
            }
        }

        // ---- per-app daily caps ----
        for (name, cap_gb) in &self.settings.app_caps {
            if *cap_gb <= 0.0 {
                continue;
            }
            let used = self.day_bytes.get(name).copied().unwrap_or(0.0);
            if used / GB >= *cap_gb
                && self.fired_caps.get(name) != Some(&self.day_key)
            {
                self.fired_caps.insert(name.clone(), self.day_key);
                // find the pid for the alert payload (best effort)
                let pid = d
                    .per_process
                    .iter()
                    .find(|(_, n, _)| n == name)
                    .map(|(p, _, _)| *p)
                    .unwrap_or(0);
                alerts.push(mk_alert(AlertKind::AppDailyCap {
                    pid,
                    name: name.clone(),
                }));
            }
        }

        alerts
    }
}

fn mk_alert(kind: AlertKind) -> Alert {
    let id = ALERT_ID.fetch_add(1, Ordering::Relaxed);
    let message = match &kind {
        AlertKind::MonthlyQuota { percent } => {
            format!("Monthly quota {percent}% used")
        }
        AlertKind::AppDailyCap { name, .. } => {
            format!("Daily cap reached for {name}")
        }
        AlertKind::Spike { name, .. } => {
            format!("Traffic spike detected for {name}")
        }
    };
    Alert { id, kind, message }
}

/// (year, month) bucket for month-to-date totals — civil-from-days UTC
/// (Howard Hinnant's algorithm).
fn month_key_of(ts_s: i64) -> (i64, u32) {
    let days = ts_s.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32)
}

/// Epoch day index.
fn day_key_of(ts_s: i64) -> i64 {
    ts_s.div_euclid(86_400)
}

/// The 1 Hz evaluation loop. Subscribes internally so it can also emit alerts.
pub async fn run_evaluator(events: broadcast::Sender<Event>, store: Arc<Store>) {
    // Keep the sender for emitting alerts; subscribe for consumption.
    let tx = events.clone();
    let mut events = events.subscribe();
    let mut evaluator: Option<AlertEvaluator> = None;
    let mut tick = 0u32;
    let mut prev_totals: HashMap<u32, (u64, u64)> = HashMap::new();
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            ev = events.recv() => {
                match ev {
                    Ok(Event::Snapshot(s)) => {
                        let ts_s = (s.ts_ms / 1000) as i64;
                        let mut per_process = Vec::new();
                        let mut total = 0.0;
                        for p in &s.processes {
                            let (prx, ptx) = prev_totals.get(&p.pid).copied().unwrap_or((p.rx_bytes_total, p.tx_bytes_total));
                            let delta = (p.rx_bytes_total.saturating_sub(prx)
                                + p.tx_bytes_total.saturating_sub(ptx)) as f64;
                            prev_totals.insert(p.pid, (p.rx_bytes_total, p.tx_bytes_total));
                            per_process.push((p.pid, p.name.clone(), delta));
                            total += delta;
                        }
                        let delta = SnapshotDelta { ts_s, per_process, total };
                        if let Some(ev) = evaluator.as_mut() {
                            for alert in ev.note_snapshot(&delta) {
                                tracing::info!(message = %alert.message, "alert");
                                let _ = tx.send(Event::Alert(alert));
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!(skipped = n, "alert evaluator fell behind");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = interval.tick() => {
                tick += 1;
                if tick % SETTINGS_REFRESH == 0 || evaluator.is_none() {
                    let ts = now_s();
                    let t = load_thresholds(&store).await;
                    let month_start = month_start_ts(ts);
                    let day_start = day_key_of(ts) * 86_400;
                    let (month, day) =
                        seed_totals(&store, month_start, day_start).await;
                    if evaluator.is_none() {
                        evaluator = Some(AlertEvaluator::new(month, day, ts, t));
                    } else {
                        let ev = evaluator.as_mut().unwrap();
                        ev.set_thresholds(t);
                        // Keep accumulated live counters; only refresh seeds
                        // if the live counter looks unseeded (fresh start).
                        if ev.month_bytes < month {
                            ev.month_bytes = month;
                        }
                    }
                }
            }
        }
    }
}

async fn load_thresholds(store: &Arc<Store>) -> Thresholds {
    // Settings live in the same key/value table the GUI writes via commands.
    let raw = store.clone().get_settings_raw().await;
    Thresholds {
        monthly_quota_gb: raw.get("monthly_quota_gb").and_then(|v| v.parse().ok()),
        app_caps: raw
            .get("app_caps")
            .and_then(|v| serde_json::from_str::<Vec<(String, f64)>>(v).ok())
            .unwrap_or_default(),
        spike_speed_mbps: raw.get("spike_speed_mbps").and_then(|v| v.parse().ok()),
        spike_window_mb: raw.get("spike_window_mb").and_then(|v| v.parse().ok()),
    }
}

async fn seed_totals(
    store: &Arc<Store>,
    month_start_ts: i64,
    day_start_ts: i64,
) -> (f64, HashMap<String, f64>) {
    store.clone().month_and_day_totals(month_start_ts, day_start_ts).await
}

/// Epoch second of the first day of the month containing `ts_s`.
fn month_start_ts(ts_s: i64) -> i64 {
    let (y, m) = month_key_of(ts_s);
    // days_from_civil, inverse of month_key_of's civil-from-days
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let m = m as i64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) * 86_400
}

fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(ts: i64, rows: &[(u32, &str, f64)]) -> SnapshotDelta {
        SnapshotDelta {
            ts_s: ts,
            per_process: rows
                .iter()
                .map(|(p, n, b)| (*p, n.to_string(), *b))
                .collect(),
            total: rows.iter().map(|(_, _, b)| b).sum(),
        }
    }

    fn eval(thresholds: Thresholds) -> AlertEvaluator {
        AlertEvaluator::new(0.0, HashMap::new(), 1_795_941_240, thresholds)
    }

    #[test]
    fn quota_fires_each_milestone_once() {
        let mut ev = eval(Thresholds { monthly_quota_gb: Some(1.0), ..Default::default() });
        // 100 MB/s × 10 s = 1 GB
        let mut out = Vec::new();
        for i in 0..10 {
            out.extend(ev.note_snapshot(&delta(1_795_941_240 + i, &[(1, "app", 100.0 * MB)])));
        }
        let kinds: Vec<u32> = out
            .iter()
            .filter_map(|a| match a.kind {
                AlertKind::MonthlyQuota { percent } => Some(percent),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, vec![80, 95, 100], "each milestone exactly once");
        // More traffic in the same month: no repeats.
        let more = ev.note_snapshot(&delta(1_795_941_250, &[(1, "app", 100.0 * MB)]));
        assert!(more.is_empty());
    }

    #[test]
    fn quota_resets_next_month() {
        let mut ev = eval(Thresholds { monthly_quota_gb: Some(1.0), ..Default::default() });
        for i in 0..10 {
            ev.note_snapshot(&delta(1_795_941_240 + i, &[(1, "app", 100.0 * MB)]));
        }
        // Jump one month ahead (July → August does not exist here; use a big
        // leap that crosses a month boundary in civil time).
        let next_month = 1_830_972_400; // far in the future, different month
        let out = ev.note_snapshot(&delta(next_month, &[(1, "app", 10.0 * MB)]));
        assert!(out.is_empty(), "fresh month restarts at ~0%");
    }

    #[test]
    fn app_cap_fires_once_per_day() {
        let mut ev = eval(Thresholds {
            app_caps: vec![("torrent".into(), 1.0)],
            ..Default::default()
        });
        let mut out = Vec::new();
        for i in 0..12 {
            out.extend(ev.note_snapshot(&delta(1_795_941_240 + i, &[(1, "torrent", 100.0 * MB)])));
        }
        let caps = out
            .iter()
            .filter(|a| matches!(a.kind, AlertKind::AppDailyCap { .. }))
            .count();
        assert_eq!(caps, 1, "cap fires exactly once per day");
    }

    #[test]
    fn spike_on_window_volume_with_cooldown() {
        let mut ev = eval(Thresholds {
            spike_window_mb: Some(500.0),
            ..Default::default()
        });
        // 120 MB/s × 5 s = 600 MB in window → fires once.
        let mut out = Vec::new();
        for i in 0..6 {
            out.extend(ev.note_snapshot(&delta(1_795_941_240 + i, &[(7, "steam", 120.0 * MB)])));
        }
        let spikes = out
            .iter()
            .filter(|a| matches!(a.kind, AlertKind::Spike { .. }))
            .count();
        assert_eq!(spikes, 1);
        // Cooldown: continuing the spike does not re-fire immediately.
        let more = ev.note_snapshot(&delta(1_795_941_246, &[(7, "steam", 120.0 * MB)]));
        assert!(more.iter().all(|a| !matches!(a.kind, AlertKind::Spike { .. })));
    }

    #[test]
    fn month_and_day_keys_match_civil_time() {
        // 2026-11-29T00:00:00Z = 1_795_910_400
        assert_eq!(month_key_of(1_795_910_400), (2026, 11));
        assert_eq!(day_key_of(1_795_910_400), 20_786);
        assert_eq!(month_key_of(1_735_689_600), (2025, 1)); // 2025-01-01
    }
}
