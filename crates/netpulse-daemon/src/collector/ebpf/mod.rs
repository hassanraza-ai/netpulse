//! eBPF-backed collector: loads the tc classifiers, attaches them to every
//! interface, and turns kernel flow counters into per-process samples.
//!
//! Privilege note: attaching needs CAP_BPF + CAP_PERFMON + CAP_NET_ADMIN
//! (or root). `try_create` returns a clean error when privileges are
//! missing; main.rs falls back to the mock collector with a warning.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use aya::maps::{HashMap as AyaHashMap, MapData};
use aya::programs::tc::{self, SchedClassifier, TcAttachType};
use aya::Ebpf;
use netpulse_common::pod::{FlowKey, DIRECTION_INGRESS};

use super::{Collector, IfSample, ProcSample, Sample};
use pidmap::{read_comm, scan_socket_fds, SocketTable};

pub mod pidmap;

/// Default location of the compiled eBPF object (dev layout, repo-relative).
pub const OBJECT_PATH_DEFAULT: &str =
    "crates/netpulse-ebpf/target/bpfel-unknown-none/release/netpulse-ebpf";

const FLOW_MAP: &str = "FLOWS";
const PROGRAMS: [(&str, TcAttachType); 2] = [
    ("netpulse_egress", TcAttachType::Egress),
    ("netpulse_ingress", TcAttachType::Ingress),
];

/// Flows idle longer than this are dropped from the kernel map.
const FLOW_STALE_AFTER: Duration = Duration::from_secs(60);
/// How often procfs tables are re-read.
const TABLE_REFRESH: Duration = Duration::from_secs(2);
/// pid_cache TTL.
const PID_TTL: Duration = Duration::from_secs(30);
/// New interfaces are picked up on this cadence (VPN tunnels appearing late).
const IFACE_REFRESH: Duration = Duration::from_secs(15);

/// Userspace mirror of the kernel map key. `repr(transparent)` keeps the
/// layout identical to `FlowKey`; the newtype only exists to implement
/// aya's `Pod` trait (orphan rule).
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct MapKey(FlowKey);

unsafe impl aya::Pod for MapKey {}

#[derive(Debug)]
struct PidTotal {
    name: String,
    rx: u64,
    tx: u64,
    last_active: Instant,
}

pub struct EbpfCollector {
    flows: AyaHashMap<MapData, MapKey, u64>,
    object_path: PathBuf,
    prev: HashMap<FlowKey, u64>,
    last_seen: HashMap<FlowKey, Instant>,
    pid_cache: HashMap<FlowKey, CachedPid>,
    socket_table: SocketTable,
    fd_map: HashMap<u64, u32>,
    pid_totals: HashMap<u32, PidTotal>,
    iface_totals: HashMap<u32, (u64, u64)>,
    iface_names: HashMap<u32, String>,
    attached: Vec<String>,
    proc_root: PathBuf,
    sys_net: PathBuf,
    last_tables: Instant,
    last_iface_check: Instant,
}

#[derive(Clone, Debug)]
struct CachedPid {
    pid: u32,
    name: String,
    cached_at: Instant,
}

impl EbpfCollector {
    /// Load the object, attach to all present interfaces (except lo), and
    /// take ownership of the FLOWS map.
    pub fn try_create(object_path: &Path) -> Result<EbpfCollector> {
        let mut bpf = Ebpf::load_file(object_path)
            .with_context(|| format!("loading eBPF object {}", object_path.display()))?;

        // A tc program is loaded ONCE; every interface attaches to the same
        // loaded program. Loading per-interface fails with AlreadyLoaded.
        let mut loaded = false;
        let mut attached = Vec::new();
        for (iface, ifindex) in interface_names(Path::new("/sys/class/net"))? {
            // lo is loopback; docker*/br-*/veth*/virbr* are container/VM
            // plumbing — container-to-internet traffic is counted once on
            // the real egress interface. None of this is "internet".
            if iface == "lo" || is_local_bridge(&iface) {
                continue;
            }
            if let Err(e) = attach_interface(&mut bpf, ifindex, &iface, !loaded) {
                // One bad interface must not kill collection on the rest.
                // {e:#} prints the full anyhow cause chain — no swallowing.
                tracing::warn!(iface = %iface, error = format!("{e:#}"), "attach failed on interface");
                continue;
            }
            loaded = true;
            attached.push(iface);
        }
        if attached.is_empty() {
            anyhow::bail!("no interfaces attached — eBPF attach failed everywhere");
        }

        let map = bpf
            .take_map(FLOW_MAP)
            .with_context(|| format!("map {FLOW_MAP} missing from object"))?;
        let flows = AyaHashMap::try_from(map)?;

        tracing::info!(interfaces = ?attached, "eBPF collector attached");
        Ok(EbpfCollector {
            flows,
            object_path: object_path.to_path_buf(),
            prev: HashMap::new(),
            last_seen: HashMap::new(),
            pid_cache: HashMap::new(),
            socket_table: SocketTable::default(),
            fd_map: HashMap::new(),
            pid_totals: HashMap::new(),
            iface_totals: HashMap::new(),
            iface_names: HashMap::new(),
            attached,
            proc_root: PathBuf::from("/proc"),
            sys_net: PathBuf::from("/sys/class/net"),
            last_tables: Instant::now() - TABLE_REFRESH,
            last_iface_check: Instant::now(),
        })
    }

