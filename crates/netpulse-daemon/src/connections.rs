//! Live connection table and the "close connections" action.
//!
//! Listing: parsed from `/proc/net/{tcp,tcp6,udp,udp6}` + the fd→pid scan
//! (same source as the eBPF attribution, one reader, consistent views).
//! Closing: kernel `SOCK_DESTROY` over NETLINK_SOCK_DIAG — the same
//! mechanism `ss -K` uses. Requires CAP_NET_ADMIN (the daemon has it).

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;

use netpulse_common::pod::{FAMILY_V6, PROTO_TCP, PROTO_UDP};
use netpulse_common::protocol::ConnectionInfo;

use crate::collector::ebpf::pidmap::{read_comm, read_table, scan_socket_fds};

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

pub fn tcp_state_name(state: u8, proto: u8) -> &'static str {
    if proto == PROTO_UDP {
        // /proc/net/udp reuses the TCP state slot: 0x01 connected, 0x07 idle.
        return if state == 0x01 { "CONN" } else { "UNCONN" };
    }
    match state {
        0x01 => "ESTAB",
        0x02 => "SYN_SENT",
        0x03 => "SYN_RECV",
        0x04 => "FIN_WAIT1",
        0x05 => "FIN_WAIT2",
        0x06 => "TIME_WAIT",
        0x07 => "CLOSE",
        0x08 => "CLOSE_WAIT",
        0x09 => "LAST_ACK",
        0x0A => "LISTEN",
        0x0B => "CLOSING",
        0x0C => "NEW_SYN_RECV",
        _ => "UNKNOWN",
    }
}

/// Network-order bytes → presentation string.
pub fn addr_string(v6: bool, addr: &[u8; 16]) -> String {
    if !v6 {
        std::net::Ipv4Addr::new(addr[0], addr[1], addr[2], addr[3]).to_string()
    } else {
        let mut octets = [0u8; 16];
        octets.copy_from_slice(addr);
        std::net::Ipv6Addr::from(octets).to_string()
    }
}

/// Build the full connection list. `fd_map` is the shared inode→pid scan.
pub fn list_connections(
    proc_root: &Path,
    fd_map: &HashMap<u64, u32>,
) -> io::Result<Vec<ConnectionInfo>> {
    let mut out = Vec::new();
    for (file, proto, proto_name) in [
        ("net/tcp", PROTO_TCP, "tcp"),
        ("net/tcp6", PROTO_TCP, "tcp"),
        ("net/udp", PROTO_UDP, "udp"),
        ("net/udp6", PROTO_UDP, "udp"),
    ] {
        let path = proc_root.join(file);
        if !path.exists() {
            continue;
        }
        for row in read_table(&path, proto)? {
            let Some(&pid) = fd_map.get(&row.inode) else {
                continue; // kernel-owned or exited process
            };
            let name = read_comm(proc_root, pid).unwrap_or_else(|| format!("pid-{pid}"));
            out.push(ConnectionInfo {
                pid,
                name,
                proto: proto_name.to_string(),
                family: if row.family == FAMILY_V6 { "ipv6" } else { "ipv4" }.to_string(),
                laddr: addr_string(row.family == FAMILY_V6, &row.laddr),
                lport: row.lport,
                raddr: addr_string(row.family == FAMILY_V6, &row.raddr),
                rport: row.rport,
                state: tcp_state_name(row.state, proto).to_string(),
                inode: row.inode,
            });
        }
    }
    // Stable order: pid, then protocol/port — deterministic for the GUI.
    out.sort_by(|a, b| {
        (a.pid, &a.proto, a.lport).cmp(&(b.pid, &b.proto, b.lport))
    });
    Ok(out)
}

use netpulse_common::protocol::Event;

/// Push the full connection table every 2 s.
pub async fn run_broadcaster(events: tokio::sync::broadcast::Sender<Event>) {
    let proc_root = Path::new("/proc");
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        match scan_socket_fds(proc_root) {
            Ok(fd_map) => match list_connections(proc_root, &fd_map) {
                Ok(list) => {
                    let _ = events.send(Event::Connections(list));
                }
                Err(e) => tracing::warn!(error = %e, "connection listing failed"),
            },
            Err(e) => tracing::warn!(error = %e, "fd scan for connections failed"),
        }
    }
}

// ---------------------------------------------------------------------------
// netlink SOCK_DESTROY
// ---------------------------------------------------------------------------

const NETLINK_SOCK_DIAG: libc::c_int = 4;
const SOCK_DIAG_BY_FAMILY: libc::c_int = 20;

const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const IPPROTO_TCP_U8: u8 = 6;
const IPPROTO_UDP_U8: u8 = 17;

const NLM_F_REQUEST: u16 = 1;
const NLM_F_DUMP: u16 = 0x300;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;

