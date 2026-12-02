//! Who may in: the responder's handshake over any carrier, against the
//! device table and the kept launches, with the open pairing offer for
//! a handshake that asks to pair.  A full or pairing handshake keeps
//! its launch for later resumes; a pairing records the device.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{Devices, PairingOffer, ResponderConfig, Secret32, Session, Verified};

use crate::link::{self, Sink, Source};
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

    /// Run the handshake.  Every failure is the same closed connection
    /// to the peer; the error says which it was, for the log.
    pub fn admit(&self, r: &mut dyn Source, w: &mut dyn Sink) -> io::Result<Admitted> {
        let got = self.shake(r, w);
        if got.is_err() {
            w.close();
        }
        got
    }

    fn shake(&self, r: &mut dyn Source, w: &mut dyn Sink) -> io::Result<Admitted> {
        let msg1 = link::message(r)?;
        let pairs = msg1.get(MSG1_PAIRING) == Some(&1);
        let _turn = pairs.then(|| self.pairing.lock().unwrap_or_else(|p| p.into_inner()));
        let offer = if pairs { pairing::open_offer(&self.dir) } else { None };
        let identity = Ed25519KeyPair::from_seed(&self.seed).map_err(|e| io::Error::other(format!("{e:?}")))?;
        let cfg = ResponderConfig { identity, versions: E2E_VERSIONS, pairing: offer.map(|k| PairingOffer::new(Secret32::from_bytes(k))), relying_party: None };
        let table = keys::Table::read(&self.dir);
        let done = link::respond_to(&msg1, r, w, &cfg, &table)?;
        let (device_id, how) = match &done.verified {
            Verified::Device { device_id, .. } => (device_id.clone(), "full"),
            Verified::Resumed { device_id } => (device_id.clone(), "resume"),
            Verified::Paired { device_id, key } => {
                keys::enroll(&self.dir, device_id, key, "paired")?;
                pairing::close(&self.dir);
                eprintln!("marspot-remote: device {} paired, confirmation code {:06}", keys::hex(device_id), done.session.confirmation_code());
                (device_id.clone(), "pair")
            }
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
}
