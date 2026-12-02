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

pub mod admit;
pub mod ctl;
pub mod handshakes;
pub mod keys;
pub mod launches;
pub mod link;
pub mod log_gate;
pub mod pairing;
pub mod relay;
pub mod relay_target;
pub mod rows;
pub mod serve;
pub mod studio_link;
mod subs;
pub mod ws;

use std::time::Duration;

/// The protocol versions of the end-to-end handshake this build speaks.
pub const E2E_VERSIONS: grpcx_crypto::e2e::VersionRange =
    grpcx_crypto::e2e::VersionRange { min: 1, cur: 1 };

/// Devices connected at once, counted from their handshake on.
pub const MAX_DEVICES: usize = 8;
/// Connections between accept and the end of their handshake at once:
/// an unauthenticated peer holds no device slot, and only a few of these.
pub const MAX_UNAUTHENTICATED: usize = 4;
/// How long a connection has from accept (or a relayed join) to the end
/// of its handshake, a refusal and its linger included: one deadline,
/// not a time per read.
pub const HANDSHAKE_WITHIN: Duration = Duration::from_secs(10);
/// How long a write to a device may wait for it to read; a device that
/// does not read is dropped.
pub const WRITE_WITHIN: Duration = Duration::from_secs(10);
/// A device that sends nothing this long is pinged; one that answers
/// nothing for as long again is dropped.
pub const HEARTBEAT: Duration = Duration::from_secs(20);
/// How long the shell has to answer one request on its control socket:
/// a page read from a long record included.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(15);
/// Conversation pages one device has being read at once.
pub const READS_PER_DEVICE: usize = 2;
