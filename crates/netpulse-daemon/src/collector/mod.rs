//! Raw samples produced by a [`Collector`]: cumulative byte counters, one
//! entry per process and per interface. Rates are derived downstream by the
//! aggregator, never here.

use std::time::SystemTime;

pub mod ebpf;
pub mod mock;

pub trait Collector: Send {
    /// Take one sample. Counter values are cumulative since collection start.
    fn sample(&mut self) -> std::io::Result<Sample>;
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub ts: SystemTime,
    pub procs: Vec<ProcSample>,
    pub ifaces: Vec<IfSample>,
}

#[derive(Clone, Debug)]
pub struct ProcSample {
    pub pid: u32,
    pub name: String,
    pub rx_total: u64,
    pub tx_total: u64,
}

#[derive(Clone, Debug)]
pub struct IfSample {
    pub ifindex: u32,
    pub name: String,
    pub rx_total: u64,
    pub tx_total: u64,
}
