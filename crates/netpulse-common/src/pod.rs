//! Layout-fixed types shared between the eBPF programs and the daemon.
//!
//! These must stay `#[repr(C)]` with plain-integer fields: the eBPF side
//! serializes them into map keys as raw bytes. Any change here is a protocol
//! change — bump `PROTOCOL_VERSION` and rebuild the ebpf object.
//!
//! The key is the flow *tuple*, not a sock pointer: the kernel cannot know
//! PIDs, so userspace maps tuples → sockets → PIDs via procfs (see
//! docs/wiki/architecture.md).

/// Hash-map key identifying one flow (socket pair) on one interface in one
/// direction.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FlowKey {
    /// 0 = tcp, 1 = udp.
    pub proto: u8,
    /// 0 = ingress, 1 = egress.
    pub direction: u8,
    /// 0 = v4, 1 = v6.
    pub family: u8,
    /// Must be zeroed; keeps the layout deterministic for byte-map keys.
    pub _pad: u8,
    /// Network interface the packet traversed.
    pub ifindex: u32,
    /// Local address, network-order bytes; v4 lives in the first 4 bytes.
    pub laddr: [u8; 16],
    /// Remote address, same convention.
    pub raddr: [u8; 16],
    /// Local port, HOST byte order.
    pub lport: u16,
    /// Remote port, HOST byte order.
    pub rport: u16,
}

pub const DIRECTION_INGRESS: u8 = 0;
pub const DIRECTION_EGRESS: u8 = 1;

pub const PROTO_TCP: u8 = 0;
pub const PROTO_UDP: u8 = 1;

pub const FAMILY_V4: u8 = 0;
pub const FAMILY_V6: u8 = 1;

/// True when the remote peer address is NOT internet traffic: loopback,
/// private (RFC1918), link-local, ULA, multicast, broadcast, reserved.
/// Used by the eBPF program so NetPulse counts internet usage only
/// (decision #24).
pub fn is_private_remote(family: u8, raddr: &[u8; 16]) -> bool {
    if family == FAMILY_V4 {
        let o = raddr;
        let (a, b) = (o[0], o[1]);
        matches!(
            (a, b),
            (0, _)              // 0.0.0.0/8 ("this network")
            | (10, _)           // RFC1918
            | (127, _)          // loopback
            | (169, 254)        // link-local
            | (172, 16..=31)    // RFC1918
            | (192, 168)        // RFC1918
            | (224..=255, _)    // multicast + reserved + broadcast
        )
    } else {
        // IPv4-mapped ::ffff:a.b.c.d → apply v4 rules to the tail.
        if raddr[..10].iter().all(|&b| b == 0)
            && raddr[10] == 0xff
            && raddr[11] == 0xff
        {
            let mut v4 = [0u8; 16];
            v4[..4].copy_from_slice(&raddr[12..16]);
            return is_private_remote(FAMILY_V4, &v4);
        }
        // Global unicast v6 starts with 0x2 or 0x3 (2000::/3) today;
        // everything else (loopback, unspecified, link-local fe80::/10,
        // ULA fc00::/7, multicast ff00::/8) starts 0x0, 0xfe, 0xfc or 0xff.
        if raddr[0] == 0x02 || raddr[0] == 0x03 {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_key_layout_is_fixed() {
        // The eBPF program transmutes these bytes into map keys; a drift
        // here silently corrupts every kernel map.
        assert_eq!(core::mem::size_of::<FlowKey>(), 44);
        assert_eq!(core::mem::offset_of!(FlowKey, proto), 0);
        assert_eq!(core::mem::offset_of!(FlowKey, direction), 1);
        assert_eq!(core::mem::offset_of!(FlowKey, family), 2);
        assert_eq!(core::mem::offset_of!(FlowKey, _pad), 3);
        assert_eq!(core::mem::offset_of!(FlowKey, ifindex), 4);
        assert_eq!(core::mem::offset_of!(FlowKey, laddr), 8);
        assert_eq!(core::mem::offset_of!(FlowKey, raddr), 24);
        assert_eq!(core::mem::offset_of!(FlowKey, lport), 40);
        assert_eq!(core::mem::offset_of!(FlowKey, rport), 42);
    }

    #[test]
    fn private_remote_detection() {
        let mut a = [0u8; 16];
        // Public: 8.8.8.8
        a[..4].copy_from_slice(&[8, 8, 8, 8]);
        assert!(!is_private_remote(FAMILY_V4, &a));
        // RFC1918: 192.168.1.10
        a[..4].copy_from_slice(&[192, 168, 1, 10]);
        assert!(is_private_remote(FAMILY_V4, &a));
        // 10.0.0.5
        a[..4].copy_from_slice(&[10, 0, 0, 5]);
        assert!(is_private_remote(FAMILY_V4, &a));
        // 172.16.5.5 (in /12)
        a[..4].copy_from_slice(&[172, 16, 5, 5]);
        assert!(is_private_remote(FAMILY_V4, &a));
        // 172.32.5.5 (NOT in /12 → public)
        a[..4].copy_from_slice(&[172, 32, 5, 5]);
        assert!(!is_private_remote(FAMILY_V4, &a));
        // Multicast 224.0.0.1
        a[..4].copy_from_slice(&[224, 0, 0, 1]);
        assert!(is_private_remote(FAMILY_V4, &a));
        // Public v6: 2606:4700::1111
        let mut v6 = [0u8; 16];
        v6[0] = 0x26;
        v6[1] = 0x06;
        v6[14] = 0x11;
        v6[15] = 0x11;
        assert!(!is_private_remote(FAMILY_V6, &v6));
        // Link-local fe80::1
        let mut ll = [0u8; 16];
        ll[0] = 0xfe;
        ll[1] = 0x80;
        ll[15] = 1;
        assert!(is_private_remote(FAMILY_V6, &ll));
        // ULA fd00::1
        let mut ula = [0u8; 16];
        ula[0] = 0xfd;
        assert!(is_private_remote(FAMILY_V6, &ula));
        // Multicast ff02::1
        let mut mc = [0u8; 16];
        mc[0] = 0xff;
        mc[1] = 0x02;
        mc[15] = 1;
        assert!(is_private_remote(FAMILY_V6, &mc));
        // IPv4-mapped ::ffff:192.168.1.1
        let mut mapped = [0u8; 16];
        mapped[10] = 0xff;
        mapped[11] = 0xff;
        mapped[12..16].copy_from_slice(&[192, 168, 1, 1]);
        assert!(is_private_remote(FAMILY_V6, &mapped));
    }

    #[test]
    fn v4_address_convention() {
        // 127.0.0.1 → [127,0,0,1] then zeros.
        let mut a = [0u8; 16];
        a[..4].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(&a[4..], &[0u8; 12]);
    }
}
