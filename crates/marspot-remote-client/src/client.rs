//! One connection's device side: the handshake, then wire messages
//! sealed into records.  On the transport each record is one message,
//! `[stream id u32 big endian][record]`, as the studio side frames it;
//! the device sends on one stream (control), the studio on two.

use std::collections::HashMap;

use marspot_remote_proto::{self as proto, Msg};

use crate::Error;
use crate::handshake::{self, Fresh, Hello, LaunchTicket, Pair, Proof};
use crate::record::{Opener, Sealer, Session};
use crate::streams::OpenedIds;

/// The handshake versions this client speaks.
pub const E2E_VERSIONS: (u16, u16) = (1, 1);

enum State {
    Idle,
    Hello(Hello),
    Resume(Hello),
    Proof(Proof),
    Open(Box<Open>),
}

struct Open {
    sealer: Sealer,
    stream: u32,
    session: Session,
    ids: OpenedIds,
    pending_launch: Option<LaunchTicket>,
    /// the live streams only: one leaves once it ends, is refused, or
    /// falls below the window, so this holds at most the window's ids
    openers: HashMap<u32, Opener>,
}

pub struct Client {
    state: State,
    launch: Option<LaunchTicket>,
}

impl Default for Client {
    fn default() -> Self {
        Client { state: State::Idle, launch: None }
    }
}

impl Client {
    /// Begin a handshake with the studio `identity` as `device_id`,
    /// pairing when `pair` is given; message 1.  Whatever the client
    /// held before is dropped.
    pub fn start(&mut self, identity: [u8; 32], device_id: &[u8], fresh: &Fresh, pair: Option<Pair>) -> Result<Vec<u8>, Error> {
        self.state = State::Idle;
        self.launch = None;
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
        let (session, msg3, launch) = p.finish_with_launch(sig)?;
        self.open(session, Some(launch))?;
        Ok(msg3)
    }

    /// Begin on a new transport with this process's confirmed launch ticket.
    pub fn start_resume(&mut self, fresh: &Fresh) -> Result<Vec<u8>, Error> {
        self.state = State::Idle;
        let ticket = self.launch.as_ref().ok_or(Error::State)?;
        let (hello, msg1) = handshake::start_resume(ticket.identity, E2E_VERSIONS, fresh);
        self.state = State::Resume(hello);
        Ok(msg1.to_vec())
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "native-ffi"))]
    pub(crate) fn disconnect(&mut self) {
        self.state = State::Idle;
    }

    /// Check the studio hello and send the launch proof without a device signature.
    pub fn resume_hello(&mut self, msg2: &[u8], dh: &[u8; 32]) -> Result<Vec<u8>, Error> {
        let State::Resume(hello) = std::mem::replace(&mut self.state, State::Idle) else { return Err(Error::State) };
        let ticket = self.launch.as_ref().ok_or(Error::State)?;
        let (session, msg3) = hello.resume(ticket, msg2, dh)?;
        self.open(session, None)?;
        Ok(msg3)
    }

    fn open(&mut self, mut session: Session, pending_launch: Option<LaunchTicket>) -> Result<(), Error> {
        let (stream, sealer) = session.next_sealer()?;
        self.state = State::Open(Box::new(Open { sealer, stream, session, ids: OpenedIds::default(), pending_launch, openers: HashMap::new() }));
        Ok(())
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
        if let Msg::Hello { min_compat, current } = m
            && proto::negotiate((proto::MIN_COMPAT, proto::CURRENT), (min_compat, current)).is_some()
            && let Some(launch) = o.pending_launch.take()
        {
            self.launch = Some(launch);
        }
        Ok(Some(m))
    }
}
