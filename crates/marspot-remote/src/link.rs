//! The end-to-end channel over a WebSocket: the grpcx-crypto handshake,
//! then records, one per WebSocket message, each prefixed with its
//! stream id (`u32` big endian).  Each side sends on two streams of its
//! own: control (`CONTROL`) and bulk (`BULK`), in that order, so a long
//! page never holds up a small change.

use std::collections::HashMap;
use std::io;

use grpcx_crypto::e2e::{
    AfterHello, DeviceProof, Devices, E2eError, Initiator, InitiatorConfig, InitiatorDone, RecordOpener, RecordSealer, Responder,
    ResponderConfig, ResponderDone, Session,
};

use crate::ws::{Got, Reader, Writer};

pub const CONTROL: usize = 0;
pub const BULK: usize = 1;
/// Streams of the peer's taken at once; a well-behaved peer has two.
const STREAMS: usize = 8;

pub fn e2e(e: E2eError) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("e2e: {e:?}"))
}

fn message(r: &mut Reader) -> io::Result<Vec<u8>> {
    match r.recv()? {
        Got::Message(m) => Ok(m),
        Got::Ping(_) | Got::Pong => Err(io::Error::new(io::ErrorKind::InvalidData, "a ping during the handshake")),
        Got::Closed => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

/// The responder's half of the handshake.  Every failure is the same
/// closed connection to the peer; the caller logs which it was.
pub fn respond(r: &mut Reader, w: &mut Writer, cfg: &ResponderConfig, devices: &dyn Devices) -> io::Result<ResponderDone> {
    let msg1 = message(r)?;
    let (state, msg2) = Responder::accept(cfg, &msg1).map_err(e2e)?;
    w.send(&msg2)?;
    let msg3 = message(r)?;
    state.finish(cfg, devices, &msg3).map_err(e2e)
}

/// The initiator's half; `sign` answers the challenge with the device key.
pub fn initiate(r: &mut Reader, w: &mut Writer, cfg: InitiatorConfig, sign: impl FnOnce(&[u8; 32]) -> io::Result<DeviceProof>) -> io::Result<InitiatorDone> {
    let (state, msg1) = Initiator::start(cfg).map_err(e2e)?;
    w.send(&msg1)?;
    let msg2 = message(r)?;
    let done = match state.on_hello(&msg2).map_err(e2e)? {
        AfterHello::Done(d) => d,
        AfterHello::NeedProof(p) => {
            let proof = sign(p.challenge())?;
            p.finish(proof).map_err(e2e)?
        }
    };
    w.send(&done.msg3)?;
    Ok(done)
}

/// What this side sends on.
pub struct Out {
    w: Writer,
    sealers: [(u32, RecordSealer); 2],
}

/// What this side receives.
pub struct In {
    r: Reader,
    session: Session,
    openers: HashMap<u32, RecordOpener>,
    /// Sees every message as it came, before it is opened.
    pub tap: Option<Box<dyn FnMut(&[u8]) + Send>>,
}

pub enum Incoming {
    Record(u32, Vec<u8>),
    Ping(Vec<u8>),
    Pong,
    Closed,
}

/// Split an established session into its sending and receiving halves.
pub fn split(r: Reader, w: Writer, mut session: Session) -> io::Result<(In, Out)> {
    let control = session.next_sealer().map_err(e2e)?;
    let bulk = session.next_sealer().map_err(e2e)?;
    Ok((In { r, session, openers: HashMap::new(), tap: None }, Out { w, sealers: [control, bulk] }))
}

impl Out {
    pub fn send(&mut self, stream: usize, plaintext: &[u8]) -> io::Result<()> {
        let (id, sealer) = &mut self.sealers[stream];
        let mut rec = id.to_be_bytes().to_vec();
        sealer.seal(plaintext, &mut rec).map_err(e2e)?;
        self.w.send(&rec)
    }

    pub fn pong(&mut self, payload: &[u8]) -> io::Result<()> {
        self.w.pong(payload)
    }

    pub fn ping(&mut self) -> io::Result<()> {
        self.w.ping()
    }

    pub fn close(&mut self) {
        self.w.close();
    }
}

impl In {
    /// How long a read may wait; a read that waits longer fails with
    /// `WouldBlock` or `TimedOut` and loses nothing already read.
    pub fn set_timeout(&self, t: Option<std::time::Duration>) -> io::Result<()> {
        self.r.set_timeout(t)
    }

    /// The next record opened, with the peer's stream id.  A record that
    /// does not open ends the channel: records are never sent again.
    pub fn recv(&mut self) -> io::Result<Incoming> {
        let mut m = match self.r.recv()? {
            Got::Message(m) => m,
            Got::Ping(p) => return Ok(Incoming::Ping(p)),
            Got::Pong => return Ok(Incoming::Pong),
            Got::Closed => return Ok(Incoming::Closed),
        };
        if let Some(tap) = self.tap.as_mut() {
            tap(&m);
        }
        if m.len() < 4 {
            return Err(e2e(E2eError::Malformed));
        }
        let id = u32::from_be_bytes([m[0], m[1], m[2], m[3]]);
        if !self.openers.contains_key(&id) {
            if self.openers.len() >= STREAMS {
                return Err(e2e(E2eError::StreamInUse));
            }
            let o = self.session.opener(id).map_err(e2e)?;
            self.openers.insert(id, o);
        }
        let opener = self.openers.get_mut(&id).ok_or_else(|| e2e(E2eError::Internal))?;
        let plain = opener.open(&mut m[4..]).map_err(e2e)?;
        Ok(Incoming::Record(id, plain.to_vec()))
    }
}
