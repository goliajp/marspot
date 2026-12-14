//! marspot-remote-client: what every remote client shares below its
//! interface: the device side of the end-to-end handshake
//! (`handshake`), the record layer (`record`), one connection's state
//! (`client`), and a decoded message as JSON for the web page (`json`).
//! The web page loads it as wasm through `abi`.

pub mod backoff;
pub mod client;
pub mod handshake;
pub mod json;
mod prim;
pub mod record;
mod streams;

#[cfg(target_arch = "wasm32")]
mod abi;

#[cfg(any(target_arch = "wasm32", feature = "native-ffi"))]
mod bridge;

#[cfg(all(not(target_arch = "wasm32"), feature = "native-ffi"))]
pub mod native;

#[cfg(all(not(target_arch = "wasm32"), feature = "native-ffi"))]
pub mod link;

#[cfg(all(not(target_arch = "wasm32"), feature = "native-ffi"))]
pub mod link_abi;

pub use client::Client;

/// Why a step failed.  The numbers are what the wasm functions return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Malformed = 1,
    Version = 2,
    WrongIdentity = 3,
    BadSignature = 4,
    BadMac = 5,
    Decrypt = 6,
    Replay = 7,
    BadRecord = 8,
    StreamInUse = 9,
    Exhausted = 10,
    // 11 was a stream that had ended, which the record counters already refuse
    /// A step out of order (a message before the handshake, say).
    State = 12,
    Internal = 13,
    PairingExpired = 14,
}
