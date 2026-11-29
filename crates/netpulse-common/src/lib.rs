#![cfg_attr(not(feature = "std"), no_std)]
// With `std` (daemon/gui builds), alloc is available for format/protocol.
#[cfg(feature = "std")]
extern crate alloc;

/// Layout-fixed eBPF map types — the ONLY module the eBPF crate consumes
/// (pure core, zero dependencies).
pub mod pod;

#[cfg(feature = "std")]
pub mod format;

/// Wire protocol version. Bump on breaking changes to `protocol::Event` or
/// `protocol::Command`; the GUI refuses to talk to mismatched daemons.
pub const PROTOCOL_VERSION: u32 = 1;

#[cfg(feature = "serde")]
pub mod protocol;
