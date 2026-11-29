//! NetPulse eBPF programs.
//!
//! Two tc (SchedCLS) classifiers — egress and ingress — attached to every
//! real interface. Each parses eth(+VLAN)+IP+L4 headers and accumulates
//! `skb->len` into the FLOWS hash map keyed by flow tuple. See
//! docs/wiki/architecture.md for the design rationale.

#![no_std]
#![no_main]
// aya-ebpf map idioms take shared references to `static mut` maps; this is
// the standard single-threaded eBPF pattern and unavoidable with the 0.3 API.
#![allow(static_mut_refs)]

use aya_ebpf::{
    bindings::__sk_buff,
    macros::map,
    maps::HashMap,
    programs::TcContext,
};
use core::ptr::NonNull;
use netpulse_common::pod::{
    FlowKey, DIRECTION_EGRESS, DIRECTION_INGRESS, FAMILY_V4, FAMILY_V6, PROTO_TCP, PROTO_UDP,
};

/// Cumulative bytes per flow tuple. Userspace computes deltas and prunes.
/// (aya-ebpf 0.3 maps take K/V as raw bytes — no Pod bound needed here.)
#[map(name = "FLOWS")]
static mut FLOWS: HashMap<FlowKey, u64> = HashMap::with_max_entries(16384, 0);

const ETH_P_IP: u16 = 0x0800;
const ETH_P_IPV6: u16 = 0x86DD;
const ETH_P_8021Q: u16 = 0x8100;
const ETH_P_8021AD: u16 = 0x88A8;
const IPPROTO_TCP: u8 = 6;
const IPPROTO_UDP: u8 = 17;
const MAX_VLAN_DEPTH: usize = 2;

// Hand-written entry points (equivalent to `#[classifier]`, which does not
// expose the skb pointer we need for `if_index`). The function name becomes
// the ELF symbol / program name used by the daemon.
#[no_mangle]
#[link_section = "classifier"]
pub fn netpulse_egress(skb: *mut __sk_buff) -> i32 {
    let ctx = unsafe { TcContext::new(NonNull::new_unchecked(skb)) };
    let ifindex = unsafe { (*skb).ifindex };
    // Never drop or reinject differently: parse failures just count nothing.
    let _ = try_count(&ctx, DIRECTION_EGRESS, ifindex);
    0 // TC_ACT_OK
}

#[no_mangle]
#[link_section = "classifier"]
pub fn netpulse_ingress(skb: *mut __sk_buff) -> i32 {
    let ctx = unsafe { TcContext::new(NonNull::new_unchecked(skb)) };
    let ifindex = unsafe { (*skb).ifindex };
    let _ = try_count(&ctx, DIRECTION_INGRESS, ifindex);
    0 // TC_ACT_OK
}

#[inline]
fn ethertype_offset(ctx: &TcContext) -> Result<Option<(u16, usize)>, i64> {
    // Ethertype sits right after the two MAC addresses.
    let mut off = 12usize;
    let mut eth_proto = u16::from_be(ctx.load::<u16>(off)?);
    let mut depth = 0;
    while eth_proto == ETH_P_8021Q || eth_proto == ETH_P_8021AD {
        if depth >= MAX_VLAN_DEPTH {
            return Ok(None);
        }
        off += 4; // TPID(2) + TCI(2); inner ethertype follows the tag
        eth_proto = u16::from_be(ctx.load::<u16>(off)?);
        depth += 1;
    }
    Ok(Some((eth_proto, off + 2)))
}

#[inline]
fn try_count(ctx: &TcContext, direction: u8, ifindex: u32) -> Result<(), i64> {
    let bytes = ctx.len() as u64;
    if bytes < 34 {
        // eth header + smallest IP+TCP — nothing attributable below this
        return Ok(());
    }
    let Some((eth_proto, ip_off)) = ethertype_offset(ctx)? else {
        return Ok(());
    };
    match eth_proto {
        ETH_P_IP => count_v4(ctx, ip_off, direction, ifindex, bytes),
        ETH_P_IPV6 => count_v6(ctx, ip_off, direction, ifindex, bytes),
        _ => Ok(()),
    }
}

