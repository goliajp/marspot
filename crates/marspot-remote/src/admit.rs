//! Who may in: the responder's handshake over any carrier, against the
//! device table and the kept launches, with the open pairing offer for
//! a handshake that asks to pair.  A full or pairing handshake keeps
//! its launch for later resumes; a pairing records the device.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{DeviceKey, Devices, PairingOffer, ResponderConfig, Secret32, Session, Verified};
use marspot_remote_proto::relay::Refusal;

use crate::link::{self, Got, Sink, Source};
use crate::{E2E_VERSIONS, keys, launches, pairing};

/// Byte of message 1 that says the device asks to pair.
const MSG1_PAIRING: usize = 5;

pub struct Admission {
    pub dir: PathBuf,
    pub seed: [u8; 32],
    /// Pairing handshakes take turns, so an offer pairs one device.
    pairing: Mutex<()>,
}

/// A device let in.
pub struct Admitted {
    pub session: Session,
    pub device_id: Vec<u8>,
    pub name: String,
    pub how: &'static str,
}

impl Admission {
    pub fn new(dir: PathBuf, seed: [u8; 32]) -> Admission {
        Admission { dir, seed, pairing: Mutex::new(()) }
    }

    /// Run the handshake.  Every failure is a closed connection to the
    /// peer, and the error says which it was, for the log; a refused
    /// pairing also tells the peer why (`Refusal`), as the one holding
    /// the pairing string needs to know what to do next.
    pub fn admit(&self, r: &mut dyn Source, w: &mut dyn Sink) -> io::Result<Admitted> {
        let got = self.shake(r, w);
        match &got {
            Ok(_) => {}
            Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<Refused>()) {
                Some(Refused(why)) => {
                    w.refuse(*why);
                    linger(r);
                }
                None => w.close(),
            },
        }
        got
    }

    fn shake(&self, r: &mut dyn Source, w: &mut dyn Sink) -> io::Result<Admitted> {
        let msg1 = link::message(r)?;
        let pairs = msg1.get(MSG1_PAIRING) == Some(&1);
        let _turn = pairs.then(|| self.pairing.lock().unwrap_or_else(|p| p.into_inner()));
        let offer = if pairs { pairing::open_offer(&self.dir) } else { None };
        if pairs && offer.is_none() {
            return Err(Refused(Refusal::PairingClosed).into());
        }
        let identity = Ed25519KeyPair::from_seed(&self.seed).map_err(|e| io::Error::other(format!("{e:?}")))?;
        let cfg = ResponderConfig { identity, versions: E2E_VERSIONS, pairing: offer.map(|k| PairingOffer::new(Secret32::from_bytes(k))), relying_party: None };
        // a pairing handshake is checked against no devices: the responder
        // would refuse any id in the table, and `enroll` decides that
        let table = if pairs { keys::Table::empty() } else { keys::Table::read(&self.dir) };
        let done = match link::respond_to(&msg1, r, w, &cfg, &table) {
            Err(e) if pairs && e.kind() == io::ErrorKind::PermissionDenied => return Err(Refused(Refusal::PairingProof).into()),
            got => got?,
        };
        let (device_id, how) = match &done.verified {
            Verified::Device { device_id, .. } => (device_id.clone(), "full"),
            Verified::Resumed { device_id } => (device_id.clone(), "resume"),
            Verified::Paired { device_id, key } => (device_id.clone(), self.enroll(device_id, key, done.session.confirmation_code())?),
        };
        let table = keys::Table::read(&self.dir);
        if how != "resume"
            && let Some(key) = table.device(&device_id)
            && let Err(e) = launches::keep(&self.dir, &done.launch, &key.public_key, keys::MAX_DEVICES)
        {
            eprintln!("marspot-remote: the launch was not kept: {e}");
        }
        let name = table.name(&device_id).unwrap_or("").to_string();
        Ok(Admitted { session: done.session, device_id, name, how })
    }

    /// Record a device that proved the open offer, and close the offer.
    /// A device that pairs again with the key it is recorded with is let
    /// in: its first pairing may have been cut off before it learnt the
    /// studio took it, and its key proves it is the same device.  A
    /// device refused for its key or a full table closes the offer too:
    /// its holder proved it, and what it must do first (remove a device
    /// on the studio) is followed by a new string either way, so the
    /// string pairs one device or is spent on one refusal.
    fn enroll(&self, id: &[u8], key: &DeviceKey, code: u32) -> io::Result<&'static str> {
        let enrolled = keys::enroll(&self.dir, id, key, "paired");
        let how = match enrolled {
            Ok(keys::Enrolled::New) => "pair",
            Ok(keys::Enrolled::Again) => "pair again",
            Err(e) => {
                let why = match e.get_ref().and_then(|e| e.downcast_ref::<keys::NotEnrolled>()) {
                    Some(keys::NotEnrolled::OtherKey) => Refusal::OtherKey,
                    Some(keys::NotEnrolled::Full) => Refusal::Full,
                    None => return Err(e),
                };
                pairing::close(&self.dir);
                return Err(Refused(why).into());
            }
        };
        pairing::close(&self.dir);
        let again = if how == "pair" { "" } else { " again with its recorded key" };
        eprintln!("marspot-remote: device {} paired{again}, confirmation code {code:06}", keys::hex(id));
        Ok(how)
    }
}

/// How long a refused peer's carrier is held, at most, for the refusal
/// to leave; never past the handshake's own deadline.
pub const LINGER: Duration = Duration::from_secs(2);
/// Messages read while lingering, at most.
const LINGER_READS: usize = 4;

/// Hold the carrier until the other end has ended it, or `LINGER` in
/// all: a relayed call dropped at once is cancelled, and the refusal
/// queued on it with it.  A peer that keeps sending gains nothing: the
/// reads share one deadline.
pub fn linger(r: &mut dyn Source) {
    if r.give_up_by(Instant::now() + LINGER).is_err() {
        return;
    }
    for _ in 0..LINGER_READS {
        match r.recv() {
            Ok(Got::Closed) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// A handshake refused for a reason the peer is told.
#[derive(Debug)]
struct Refused(Refusal);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a pairing was refused ({})", self.0.code())
    }
}

impl std::error::Error for Refused {}

impl From<Refused> for io::Error {
    fn from(r: Refused) -> io::Error {
        io::Error::new(io::ErrorKind::PermissionDenied, r)
    }
}