    /// Re-read procfs tables (socket table + fd→pid scan + iface names).
    fn refresh_tables(&mut self) {
        self.socket_table = match SocketTable::read(&self.proc_root) {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(error = %e, "reading /proc/net tables failed");
                return;
            }
        };
        match scan_socket_fds(&self.proc_root) {
            Ok(m) => self.fd_map = m,
            Err(e) => tracing::warn!(error = %e, "scanning /proc fd sockets failed"),
        }
        if let Ok(pairs) = interface_names(&self.sys_net) {
            self.iface_names =
                pairs.into_iter().map(|(name, idx)| (idx, name)).collect();
        }
        self.last_tables = Instant::now();
    }

    /// Attach to interfaces that appeared after startup (reload the object —
    /// it was dismantled via take_map/take_program, and a reload of the
    /// single small .o is cheap).
    fn attach_new_interfaces(&mut self) {
        let current = match interface_names(&self.sys_net) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "listing interfaces failed");
                return;
            }
        };
        let known: std::collections::HashSet<&String> = self.attached.iter().collect();
        let new_ifaces: Vec<(String, u32)> = current
            .into_iter()
            .filter(|(name, _)| name != "lo" && !is_local_bridge(name) && !known.contains(name))
            .collect();
        if new_ifaces.is_empty() {
            return;
        }
        let mut bpf = match Ebpf::load_file(&self.object_path) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "reload for new interfaces failed");
                return;
            }
        };
        for (i, (iface, ifindex)) in new_ifaces.iter().enumerate() {
            if let Err(e) = attach_interface(&mut bpf, *ifindex, iface, i == 0) {
                tracing::warn!(iface = %iface, error = %e, "late attach failed");
            } else {
                self.attached.push(iface.clone());
                tracing::info!(iface = %iface, "eBPF attached to new interface");
            }
        }
    }

    fn resolve_pid(&mut self, key: &FlowKey, now: Instant) -> Option<(u32, String)> {
        if let Some(c) = self.pid_cache.get(key) {
            if now.duration_since(c.cached_at) < PID_TTL {
                return Some((c.pid, c.name.clone()));
            }
        }
        let inode = self
            .socket_table
            .lookup(key.proto, key.laddr, key.lport, key.raddr, key.rport)?;
        let pid = *self.fd_map.get(&inode)?;
        let name = read_comm(&self.proc_root, pid).unwrap_or_else(|| format!("pid-{pid}"));
        self.pid_cache
            .insert(*key, CachedPid { pid, name: name.clone(), cached_at: now });
        Some((pid, name))
    }
}