#[inline]
fn count_v4(
    ctx: &TcContext,
    off: usize,
    direction: u8,
    ifindex: u32,
    bytes: u64,
) -> Result<(), i64> {
    let ver_ihl = ctx.load::<u8>(off)?;
    if ver_ihl >> 4 != 4 {
        return Ok(());
    }
    let ihl = (ver_ihl & 0x0F) as usize;
    if ihl < 5 {
        return Ok(()); // malformed — no room for a full header
    }
    let ihl_bytes = ihl * 4;
    let proto = ctx.load::<u8>(off + 9)?;
    let src = ctx.load::<[u8; 4]>(off + 12)?;
    let dst = ctx.load::<[u8; 4]>(off + 16)?;
    match proto {
        IPPROTO_TCP | IPPROTO_UDP => {
            let l4 = off + ihl_bytes;
            let proto_tag = if proto == IPPROTO_TCP { PROTO_TCP } else { PROTO_UDP };
            count_l4(ctx, l4, proto_tag, FAMILY_V4, &src, &dst, direction, ifindex, bytes)
        }
        _ => Ok(()),
    }
}

#[inline]
fn count_v6(
    ctx: &TcContext,
    off: usize,
    direction: u8,
    ifindex: u32,
    bytes: u64,
) -> Result<(), i64> {
    // Fixed 40-byte header; extension headers are skipped (their flows are
    // counted as generic traffic, not attributed) — acceptable for v1.
    let proto = ctx.load::<u8>(off + 6)?;
    let src = ctx.load::<[u8; 16]>(off + 8)?;
    let dst = ctx.load::<[u8; 16]>(off + 24)?;
    match proto {
        IPPROTO_TCP | IPPROTO_UDP => {
            let l4 = off + 40;
            let proto_tag = if proto == IPPROTO_TCP { PROTO_TCP } else { PROTO_UDP };
            count_l4(ctx, l4, proto_tag, FAMILY_V6, &src, &dst, direction, ifindex, bytes)
        }
        _ => Ok(()),
    }
}

#[inline]
fn count_l4(
    ctx: &TcContext,
    l4: usize,
    proto: u8,
    family: u8,
    src: &[u8],
    dst: &[u8],
    direction: u8,
    ifindex: u32,
    bytes: u64,
) -> Result<(), i64> {
    let sport = u16::from_be(ctx.load::<u16>(l4)?);
    let dport = u16::from_be(ctx.load::<u16>(l4 + 2)?);

    // "Local" side depends on direction: egress sends from src, ingress
    // delivers to dst.
    let mut key = FlowKey {
        proto,
        direction,
        family,
        _pad: 0,
        ifindex,
        laddr: [0u8; 16],
        raddr: [0u8; 16],
        lport: 0,
        rport: 0,
    };
    if direction == DIRECTION_EGRESS {
        key.laddr[..src.len()].copy_from_slice(src);
        key.raddr[..dst.len()].copy_from_slice(dst);
        key.lport = sport;
        key.rport = dport;
    } else {
        key.laddr[..dst.len()].copy_from_slice(dst);
        key.raddr[..src.len()].copy_from_slice(src);
        key.lport = dport;
        key.rport = sport;
    }

    // Internet-only accounting (decision #24): flows whose peer is
    // loopback/LAN/multicast are not usage.
    if netpulse_common::pod::is_private_remote(family, &key.raddr) {
        return Ok(());
    }

    bump_map(bytes, key);
    Ok(())
}

#[inline]
fn bump_map(bytes: u64, key: FlowKey) {
    unsafe {
        match FLOWS.get_ptr_mut(&key) {
            Some(ptr) => *ptr = (*ptr).saturating_add(bytes),
            None => {
                let _ = FLOWS.insert(&key, &bytes, 0);
            }
        }
    }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
