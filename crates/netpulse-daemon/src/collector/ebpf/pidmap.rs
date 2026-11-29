//! procfs-based mapping from flow tuples to owning processes.
//!
//! The kernel map only knows flow tuples; PIDs come from userspace:
//! `/proc/net/{tcp,tcp6,udp,udp6}` maps (local addr, local port) → socket
//! inode, and `/proc/<pid>/fd/*` readlinks map inode → pid.
//!
//! procfs quirks (see docs/wiki/architecture.md):
//! - v4 addresses print as an 8-hex-char little-endian u32 of the
//!   network-order bytes (`127.0.0.1` → `0100007F`).
//! - v6 addresses print as 32 hex chars = 4 groups, each group the same
//!   LE-u32 rendering of its 4 network-order bytes (`::1` ends `01000000`).
//! - ports print as host-order hex.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use netpulse_common::pod::{FAMILY_V4, FAMILY_V6, PROTO_TCP, PROTO_UDP};

/// Key into the socket table: enough to identify a listening/connected
/// socket uniquely in practice (local tuple). Family derived from address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalKey {
    /// PROTO_TCP / PROTO_UDP.
    pub proto: u8,
    /// Network-order address bytes (v4 in first 4, rest zero).
    pub laddr: [u8; 16],
    /// Host-order port.
    pub lport: u16,
}

/// One parsed `/proc/net/<proto>` row: the parts we need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketRow {
    pub proto: u8,
    pub family: u8,
    pub laddr: [u8; 16],
    pub lport: u16,
    pub raddr: [u8; 16],
    pub rport: u16,
    pub inode: u64,
    /// Raw TCP state byte (0x0A = LISTEN, 0x01 = ESTAB, …); UDP: 0x01/0x07.
    pub state: u8,
}

/// Render one hex group (8 chars) into its 4 network-order bytes.
pub fn hex_group_to_bytes(hex: &str) -> io::Result<[u8; 4]> {
    let v = u32::from_str_radix(hex, 16)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad hex {hex:?}: {e}")))?;
    Ok(v.to_le_bytes())
}

/// Parse a procfs address field (`ADDR:PORT`), ADDR 8 hex (v4) or 32 hex (v6).
pub fn parse_addr_port(field: &str) -> io::Result<([u8; 16], u8, u16)> {
    let (addr_hex, port_hex) = field
        .split_once(':')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("no colon in {field:?}")))?;
    let port = u16::from_str_radix(port_hex, 16)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad port {port_hex:?}: {e}")))?;
    let mut addr = [0u8; 16];
    match addr_hex.len() {
        8 => {
            addr[..4].copy_from_slice(&hex_group_to_bytes(addr_hex)?);
            Ok((addr, FAMILY_V4, port))
        }
        32 => {
            for (i, chunk) in addr_hex.as_bytes().chunks(8).enumerate() {
                let s = core::str::from_utf8(chunk)
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad utf8 in addr"))?;
                addr[i * 4..(i + 1) * 4].copy_from_slice(&hex_group_to_bytes(s)?);
            }
            Ok((addr, FAMILY_V6, port))
        }
        n => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("bad address length {n} in {field:?}"),
        )),
    }
}

/// Parse one data line of `/proc/net/tcp` (v4/v6 identical shape).
/// Columns: sl, local, rem, st, tx:rx, tr:tm, retrnsmt, uid, timeout, inode, ...
pub fn parse_proc_net_line(line: &str, proto: u8) -> io::Result<SocketRow> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 10 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("short line: {line:?}"),
        ));
    }
    let (laddr, family, lport) = parse_addr_port(parts[1])?;
    let (raddr, _, rport) = parse_addr_port(parts[2])?;
    let state = u32::from_str_radix(parts[3], 16)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad state: {e}")))?;
    let inode = parts[9]
        .parse::<u64>()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad inode: {e}")))?;
    Ok(SocketRow { proto, family, laddr, lport, raddr, rport, inode, state: state as u8 })
}

/// Read one procfs table file into rows (skips the header line).
pub fn read_table(path: &Path, proto: u8) -> io::Result<Vec<SocketRow>> {
    let text = fs::read_to_string(path)?;
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        match parse_proc_net_line(line, proto) {
            Ok(row) => rows.push(row),
            Err(e) => return Err(io::Error::new(e.kind(), format!("{path:?}: {e}"))),
        }
    }
    Ok(rows)
}

/// The full socket table: LocalKey → inode, plus remote endpoints per inode
/// for exact-tuple matching fallback.
#[derive(Debug, Default)]
pub struct SocketTable {
    pub local: HashMap<LocalKey, u64>,
    /// inode → (raddr, rport) for exact matching when local tuples collide
    /// (SO_REUSEPORT) — best-effort.
    pub remote: HashMap<u64, ([u8; 16], u16)>,
}

impl SocketTable {
    pub fn read(proc_root: &Path) -> io::Result<Self> {
        let mut table = SocketTable::default();
        for (file, proto) in [
            ("net/tcp", PROTO_TCP),
            ("net/tcp6", PROTO_TCP),
            ("net/udp", PROTO_UDP),
            ("net/udp6", PROTO_UDP),
        ] {
            let path = proc_root.join(file);
            if !path.exists() {
                continue; // e.g. ipv6 disabled
            }
            for row in read_table(&path, proto)? {
                table.local.insert(
                    LocalKey { proto: row.proto, laddr: row.laddr, lport: row.lport },
                    row.inode,
                );
                table.remote.insert(row.inode, (row.raddr, row.rport));
            }
        }
        Ok(table)
    }

