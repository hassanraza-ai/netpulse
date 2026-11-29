//! Synthetic traffic generator used for development and tests. Produces
//! deterministic-ish per-process counters so the GUI looks alive before the
//! real eBPF collector exists (and so UI work never depends on privileges).

use std::time::SystemTime;

use super::{Collector, IfSample, ProcSample, Sample};

struct FakeProc {
    pid: u32,
    name: &'static str,
    rx_total: u64,
    tx_total: u64,
    rx_base: f64,
    rx_amp: f64,
    tx_base: f64,
    tx_amp: f64,
    phase: f64,
}

/// Linear congruential jitter — deterministic, dependency-free.
struct Lcg(u64);

impl Lcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64) // [0, 1)
    }
}

pub struct MockCollector {
    procs: Vec<FakeProc>,
    iface_rx: f64,
    iface_tx: f64,
    rng: Lcg,
    tick: u64,
}

impl MockCollector {
    pub fn new() -> Self {
        Self {
            procs: vec![
                FakeProc { pid: 1001, name: "firefox", rx_total: 0, tx_total: 0, rx_base: 80_000.0, rx_amp: 400_000.0, tx_base: 20_000.0, tx_amp: 60_000.0, phase: 0.3 },
                FakeProc { pid: 1002, name: "qbittorrent", rx_total: 0, tx_total: 0, rx_base: 2_000_000.0, rx_amp: 6_000_000.0, tx_base: 400_000.0, tx_amp: 900_000.0, phase: 1.7 },
                FakeProc { pid: 1003, name: "discord", rx_total: 0, tx_total: 0, rx_base: 30_000.0, rx_amp: 120_000.0, tx_base: 40_000.0, tx_amp: 150_000.0, phase: 4.1 },
                FakeProc { pid: 1004, name: "chrome", rx_total: 0, tx_total: 0, rx_base: 150_000.0, rx_amp: 700_000.0, tx_base: 50_000.0, tx_amp: 200_000.0, phase: 2.9 },
                FakeProc { pid: 1005, name: "steam", rx_total: 0, tx_total: 0, rx_base: 0.0, rx_amp: 0.0, tx_base: 5_000.0, tx_amp: 10_000.0, phase: 5.2 },
            ],
            iface_rx: 0.0,
            iface_tx: 0.0,
            rng: Lcg(0x5EED_1234_ABCD_0001),
            tick: 0,
        }
    }
}

/// Rate jitter for one process in one tick — a free function so it can be
/// called while `self.procs` is mutably borrowed (disjoint-field borrows are
/// fine; `&mut self` method calls are not).
fn step(rng: &mut Lcg, tick: u64, base: f64, amp: f64, phase: f64) -> f64 {
    let t = tick as f64;
    let wave = base + amp * (0.5 + 0.5 * ((t / 7.0 + phase).sin()));
    let burst = if rng.next_f64() > 0.93 { 2.5 } else { 1.0 };
    let quiet = if rng.next_f64() > 0.97 { 0.05 } else { 1.0 };
    (wave * burst * quiet).max(0.0)
}

impl Default for MockCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector for MockCollector {
    fn sample(&mut self) -> std::io::Result<Sample> {
        self.tick += 1;
        let mut total_rx = 0.0f64;
        let mut total_tx = 0.0f64;
        let mut procs = Vec::with_capacity(self.procs.len());
        for p in &mut self.procs {
            let rx_rate = step(&mut self.rng, self.tick, p.rx_base, p.rx_amp, p.phase);
            let tx_rate = step(&mut self.rng, self.tick, p.tx_base, p.tx_amp, p.phase + 2.0);
            p.rx_total += rx_rate.round() as u64;
            p.tx_total += tx_rate.round() as u64;
            total_rx += rx_rate;
            total_tx += tx_rate;
            procs.push(ProcSample {
                pid: p.pid,
                name: p.name.to_string(),
                rx_total: p.rx_total,
                tx_total: p.tx_total,
            });
        }
        // Two fake interfaces: wifi carries everything, the tunnel only the
        // torrent-shaped share (just enough to exercise UI grouping).
        self.iface_rx += total_rx;
        self.iface_tx += total_tx;
        let tunnel_share = 0.35;
        let ifaces = vec![
            IfSample {
                ifindex: 2,
                name: "wlan0".into(),
                rx_total: self.iface_rx.round() as u64,
                tx_total: self.iface_tx.round() as u64,
            },
            IfSample {
                ifindex: 11,
                name: "tun0".into(),
                rx_total: (self.iface_rx * tunnel_share).round() as u64,
                tx_total: (self.iface_tx * tunnel_share).round() as u64,
            },
        ];
        Ok(Sample { ts: SystemTime::now(), procs, ifaces })
    }
}
