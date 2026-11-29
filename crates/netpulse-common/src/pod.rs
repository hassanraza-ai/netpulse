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
    fn v4_address_convention() {
        // 127.0.0.1 → [127,0,0,1] then zeros.
        let mut a = [0u8; 16];
        a[..4].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(&a[4..], &[0u8; 12]);
    }
}