const NLMSGHDR_LEN: usize = 16;
/// nlmsghdr(16) + inet_diag_msg(84: 4-byte header, 4 pad, 56-byte sockid —
/// the u64 cookie forces 8-byte alignment — and 20-byte tail).
const DIAG_MSG_MIN: usize = 16 + std::mem::size_of::<InetDiagMsg>();

#[repr(C)]
struct SockDiagId {
    /// Network order.
    sport: u16,
    /// Network order.
    dport: u16,
    src: [u32; 4],
    dst: [u32; 4],
    ifindex: u32,
    cookie: [u64; 2],
}

#[repr(C)]
struct InetDiagMsg {
    family: u8,
    state: u8,
    timer: u8,
    retrans: u8,
    id: SockDiagId,
    expires: u32,
    rqueue: u32,
    wqueue: u32,
    uid: u32,
    inode: u32,
}

#[repr(C)]
struct InetDiagReqV2 {
    sdiag_family: u8,
    sdiag_protocol: u8,
    idiag_ext: u8,
    pad: u8,
    idiag_states: u32,
    id: SockDiagId,
}

#[repr(C)]
struct SockDiagReq {
    sdiag_family: u8,
    sdiag_protocol: u8,
    pad: [u8; 2],
}

#[repr(C)]
struct NlMsgHdr {
    len: u32,
    type_: u16,
    flags: u16,
    seq: u32,
    pid: u32,
}

/// One socket as returned by an inet_diag dump — everything SOCK_DESTROY
/// needs to target it precisely.
#[derive(Clone, Copy, Debug)]
pub struct DiagSock {
    pub family: u8,
    pub proto: u8,
    pub sport: u16,
    pub dport: u16,
    pub src: [u8; 16],
    pub dst: [u8; 16],
    pub ifindex: u32,
    pub cookie: [u64; 2],
    pub state: u8,
    pub inode: u64,
}

fn open_diag_socket() -> io::Result<std::os::fd::OwnedFd> {
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            NETLINK_SOCK_DIAG,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // sockaddr_nl cannot be constructed literally (libc keeps its padding
    // private), so start from zeroed memory and set the public fields.
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as u16;
    addr.nl_pid = 0; // kernel assigns
    addr.nl_groups = 0;
    let ret = unsafe {
        libc::bind(
            fd,
            (&addr as *const libc::sockaddr_nl).cast(),
            std::mem::size_of::<libc::sockaddr_nl>() as u32,
        )
    };
    if ret < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a valid open descriptor.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

fn nl_send(fd: i32, msg: &[u8]) -> io::Result<()> {
    let ret = unsafe { libc::send(fd, msg.as_ptr().cast(), msg.len(), 0) };
    if ret < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn nl_recv(fd: i32, buf: &mut [u8]) -> io::Result<usize> {
    let ret = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
    if ret < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ret as usize)
}

/// Dump every inet socket (TCP+UDP, v4+v6), returning those whose inode is
/// in `want`.
pub fn diag_dump_for_inodes(want: &HashMap<u64, ()>) -> io::Result<Vec<DiagSock>> {
    let fd = open_diag_socket()?;
    let seq = 1u32;
    let mut out = Vec::new();

    for (family, proto) in [
        (AF_INET, IPPROTO_TCP_U8),
        (AF_INET6, IPPROTO_TCP_U8),
        (AF_INET, IPPROTO_UDP_U8),
        (AF_INET6, IPPROTO_UDP_U8),
    ] {
        let mut msg = vec![0u8; NLMSGHDR_LEN + 4];
        let hdr = NlMsgHdr {
            len: (msg.len()) as u32,
            type_: SOCK_DIAG_BY_FAMILY as u16,
            flags: NLM_F_REQUEST | NLM_F_DUMP,
            seq,
            pid: 0,
        };
        unsafe { msg.as_mut_ptr().cast::<NlMsgHdr>().write(hdr) };
        let req = SockDiagReq { sdiag_family: family, sdiag_protocol: proto, pad: [0; 2] };
        unsafe { msg[NLMSGHDR_LEN..].as_mut_ptr().cast::<SockDiagReq>().write(req) };
        nl_send(fd.as_raw_fd(), &msg)?;

        // Read until NLMSG_DONE for this dump.
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = nl_recv(fd.as_raw_fd(), &mut buf)?;
            let mut off = 0usize;
            let mut done = false;
            while off + NLMSGHDR_LEN <= n {
                let hdr = unsafe { buf[off..].as_ptr().cast::<NlMsgHdr>().read() };
                if hdr.len == 0 || off + hdr.len as usize > n {
                    break; // malformed tail
                }
                let total = hdr.len as usize;
                let payload = &buf[off + NLMSGHDR_LEN..off + total];
                match hdr.type_ {
                    t if t == SOCK_DIAG_BY_FAMILY as u16
                        && payload.len() >= DIAG_MSG_MIN - NLMSGHDR_LEN =>
                    {
                        let m = unsafe {
                            payload.as_ptr().cast::<InetDiagMsg>().read()
                        };
                        if want.contains_key(&(m.inode as u64)) {
                            let mut src = [0u8; 16];
                            let mut dst = [0u8; 16];
                            for i in 0..4 {
                                // Fields are raw LE-interpreted memory; to_le_bytes
                                // recovers the kernel's network-order octets.
                                src[i * 4..(i + 1) * 4]
                                    .copy_from_slice(&m.id.src[i].to_le_bytes());
                                dst[i * 4..(i + 1) * 4]
                                    .copy_from_slice(&m.id.dst[i].to_le_bytes());
                            }
                            out.push(DiagSock {
                                family: m.family,
                                proto,
                                sport: m.id.sport.swap_bytes(),
                                dport: m.id.dport.swap_bytes(),
                                src,
                                dst,
                                ifindex: m.id.ifindex,
                                cookie: m.id.cookie,
                                state: m.state,
                                inode: m.inode as u64,
                            });
                        }
                    }
                    t if t == NLMSG_ERROR => {
                        // nlmsgerr: i32 error; -EBUSY etc. — treat as end
                        done = true;
                    }
                    t if t == NLMSG_DONE => {
                        done = true;
                    }
                    _ => {}
                }
                off += (total + 3) & !3; // NLMSG_NEXT alignment
            }
            if done {
                break;
            }
        }
    }
    Ok(out)
}

