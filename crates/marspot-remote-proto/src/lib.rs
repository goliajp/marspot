//! marspot-remote-proto: what the studio side and a remote client say
//! to each other, below the encryption.
//!
//! A message is one frame (`wire`): a frozen type number and a body of
//! tagged fields.  Readers skip types and tags they do not know, so new
//! behaviour arrives as new fields and new types, and each side states
//! the range of protocol versions it speaks in `Hello`.  The size caps
//! of `caps` are applied by `encode`, whatever the caller handed it.
//!
//! Collections: `panes` (one row per pane) and one conversation per
//! agent session.  Every row and message is derived from what the
//! studio already shows; nothing here is persisted.
//!
//! Around the encryption: the relay's calls (`relay`) and the pairing
//! string a new device starts from (`pairing`).

pub mod caps;
pub mod convo;
pub mod msg;
pub mod pairing;
pub mod pane;
pub mod relay;
pub mod wire;

pub use caps::Limit;
pub use convo::{CallStatus, ConvoMsg, Role};
pub use msg::{Coll, Cursor, Msg, decode, encode, refusal};
pub use pane::{Badge, DeskReason, PaneKind, PaneRow, PaneState};
pub use wire::DecodeError;

/// The oldest protocol version this build still speaks.
pub const MIN_COMPAT: u32 = 1;
/// The protocol version this build speaks best.
pub const CURRENT: u32 = 1;

/// The version two sides use: the highest both speak; `None` when their
/// ranges do not meet, and one side has to be updated.
pub fn negotiate(ours: (u32, u32), theirs: (u32, u32)) -> Option<u32> {
    let low = ours.0.max(theirs.0);
    let high = ours.1.min(theirs.1);
    (low <= high).then_some(high)
}

#[cfg(test)]
mod tests;
