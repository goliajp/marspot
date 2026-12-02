//! The end-to-end channel over a message carrier (a WebSocket, or a
//! call through the relay): the grpcx-crypto handshake, then records,
//! one per message, each prefixed with its stream id (`u32` big
//! endian).  Each side sends on two streams of its
//! own: control (`CONTROL`) and bulk (`BULK`), in that order, so a long
//! page never holds up a small change.

use std::collections::HashMap;
use std::io;

use grpcx_crypto::e2e::{
    AfterHello, DeviceProof, Devices, E2eError, Initiator, InitiatorConfig, InitiatorDone, RecordOpener, RecordSealer, Responder,
    ResponderConfig, ResponderDone, Session,
};

use std::time::{Duration, Instant};

/// What a read from a carrier gave.
pub enum Got {
    Message(Vec<u8>),
    Ping(Vec<u8>),
    Pong,
    Closed,
}

/// The receiving side of a carrier.
pub trait Source: Send {
    fn recv(&mut self) -> io::Result<Got>;
    /// How long a read may wait; a read that waits longer fails with
    /// `WouldBlock` or `TimedOut` and loses nothing already read.
    fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()>;
    /// Reads give up at `d`, or at a deadline already set if that is
    /// earlier; a later `set_timeout` lifts it.  A carrier with no
    /// deadline of its own waits what is left of `d` per read.
    fn give_up_by(&mut self, d: Instant) -> io::Result<()> {
        self.set_timeout(Some(d.saturating_duration_since(Instant::now()).max(Duration::from_millis(1))))
    }
}

/// The sending side of a carrier.
pub trait Sink: Send {
    fn send(&mut self, m: &[u8]) -> io::Result<()>;
    fn ping(&mut self) -> io::Result<()>;
    fn pong(&mut self, payload: &[u8]) -> io::Result<()>;
    /// Say goodbye and end both directions.
    fn close(&mut self);
    /// End a handshake the studio refused, saying why where the carrier
    /// has a way to.
    fn refuse(&mut self, _why: marspot_remote_proto::relay::Refusal) {
        self.close();
    }
}

pub const CONTROL: usize = 0;
pub const BULK: usize = 1;
/// Streams of the peer's taken at once; a well-behaved peer has two.
const STREAMS: usize = 8;

pub fn e2e(e: E2eError) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("e2e: {e:?}"))
}

/// The next whole message of the handshake: message 1 for a responder.
pub fn message(r: &mut dyn Source) -> io::Result<Vec<u8>> {
    match r.recv()? {
        Got::Message(m) => Ok(m),
        Got::Ping(_) | Got::Pong => Err(io::Error::new(io::ErrorKind::InvalidData, "a ping during the handshake")),
        Got::Closed => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

/// The responder's half of the handshake.  Every failure is the same
/// closed connection to the peer; the caller logs which it was.
pub fn respond(r: &mut dyn Source, w: &mut dyn Sink, cfg: &ResponderConfig, devices: &dyn Devices) -> io::Result<ResponderDone> {
    let msg1 = message(r)?;
    respond_to(&msg1, r, w, cfg, devices)
}

/// [`respond`] once message 1 was read, so the caller could look at it
/// first (a pairing handshake asks for the pairing offer).
pub fn respond_to(msg1: &[u8], r: &mut dyn Source, w: &mut dyn Sink, cfg: &ResponderConfig, devices: &dyn Devices) -> io::Result<ResponderDone> {
    let (state, msg2) = Responder::accept(cfg, msg1).map_err(e2e)?;
    w.send(&msg2)?;
    let msg3 = message(r)?;
    state.finish(cfg, devices, &msg3).map_err(e2e)
}

/// The initiator's half; `sign` answers the challenge with the device key.
pub fn initiate(r: &mut dyn Source, w: &mut dyn Sink, cfg: InitiatorConfig, sign: impl FnOnce(&[u8; 32]) -> io::Result<DeviceProof>) -> io::Result<InitiatorDone> {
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
    w: Box<dyn Sink>,
    sealers: [(u32, RecordSealer); 2],
}

/// What this side receives.
pub struct In {
    r: Box<dyn Source>,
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
pub fn split(r: impl Source + 'static, w: impl Sink + 'static, mut session: Session) -> io::Result<(In, Out)> {
    let control = session.next_sealer().map_err(e2e)?;
    let bulk = session.next_sealer().map_err(e2e)?;
    Ok((In { r: Box::new(r), session, openers: HashMap::new(), tap: None }, Out { w: Box::new(w), sealers: [control, bulk] }))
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
    pub fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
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
