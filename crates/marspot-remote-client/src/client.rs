//! One connection's device side: the handshake, then wire messages
//! sealed into records.  On the transport each record is one message,
//! `[stream id u32 big endian][record]`, as the studio side frames it;
//! the device sends on one stream (control), the studio on two.

use std::collections::HashMap;

use marspot_remote_proto::{self as proto, Msg};

use crate::Error;
use crate::handshake::{self, Fresh, Hello, Pair, Proof};
use crate::record::{Opener, Sealer, Session};
use crate::streams::OpenedIds;

/// The handshake versions this client speaks.
pub const E2E_VERSIONS: (u16, u16) = (1, 1);

enum State {
    Idle,
    Hello(Hello),
    Proof(Proof),
    Open(Box<Open>),
}

struct Open {
    sealer: Sealer,
    stream: u32,
    session: Session,
    ids: OpenedIds,
    /// the live streams only: one leaves once it ends, is refused, or
    /// falls below the window, so this holds at most the window's ids
    openers: HashMap<u32, Opener>,
}

pub struct Client {
    state: State,
}

impl Default for Client {
    fn default() -> Self {
        Client { state: State::Idle }
    }
}

impl Client {
    /// Begin a handshake with the studio `identity` as `device_id`,
    /// pairing when `pair` is given; message 1.  Whatever the client
    /// held before is dropped.
    pub fn start(&mut self, identity: [u8; 32], device_id: &[u8], fresh: &Fresh, pair: Option<Pair>) -> Result<Vec<u8>, Error> {
        self.state = State::Idle;
        let (h, msg1) = handshake::start(identity, device_id, E2E_VERSIONS, fresh, pair)?;
        self.state = State::Hello(h);
        Ok(msg1.to_vec())
    }

    /// Take message 2 and the X25519 shared secret with the studio's
    /// key in it; the challenge the device key signs.
    pub fn hello(&mut self, msg2: &[u8], dh: &[u8; 32]) -> Result<[u8; 32], Error> {
        let State::Hello(h) = std::mem::replace(&mut self.state, State::Idle) else { return Err(Error::State) };
        let p = h.on_hello(msg2, dh)?;
        let c = *p.challenge();
        self.state = State::Proof(p);
        Ok(c)
    }

    /// Take the signature `r || s`; message 3.  The channel is open
    /// once the studio has it.
    pub fn finish(&mut self, sig: &[u8; 64]) -> Result<Vec<u8>, Error> {
        let State::Proof(p) = std::mem::replace(&mut self.state, State::Idle) else { return Err(Error::State) };
        let (mut session, msg3) = p.finish(sig)?;
        let (stream, sealer) = session.next_sealer()?;
        self.state = State::Open(Box::new(Open { sealer, stream, session, ids: OpenedIds::default(), openers: HashMap::new() }));
        Ok(msg3)
    }

    /// `m` as one transport message per wire frame.
    pub fn send(&mut self, now_ms: f64, m: &Msg) -> Result<Vec<Vec<u8>>, Error> {
        let State::Open(o) = &mut self.state else { return Err(Error::State) };
        let (sealer, stream) = (&mut o.sealer, o.stream);
        let mut wire = Vec::new();
        proto::encode(m, &mut wire);
        let mut out = Vec::new();
        let mut rest = &wire[..];
        while let Ok(Some((_, _, used))) = proto::wire::get_frame(rest) {
            let mut rec = stream.to_be_bytes().to_vec();
            sealer.seal(now_ms, &rest[..used], &mut rec)?;
            out.push(rec);
            rest = &rest[used..];
        }
        Ok(out)
    }

    /// Open one transport message; the message it carries, or None for
    /// an end-of-stream record.  Any error ends that stream for good.
    pub fn recv(&mut self, now_ms: f64, message: &mut [u8]) -> Result<Option<Msg>, Error> {
        let State::Open(o) = &mut self.state else { return Err(Error::State) };
        if message.len() < 4 {
            return Err(Error::Malformed);
        }
        let (head, record) = message.split_at_mut(4);
        let id = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let mut opener = match o.openers.remove(&id) {
            Some(op) => op,
            None => {
                o.ids.claim(id)?;
                let ids = &o.ids;
                o.openers.retain(|k, _| ids.in_window(*k));
                o.session.opener(id)
            }
        };
        let plain = opener.open(now_ms, record)?;
        if plain.is_empty() {
            return Ok(None);
        }
        let m = match proto::decode(plain) {
            Ok(Some((m, used))) if used == plain.len() => m,
            _ => return Err(Error::Malformed),
        };
        o.openers.insert(id, opener);
        Ok(Some(m))
    }
}