/// Destroy one socket via SOCK_DESTROY. Returns true when the kernel
/// confirmed the destroy.
pub fn sock_destroy(sock: &DiagSock) -> io::Result<bool> {
    let fd = open_diag_socket()?;
    let req = InetDiagReqV2 {
        sdiag_family: sock.family,
        sdiag_protocol: sock.proto,
        idiag_ext: 0,
        pad: 0,
        idiag_states: 1u32 << sock.state,
        id: SockDiagId {
            sport: sock.sport.swap_bytes(),
            dport: sock.dport.swap_bytes(),
            src: be_words(&sock.src),
            dst: be_words(&sock.dst),
            ifindex: sock.ifindex,
            cookie: sock.cookie,
        },
    };
    let mut msg = vec![0u8; NLMSGHDR_LEN + std::mem::size_of::<InetDiagReqV2>()];
    let hdr = NlMsgHdr {
        len: msg.len() as u32,
        type_: SOCK_DIAG_BY_FAMILY as u16,
        flags: NLM_F_REQUEST,
        seq: 2,
        pid: 0,
    };
    unsafe { msg.as_mut_ptr().cast::<NlMsgHdr>().write(hdr) };
    unsafe { msg[NLMSGHDR_LEN..].as_mut_ptr().cast::<InetDiagReqV2>().write(req) };
    nl_send(fd.as_raw_fd(), &msg)?;

    let mut buf = [0u8; 1024];
    let n = nl_recv(fd.as_raw_fd(), &mut buf)?;
    if n >= NLMSGHDR_LEN + 8 {
        let hdr = unsafe { buf.as_ptr().cast::<NlMsgHdr>().read() };
        if hdr.type_ == NLMSG_ERROR {
            // nlmsgerr { error: i32, msg } — 0 means success.
            let err = i32::from_ne_bytes([buf[16], buf[17], buf[18], buf[19]]);
            return Ok(err == 0);
        }
    }
    Ok(false)
}

fn be_words(bytes: &[u8; 16]) -> [u32; 4] {
    let mut w = [0u32; 4];
    for i in 0..4 {
        w[i] = u32::from_be_bytes([
            bytes[i * 4],
            bytes[i * 4 + 1],
            bytes[i * 4 + 2],
            bytes[i * 4 + 3],
        ]);
    }
    w
}

/// Close every socket owned by `pid`. Returns the number destroyed.
pub fn close_process_sockets(pid: u32, proc_root: &Path) -> io::Result<usize> {
    let fd_map = scan_socket_fds(proc_root)?;
    let want: HashMap<u64, ()> = fd_map
        .iter()
        .filter(|&(_, &p)| p == pid)
        .map(|(&inode, _)| (inode, ()))
        .collect();
    if want.is_empty() {
        return Ok(0);
    }
    let socks = diag_dump_for_inodes(&want)?;
    let mut destroyed = 0;
    for s in &socks {
        match sock_destroy(s) {
            Ok(true) => destroyed += 1,
            Ok(false) => {}
            Err(e) => tracing::debug!(inode = s.inode, error = %e, "destroy failed"),
        }
    }
    Ok(destroyed)
}

