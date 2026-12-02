//! marspot-remote: serves remote clients (web, iOS, Android) what the
//! studio shows, read-only and end-to-end encrypted.
//!
//! The shell starts the process when remote access is switched on and
//! ends it when it is switched off.  It waits for devices on a
//! WebSocket (`ws`), proves the studio's identity and checks the
//! device's in the grpcx end-to-end handshake (`link`, with the keys and
//! the device table of `keys`), and then serves the pane list and
//! conversations as wire messages (`serve`), read from the shell's
//! control socket (`ctl`, `rows`).  Nothing is persisted but the
//! identity key; with no device connected nothing is subscribed, and
//! the process sleeps in `accept`.

pub mod ctl;
pub mod keys;
pub mod link;
pub mod rows;
pub mod serve;
pub mod ws;

/// The protocol versions of the end-to-end handshake this build speaks.
pub const E2E_VERSIONS: grpcx_crypto::e2e::VersionRange = grpcx_crypto::e2e::VersionRange { min: 1, cur: 1 };

/// Devices connected at once.
pub const MAX_DEVICES: usize = 8;