impl Collector for EbpfCollector {
    fn sample(&mut self) -> io::Result<Sample> {
        let now = Instant::now();

        if now.duration_since(self.last_tables) >= TABLE_REFRESH {
            self.refresh_tables();
        }
        if now.duration_since(self.last_iface_check) >= IFACE_REFRESH {
            self.last_iface_check = now;
            self.attach_new_interfaces();
        }

        // Snapshot the current counters, compute deltas.
        let keys: Vec<MapKey> = self.flows.keys().filter_map(|k| k.ok()).collect();
        let mut stale: Vec<FlowKey> = Vec::new();
        let mut live_bytes: u64 = 0;
        let mut live_flows: u64 = 0;
        for mk in keys {
            live_flows += 1;
            let key = mk.0;
            let curr = self
                .flows
                .get(&mk, 0)
                .map_err(|e| io::Error::other(format!("map get: {e}")))?;
            live_bytes += curr;
            let prev = self.prev.insert(key, curr).unwrap_or(0);
            let delta = curr.saturating_sub(prev);
            if delta == 0 {
                let last = self.last_seen.get(&key).copied();
                let idle_since = last.unwrap_or(now);
                if now.duration_since(idle_since) > FLOW_STALE_AFTER {
                    stale.push(key);
                }
                continue;
            }
            self.last_seen.insert(key, now);

            let rx_delta = u64::from(key.direction == DIRECTION_INGRESS) * delta;
            let tx_delta = delta - rx_delta;

            let iface = self.iface_totals.entry(key.ifindex).or_default();
            iface.0 += rx_delta;
            iface.1 += tx_delta;

            let resolved = self.resolve_pid(&key, now);
            let (pid, name) = resolved.unwrap_or_else(|| (0, "(unknown)".to_string()));
            let total = self.pid_totals.entry(pid).or_insert_with(|| PidTotal {
                name,
                rx: 0,
                tx: 0,
                last_active: now,
            });
            total.rx += rx_delta;
            total.tx += tx_delta;
            total.last_active = now;
        }

        tracing::debug!(
            flows = live_flows,
            bytes_total = live_bytes,
            "ebpf sample read"
        );

        // Drop stale flows from the kernel map and our mirrors.
        for key in stale {
            self.prev.remove(&key);
            self.last_seen.remove(&key);
            self.pid_cache.remove(&key);
            let _ = self.flows.remove(&MapKey(key));
        }

        Ok(Sample {
            ts: std::time::SystemTime::now(),
            procs: self
                .pid_totals
                .iter()
                .map(|(pid, t)| ProcSample {
                    pid: *pid,
                    name: t.name.clone(),
                    rx_total: t.rx,
                    tx_total: t.tx,
                })
                .collect(),
            ifaces: self
                .iface_totals
                .iter()
                .map(|(ifindex, (rx, tx))| IfSample {
                    ifindex: *ifindex,
                    name: self.iface_names.get(ifindex).cloned().unwrap_or_default(),
                    rx_total: *rx,
                    tx_total: *tx,
                })
                .collect(),
        })
    }
}

/// Does any error in the source chain carry EEXIST?
fn chain_has_eexist(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if err
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.raw_os_error() == Some(libc::EEXIST))
        {
            return true;
        }
        cur = err.source();
    }
    false
}

/// Container/VM virtual bridges — never "internet" interfaces.
fn is_local_bridge(name: &str) -> bool {
    name.starts_with("docker")
        || name.starts_with("br-")
        || name.starts_with("veth")
        || name.starts_with("virbr")
}

fn attach_interface(
    bpf: &mut Ebpf,
    ifindex: u32,
    iface: &str,
    load_once: bool,
) -> Result<()> {
    // clsact qdiscs persist on interfaces across daemon restarts — EEXIST
    // from a previous run is the happy path, not an error. aya wraps the
    // errno in a netlink error variant, so walk the whole source chain
    // instead of matching one variant shape.
    if let Err(e) = tc::qdisc_add_clsact(ifindex) {
        if !chain_has_eexist(&e) {
            return Err(e).with_context(|| format!("clsact qdisc on {iface}"));
        }
    }
    for (name, attach_type) in PROGRAMS {
        let program = bpf
            .program_mut(name)
            .with_context(|| format!("program {name} missing"))?;
        let tc_prog: &mut SchedClassifier = program.try_into()?;
        if load_once {
            tc_prog.load()?;
        }
        tc_prog.attach(ifindex, attach_type)?;
    }
    Ok(())
}

fn interface_names(sys_net: &Path) -> io::Result<Vec<(String, u32)>> {
    let mut pairs = Vec::new();
    for name in std::fs::read_dir(sys_net)?.flatten() {
        let path = name.path().join("ifindex");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(idx) = raw.trim().parse::<u32>() {
                pairs.push((name.file_name().to_string_lossy().into_owned(), idx));
            }
        }
    }
    Ok(pairs)
}
