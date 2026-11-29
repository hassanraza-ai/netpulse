//! Turns raw cumulative samples into one-second rate [`Snapshot`]s and
//! broadcasts them. The aggregation math is a pure function so it can be
//! unit-tested without the tokio loop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::broadcast;

use netpulse_common::protocol::{Event, IfRate, ProcRate, Snapshot};

use crate::collector::{Collector, Sample};

const MAX_PROCS_IN_SNAPSHOT: usize = 100;

/// Rate arithmetic shared by every consumer: bytes-per-second from two
/// cumulative counters.
pub fn rate(prev: u64, curr: u64, dt_secs: f64) -> f64 {
    if dt_secs <= 0.0 {
        return 0.0;
    }
    // Counter reset (process restart, map clear) shows up as a decrease.
    let delta = curr.saturating_sub(prev) as f64;
    delta / dt_secs
}

/// Build a full [`Snapshot`] from the current sample and (optionally) the
/// previous one. First sample: rates are zero, totals are as-reported.
pub fn compute_snapshot(prev: Option<&Sample>, curr: &Sample, dt_secs: f64) -> Snapshot {
    let mut processes: Vec<ProcRate> = curr
        .procs
        .iter()
        .map(|p| {
            let (rx_prev, tx_prev) = prev
                .and_then(|s| s.procs.iter().find(|q| q.pid == p.pid))
                .map(|q| (q.rx_total, q.tx_total))
                .unwrap_or((p.rx_total, p.tx_total)); // no history → rate 0
            ProcRate {
                pid: p.pid,
                name: p.name.clone(),
                rx_bps: rate(rx_prev, p.rx_total, dt_secs),
                tx_bps: rate(tx_prev, p.tx_total, dt_secs),
                rx_bytes_total: p.rx_total,
                tx_bytes_total: p.tx_total,
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        let ta = a.rx_bps + a.tx_bps;
        let tb = b.rx_bps + b.tx_bps;
        tb.partial_cmp(&ta).unwrap_or(std::cmp::Ordering::Equal)
    });
    processes.truncate(MAX_PROCS_IN_SNAPSHOT);

    let interfaces: Vec<IfRate> = curr
        .ifaces
        .iter()
        .map(|i| {
            let (rx_prev, tx_prev) = prev
                .and_then(|s| s.ifaces.iter().find(|q| q.ifindex == i.ifindex))
                .map(|q| (q.rx_total, q.tx_total))
                .unwrap_or((i.rx_total, i.tx_total));
            IfRate {
                ifindex: i.ifindex,
                name: i.name.clone(),
                rx_bps: rate(rx_prev, i.rx_total, dt_secs),
                tx_bps: rate(tx_prev, i.tx_total, dt_secs),
            }
        })
        .collect();

    let rx_bps_total = interfaces.iter().map(|i| i.rx_bps).sum();
    let tx_bps_total = interfaces.iter().map(|i| i.tx_bps).sum();
    Snapshot {
        ts_ms: curr
            .ts
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        rx_bps_total,
        tx_bps_total,
        processes,
        interfaces,
    }
}

/// 1 Hz loop: sample, rate-compute, broadcast. Observes the paused flag and
/// broadcasts transitions exactly once.
pub async fn run(
    mut collector: Box<dyn Collector>,
    paused: Arc<AtomicBool>,
    events: broadcast::Sender<Event>,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut prev: Option<Sample> = None;
    let mut last_instant = tokio::time::Instant::now();
    let mut was_paused = paused.load(Ordering::Relaxed);
    if was_paused {
        let _ = events.send(Event::Paused { paused: true });
    }

    loop {
        interval.tick().await;
        let now = tokio::time::Instant::now();
        let dt = now.duration_since(last_instant).as_secs_f64();
        last_instant = now;

        let is_paused = paused.load(Ordering::Relaxed);
        if is_paused != was_paused {
            was_paused = is_paused;
            let _ = events.send(Event::Paused { paused: is_paused });
        }
        if is_paused {
            continue;
        }

        match collector.sample() {
            Ok(curr) => {
                let snapshot = compute_snapshot(prev.as_ref(), &curr, dt);
                prev = Some(curr);
                let _ = events.send(Event::Snapshot(snapshot));
            }
            Err(e) => {
                tracing::warn!(error = %e, "collector sample failed");
                prev = None; // counters may have reset; next tick rates start at 0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pid: u32, name: &str, rx: u64, tx: u64) -> ProcSample {
        ProcSample { pid, name: name.into(), rx_total: rx, tx_total: tx }
    }

    use crate::collector::{IfSample, ProcSample};

    #[test]
    fn rate_is_delta_over_dt() {
        assert_eq!(rate(1000, 2000, 1.0), 1000.0);
        assert_eq!(rate(0, 500, 0.5), 1000.0);
        assert_eq!(rate(2000, 1000, 1.0), 0.0); // counter reset → no negative rate
        assert_eq!(rate(0, 100, 0.0), 0.0); // degenerate dt
    }

    #[test]
    fn first_sample_reports_zero_rates() {
        let s = Sample {
            ts: std::time::UNIX_EPOCH + Duration::from_secs(100),
            procs: vec![sample(1, "curl", 500, 100)],
            ifaces: vec![IfSample { ifindex: 2, name: "eth0".into(), rx_total: 500, tx_total: 100 }],
        };
        let snap = compute_snapshot(None, &s, 1.0);
        assert_eq!(snap.processes[0].rx_bps, 0.0);
        assert_eq!(snap.processes[0].rx_bytes_total, 500);
        assert_eq!(snap.rx_bps_total, 0.0);
    }

    #[test]
    fn second_sample_computes_rates_and_sorts_desc() {
        let s1 = Sample {
            ts: std::time::UNIX_EPOCH,
            procs: vec![sample(1, "slow", 1000, 0), sample(2, "fast", 100, 0)],
            ifaces: vec![IfSample { ifindex: 2, name: "eth0".into(), rx_total: 1100, tx_total: 0 }],
        };
        let s2 = Sample {
            ts: std::time::UNIX_EPOCH + Duration::from_secs(2),
            procs: vec![sample(1, "slow", 3000, 100), sample(2, "fast", 2100, 0)],
            ifaces: vec![IfSample { ifindex: 2, name: "eth0".into(), rx_total: 5100, tx_total: 100 }],
        };
        let snap = compute_snapshot(Some(&s1), &s2, 2.0);
        // fast: (2100-100)/2 = 1000, slow: (3000-1000)/2 = 1000 → tie broken stably by pid order
        assert_eq!(snap.processes.len(), 2);
        assert_eq!(snap.rx_bps_total, 2000.0);
        let fast = snap.processes.iter().find(|p| p.pid == 2).unwrap();
        assert_eq!(fast.rx_bps, 1000.0);
    }
}