// ---------------------------------------------------------------------------
// parse helpers for tests
// ---------------------------------------------------------------------------

/// Parse one inet_diag_msg from raw bytes (little-endian host layout), for
/// tests and potential reuse.
#[cfg(test)]
pub fn parse_diag_msg(payload: &[u8]) -> Option<DiagSock> {
    if payload.len() < DIAG_MSG_MIN - NLMSGHDR_LEN {
        return None;
    }
    let m = unsafe { payload.as_ptr().cast::<InetDiagMsg>().read_unaligned() };
    let mut src = [0u8; 16];
    let mut dst = [0u8; 16];
    for i in 0..4 {
        src[i * 4..(i + 1) * 4].copy_from_slice(&m.id.src[i].to_le_bytes());
        dst[i * 4..(i + 1) * 4].copy_from_slice(&m.id.dst[i].to_le_bytes());
    }
    Some(DiagSock {
        family: m.family,
        proto: 0,
        sport: m.id.sport.swap_bytes(),
        dport: m.id.dport.swap_bytes(),
        src,
        dst,
        ifindex: m.id.ifindex,
        cookie: m.id.cookie,
        state: m.state,
        inode: m.inode as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::ebpf::pidmap::parse_proc_net_line;
    use netpulse_common::pod::PROTO_TCP;

    #[test]
    fn tcp_state_names_match_kernel_constants() {
        assert_eq!(tcp_state_name(0x01, 6), "ESTAB");
        assert_eq!(tcp_state_name(0x0A, 6), "LISTEN");
        assert_eq!(tcp_state_name(0x06, 6), "TIME_WAIT");
        // proto parameter uses the pod constants (0=tcp, 1=udp)
        assert_eq!(tcp_state_name(0x01, PROTO_UDP), "CONN");
        assert_eq!(tcp_state_name(0x07, PROTO_UDP), "UNCONN");
        assert_eq!(tcp_state_name(0xFF, 6), "UNKNOWN");
    }

    #[test]
    fn addr_strings_render_correctly() {
        let mut v4 = [0u8; 16];
        v4[..4].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(addr_string(false, &v4), "127.0.0.1");
        let mut v6 = [0u8; 16];
        v6[15] = 1;
        assert_eq!(addr_string(true, &v6), "::1");
    }

    #[test]
    fn listing_joins_proc_tables_with_fd_map() {
        // Use the live /proc: results are environment-dependent, so only
        // assert structural consistency (no panic, pids plausible).
        let fd_map = scan_socket_fds(Path::new("/proc")).unwrap();
        let list = list_connections(Path::new("/proc"), &fd_map).unwrap();
        for c in &list {
            assert!(c.proto == "tcp" || c.proto == "udp");
            assert!(c.pid > 0);
            assert!(!c.name.is_empty());
            assert!(!c.state.is_empty());
        }
    }

    #[test]
    fn diag_msg_parse_roundtrip() {
        // Build a synthetic inet_diag_msg (84 bytes): ESTAB v4
        // 127.0.0.1:52100 → 1.2.3.4:443. Layout: header 0..4, pad 4..8,
        // sockid 8..64, tail 64..84, inode at 80.
        assert_eq!(std::mem::size_of::<InetDiagMsg>(), 88); // 84 + tail padding
        let mut payload = [0u8; 88];
        payload[0] = AF_INET; // family
        payload[1] = 0x01; // state ESTAB
        payload[8..10].copy_from_slice(&52100u16.to_be_bytes()); // sport (be)
        payload[10..12].copy_from_slice(&443u16.to_be_bytes()); // dport (be)
        payload[12..16].copy_from_slice(&[127, 0, 0, 1]); // src word 0
        payload[28..32].copy_from_slice(&[1, 2, 3, 4]); // dst word 0
        payload[80..84].copy_from_slice(&1234u32.to_le_bytes()); // inode
        let sock = parse_diag_msg(&payload).unwrap();
        assert_eq!(sock.sport, 52100);
        assert_eq!(sock.dport, 443);
        assert_eq!(&sock.src[..4], &[127, 0, 0, 1]);
        assert_eq!(&sock.dst[..4], &[1, 2, 3, 4]);
        assert_eq!(sock.inode, 1234);
        assert_eq!(sock.state, 0x01);
        // and the reused field accessor path stays consistent
        let row = parse_proc_net_line(
            "   0: 0100007F:CB84 01020304:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 1234 1",
            PROTO_TCP,
        )
        .unwrap();
        assert_eq!(row.lport, 52100);
        assert_eq!(row.rport, 443);
    }

    #[test]
    fn be_words_conversion() {
        let mut b = [0u8; 16];
        b[..4].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(be_words(&b)[0], u32::from_be_bytes([127, 0, 0, 1]));
    }
}