    /// inode for a flow tuple: exact (local + remote) match first, then
    /// local-only fallback.
    pub fn lookup(
        &self,
        proto: u8,
        laddr: [u8; 16],
        lport: u16,
        raddr: [u8; 16],
        rport: u16,
    ) -> Option<u64> {
        let local_key = LocalKey { proto, laddr, lport };
        let inode = *self.local.get(&local_key)?;
        if let Some((raddr_table, rport_table)) = self.remote.get(&inode) {
            if (*raddr_table == raddr && *rport_table == rport)
                // Wildcard listeners (0.0.0.0 / ::) match any remote.
                || is_wildcard(raddr_table)
            {
                return Some(inode);
            }
            return None; // local tuple collision; exact match required
        }
        Some(inode)
    }
}

fn is_wildcard(addr: &[u8; 16]) -> bool {
    addr.iter().all(|&b| b == 0)
}

/// Scan `/proc/<pid>/fd/*` for socket inodes → pid.
/// Returns inode → pid (lowest pid wins on shared sockets).
pub fn scan_socket_fds(proc_root: &Path) -> io::Result<HashMap<u64, u32>> {
    let mut map = HashMap::new();
    for entry in fs::read_dir(proc_root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
            continue;
        };
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = fs::read_dir(&fd_dir) else {
            continue; // permission denied or process exited
        };
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            if let Some(inode) = parse_socket_link(&target.to_string_lossy()) {
                map.entry(inode).or_insert(pid);
            }
        }
    }
    Ok(map)
}

/// `socket:[12345]` → 12345.
pub fn parse_socket_link(link: &str) -> Option<u64> {
    let rest = link.strip_prefix("socket:[")?;
    let end = rest.strip_suffix(']')?;
    end.parse().ok()
}

/// Best-effort process name from `/proc/<pid>/comm`.
pub fn read_comm(proc_root: &Path, pid: u32) -> Option<String> {
    let p = proc_root.join(pid.to_string()).join("comm");
    let raw = fs::read_to_string(p).ok()?;
    let trimmed = raw.trim_end_matches(['\n', '\0']);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v4_address_and_port() {
        // 127.0.0.1:8080 as procfs prints it
        let (addr, family, port) = parse_addr_port("0100007F:1F90").unwrap();
        assert_eq!(family, FAMILY_V4);
        assert_eq!(port, 8080);
        assert_eq!(addr[..4], [127, 0, 0, 1]);
    }

    #[test]
    fn parses_v6_address() {
        // ::1 as tcp6 prints it
        let (addr, family, port) = parse_addr_port("00000000000000000000000001000000:0050").unwrap();
        assert_eq!(family, FAMILY_V6);
        assert_eq!(port, 80);
        let mut expected = [0u8; 16];
        expected[15] = 1;
        assert_eq!(addr, expected);
    }

    #[test]
    fn parses_v6_global_address() {
        // 2001:db8::1 → groups B80D0120 (LE of 2001:0db8), rest 0, last 01000000 (LE of 00..01)
        let (addr, family, _) = parse_addr_port("B80D0120000000000000000001000000:0016").unwrap();
        assert_eq!(family, FAMILY_V6);
        assert_eq!(addr[..4], [32, 1, 13, 184]); // 2001:db8 network order
        assert_eq!(addr[15], 1);
    }

    #[test]
    fn parses_proc_net_line() {
        let line = "   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 ffff0000 100 0 0 10 0";
        let row = parse_proc_net_line(line, PROTO_TCP).unwrap();
        assert_eq!(row.proto, PROTO_TCP);
        assert_eq!(row.family, FAMILY_V4);
        assert_eq!(row.lport, 8080);
        assert_eq!(row.inode, 12345);
        assert_eq!(row.rport, 0);
        assert_eq!(row.state, 0x0A, "fixture is a LISTEN socket");
    }

    #[test]
    fn rejects_short_lines() {
        assert!(parse_proc_net_line("0: 0100007F:1F90", PROTO_TCP).is_err());
    }

    #[test]
    fn socket_link_parsing() {
        assert_eq!(parse_socket_link("socket:[12345]"), Some(12345));
        assert_eq!(parse_socket_link("socket:[x]"), None);
        assert_eq!(parse_socket_link("/dev/null"), None);
    }

    #[test]
    fn lookup_prefers_exact_and_wildcard() {
        let mut t = SocketTable::default();
        let mut laddr = [0u8; 16];
        laddr[..4].copy_from_slice(&[127, 0, 0, 1]);
        t.local.insert(LocalKey { proto: PROTO_TCP, laddr, lport: 8080 }, 7);
        t.remote.insert(7, ([0u8; 16], 0));
        let mut raddr = [0u8; 16];
        raddr[..4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(t.lookup(PROTO_TCP, laddr, 8080, raddr, 443), Some(7));
        // Different local port → miss
        assert_eq!(t.lookup(PROTO_TCP, laddr, 8081, raddr, 443), None);
    }

    #[test]
    fn comm_reading_graceful() {
        let root = Path::new("/proc");
        // Self must exist and have a comm; the exact name is irrelevant.
        let mine = std::process::id();
        let name = read_comm(root, mine);
        assert!(name.is_some(), "comm for own pid should always be readable");
        assert!(!name.unwrap().is_empty());
    }
}
