//! What the studio, a device and the relay say around the end-to-end
//! channel.
//!
//! The relay is a grpcx service, `marspot.relay.v1.Relay`, with three
//! streaming calls; every call's messages are whole grpcx messages, so
//! the relay forwards them one for one and never frames anything:
//!
//! - `Studio`: the studio's standing call.  Metadata `route` (the route
//!   id, hex) and `route-key` (the Ed25519 key the route id is derived
//!   from, hex).  The relay sends a [`StudioMsg::Challenge`], the studio
//!   answers with a [`StudioMsg::Proof`] over [`registration`], the relay
//!   says [`StudioMsg::Registered`] and from then on a
//!   [`StudioMsg::Arrive`] for each device that asks for the route.
//! - `Device`: a device's call.  Metadata `route`.  Once the studio
//!   joined, every message is a link message ([`LINK_DATA`] and the
//!   others) passed to the studio unchanged, and the studio's back.  A
//!   call for a route with no studio ends with status `UNAVAILABLE` and
//!   the message [`OFFLINE`] (followed by `; last seen <unix seconds>`
//!   when the relay saw the studio since it started).
//! - `Accept`: the studio's call for one arrived device.  Metadata
//!   `route`, `session` (decimal) and `token` (hex) from the `Arrive`.
//!
//! A link message is a kind byte and the rest: [`LINK_DATA`] carries one
//! end-to-end handshake message or one record (`stream id u32 BE` and
//! the sealed record), [`LINK_PING`] asks the other end for a
//! [`LINK_PONG`] with the same payload.  Ending the call ends the link.
//!
//! A studio that refuses a pairing handshake sends [`LINK_REFUSED`] with
//! a [`Refusal`] code as its last message on the `Accept` call.  The
//! relay forwards it to nobody: it ends the device's call with status
//! `PERMISSION_DENIED` and the message `<REFUSED>: <code>`, so the
//! device learns why while the sealed records stay as they are.

/// The relay's service name.
pub const SERVICE: &str = "marspot.relay.v1.Relay";
/// The studio's standing call.
pub const STUDIO: &str = "Studio";
/// A device's call.
pub const DEVICE: &str = "Device";
/// The studio's call for one arrived device.
pub const ACCEPT: &str = "Accept";

/// Metadata names.
pub const ROUTE: &str = "route";
pub const ROUTE_KEY: &str = "route-key";
pub const SESSION: &str = "session";
pub const TOKEN: &str = "token";

/// Bytes in a route id.
pub const ROUTE_LEN: usize = 16;
/// Bytes in an arrival's token.
pub const TOKEN_LEN: usize = 16;

/// The status message of a call for a route with no studio.
pub const OFFLINE: &str = "studio offline";

/// Link message kinds.
pub const LINK_DATA: u8 = 0;
pub const LINK_PING: u8 = 1;
pub const LINK_PONG: u8 = 2;
/// Studio to relay only: why the studio refused the handshake.
pub const LINK_REFUSED: u8 = 3;

/// The start of the status message of a call the studio refused.
pub const REFUSED: &str = "studio refused";

/// Why a studio refused a pairing handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No pairing offer is open: it expired, paired a device already, or
    /// a newer one replaced it.
    PairingClosed,
    /// The device's proof does not match the open offer.
    PairingProof,
    /// The device id is recorded with another key.
    OtherKey,
    /// The device table is full.
    Full,
}

impl Refusal {
    const ALL: [Refusal; 4] = [Refusal::PairingClosed, Refusal::PairingProof, Refusal::OtherKey, Refusal::Full];

    pub fn code(self) -> &'static str {
        match self {
            Refusal::PairingClosed => "pairing-closed",
            Refusal::PairingProof => "pairing-proof",
            Refusal::OtherKey => "device-other-key",
            Refusal::Full => "devices-full",
        }
    }

    pub fn from_code(b: &[u8]) -> Option<Refusal> {
        Refusal::ALL.into_iter().find(|r| r.code().as_bytes() == b)
    }

    /// The status message the relay ends the device's call with.
    pub fn status(self) -> String {
        format!("{REFUSED}: {}", self.code())
    }
}

/// The largest link message: a wire frame at its cap, sealed, with room
/// to spare.  The relay ends a session that sends a larger one.
pub const MAX_LINK_MESSAGE: usize = 1024 * 1024 + 64;

/// A message on the `Studio` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioMsg {
    /// Relay to studio: sign this.
    Challenge([u8; 32]),
    /// Studio to relay: the route key's signature over [`registration`].
    Proof([u8; 64]),
    /// Relay to studio: the route is the studio's now.
    Registered,
    /// Relay to studio: a device asked for the route; join it with an
    /// `Accept` call carrying `session` and `token`.
    Arrive { session: u64, token: [u8; TOKEN_LEN] },
}

impl StudioMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::new();
        match self {
            StudioMsg::Challenge(n) => (b.push(1), b.extend_from_slice(n)).0,
            StudioMsg::Proof(s) => (b.push(2), b.extend_from_slice(s)).0,
            StudioMsg::Registered => b.push(3),
            StudioMsg::Arrive { session, token } => {
                b.push(4);
                b.extend_from_slice(&session.to_be_bytes());
                b.extend_from_slice(token);
            }
        }
        b
    }

    pub fn decode(b: &[u8]) -> Option<StudioMsg> {
        let (&kind, rest) = b.split_first()?;
        Some(match kind {
            1 => StudioMsg::Challenge(rest.try_into().ok()?),
            2 => StudioMsg::Proof(rest.try_into().ok()?),
            3 if rest.is_empty() => StudioMsg::Registered,
            4 if rest.len() == 8 + TOKEN_LEN => {
                StudioMsg::Arrive { session: u64::from_be_bytes(rest[..8].try_into().ok()?), token: rest[8..].try_into().ok()? }
            }
            _ => return None,
        })
    }
}

/// What the route key signs to register: a fixed label, the route id
/// and the relay's challenge.
pub fn registration(route: &[u8; ROUTE_LEN], challenge: &[u8; 32]) -> Vec<u8> {
    let mut m = b"marspot-relay/1 studio\0".to_vec();
    m.extend_from_slice(route);
    m.extend_from_slice(challenge);
    m
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_messages_round_trip_and_odd_ones_are_refused() {
        let all = [
            StudioMsg::Challenge([7; 32]),
            StudioMsg::Proof([9; 64]),
            StudioMsg::Registered,
            StudioMsg::Arrive { session: 0x0102_0304_0506_0708, token: [3; TOKEN_LEN] },
        ];
        for m in all {
            assert_eq!(StudioMsg::decode(&m.encode()), Some(m));
        }
        assert_eq!(StudioMsg::decode(&[]), None);
        assert_eq!(StudioMsg::decode(&[1, 2, 3]), None, "a short challenge");
        assert_eq!(StudioMsg::decode(&[3, 0]), None);
        assert_eq!(StudioMsg::decode(&[9]), None);
    }

    #[test]
    fn refusal_codes_round_trip_and_others_are_not_taken() {
        for r in Refusal::ALL {
            assert_eq!(Refusal::from_code(r.code().as_bytes()), Some(r));
        }
        assert_eq!(Refusal::from_code(b"anything else"), None);
        assert_eq!(Refusal::OtherKey.status(), "studio refused: device-other-key");
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(unhex(&hex(&[0, 0xab, 0xff])), Some(vec![0, 0xab, 0xff]));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }
}
