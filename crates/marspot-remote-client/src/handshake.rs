//! The device's half of the end-to-end handshake (grpcx's `e2e`
//! layout): full mode, where a recorded device signs with its key, and
//! pairing, where a new device also proves the one-time pairing key from
//! the pairing string and sends its public key for the studio to record.
//!
//! 1. `start` makes message 1: the version range, an X25519 public key
//!    for this handshake only and a nonce, both made by the caller.
//! 2. `Hello::on_hello` takes message 2 with the X25519 shared secret
//!    the caller computed against the studio's key in it
//!    (`studio_ephemeral`), checks the version choice, opens the
//!    studio's identity, its signature over the transcript and its
//!    finished MAC, and hands out the 32-byte challenge the device key
//!    signs (ECDSA P-256 over SHA-256, `r || s`, WebCrypto's form).
//! 3. `Proof::finish` takes the signature and makes message 3; both
//!    sides then derive the traffic keys from the whole transcript.
//!
//! Pairing mixes the pairing key into the handshake secret as its HKDF
//! salt, and MACs the transcript up to the proof with a key expanded
//! from it, so only a holder of the pairing string can pair.
//!
//! The ephemeral key stays with the caller: the page makes it with
//! WebCrypto, where a page's randomness is, and ring on
//! `wasm32-unknown-unknown` takes no randomness from outside.

use ring::signature;

use crate::Error;
use crate::prim::{self, Secret, aead_key, expand32, mac, mac_verify, sha256};
use crate::record::Session;

pub const MSG1_LEN: usize = 70;
const MSG2_HEADER_LEN: usize = 71;
const BODY2_LEN: usize = 128;
const MSG2_LEN: usize = MSG2_HEADER_LEN + BODY2_LEN + 16;
const DEVICE_ID_MAX: usize = 64;
const KIND_FULL: u8 = 0;
const KIND_RESUME: u8 = 1;
const KIND_PAIR: u8 = 2;
const PROOF_RAW: u8 = 0;

/// The highest version both ranges hold; None when they do not meet.
fn choose(ours: (u16, u16), theirs: (u16, u16)) -> Option<u16> {
    let v = ours.1.min(theirs.1);
    (ours.0 <= ours.1 && theirs.0 <= theirs.1 && v >= ours.0.max(theirs.0)).then_some(v)
}

/// What message 1 carries besides the versions, made by the caller.
pub struct Fresh {
    /// The device's X25519 public key for this handshake only.
    pub ephemeral: [u8; 32],
    /// 32 random bytes.
    pub nonce: [u8; 32],
}

/// A new device's pairing: the pairing key from the pairing string and
/// the device key's public half (65 bytes, uncompressed P-256).
pub struct Pair {
    pub key: [u8; 32],
    pub device_public: [u8; 65],
}

impl Drop for Pair {
    fn drop(&mut self) {
        prim::zero(&mut self.key);
    }
}

/// The studio's X25519 public key in message 2, for the caller's key
/// agreement.
pub fn studio_ephemeral(msg2: &[u8]) -> Option<[u8; 32]> {
    msg2.get(7..39)?.try_into().ok()
}

/// Message 1 sent; waiting for message 2.
pub struct Hello {
    identity: [u8; 32],
    device_id: Vec<u8>,
    versions: (u16, u16),
    msg1: [u8; MSG1_LEN],
    pair: Option<Pair>,
}

/// Message 2 checked; waiting for the device key's signature.
pub struct Proof {
    verified: VerifiedHello,
    body: Vec<u8>,
    challenge: [u8; 32],
    pair_mac: Option<Secret>,
}

struct VerifiedHello {
    identity: [u8; 32],
    secret: Secret,
    i2r: Secret,
    fin_i: Secret,
    version: u16,
    transcript: Vec<u8>,
}

pub(crate) struct LaunchTicket {
    pub(crate) identity: [u8; 32],
    id: [u8; 16],
    key: Secret,
}

/// Begin a handshake with the studio whose identity key is `identity`,
/// as device `device_id`, pairing when `pair` is given; the state and
/// message 1.
pub fn start(identity: [u8; 32], device_id: &[u8], versions: (u16, u16), fresh: &Fresh, pair: Option<Pair>) -> Result<(Hello, [u8; MSG1_LEN]), Error> {
    if device_id.is_empty() || device_id.len() > DEVICE_ID_MAX || versions.0 > versions.1 {
        return Err(Error::Malformed);
    }
    Ok(make_hello(identity, device_id, versions, fresh, pair))
}

pub(crate) fn start_resume(identity: [u8; 32], versions: (u16, u16), fresh: &Fresh) -> (Hello, [u8; MSG1_LEN]) {
    make_hello(identity, &[], versions, fresh, None)
}

fn make_hello(identity: [u8; 32], device_id: &[u8], versions: (u16, u16), fresh: &Fresh, pair: Option<Pair>) -> (Hello, [u8; MSG1_LEN]) {
    let mut msg1 = [0u8; MSG1_LEN];
    msg1[0] = 1;
    msg1[1..3].copy_from_slice(&versions.0.to_be_bytes());
    msg1[3..5].copy_from_slice(&versions.1.to_be_bytes());
    msg1[5] = u8::from(pair.is_some());
    msg1[6..38].copy_from_slice(&fresh.ephemeral);
    msg1[38..70].copy_from_slice(&fresh.nonce);
    (Hello { identity, device_id: device_id.to_vec(), versions, msg1, pair }, msg1)
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

impl Hello {
    /// `dh` is X25519 of the device's ephemeral key and the studio's.
    pub fn on_hello(self, msg2: &[u8], dh: &[u8; 32]) -> Result<Proof, Error> {
        let verified = self.verify(msg2, dh)?;
        let kind = if self.pair.is_some() { KIND_PAIR } else { KIND_FULL };
        let mut body = vec![kind, self.device_id.len() as u8];
        body.extend_from_slice(&self.device_id);
        if let Some(p) = &self.pair {
            body.extend_from_slice(&p.device_public);
        }
        let challenge = sha256(&[&prim::info(b"initiator proof", &sha256(&[&verified.transcript, &body]))]);
        let pair_mac = self.pair.as_ref().map(|p| expand32(&p.key, b"pair mac", &[]));
        Ok(Proof { verified, body, challenge, pair_mac })
    }

    pub(crate) fn resume(self, ticket: &LaunchTicket, msg2: &[u8], dh: &[u8; 32]) -> Result<(Session, Vec<u8>), Error> {
        let verified = self.verify(msg2, dh)?;
        let mut body = vec![KIND_RESUME];
        body.extend_from_slice(&ticket.id);
        let tag = mac(&ticket.key.0, b"resume", &sha256(&[&verified.transcript, &body]));
        body.extend_from_slice(&tag);
        let (session, msg3, _) = verified.finish(body)?;
        Ok((session, msg3))
    }

    fn verify(&self, msg2: &[u8], dh: &[u8; 32]) -> Result<VerifiedHello, Error> {
        if msg2.len() != MSG2_LEN || msg2[0] != 2 {
            return Err(Error::Malformed);
        }
        let (hdr, sealed) = msg2.split_at(MSG2_HEADER_LEN);
        let chosen = be16(hdr, 1);
        if choose(self.versions, (be16(hdr, 3), be16(hdr, 5))) != Some(chosen) {
            return Err(Error::Version);
        }
        if dh.iter().all(|&b| b == 0) {
            return Err(Error::Malformed);
        }
        let secret = prim::handshake_secret(dh, self.pair.as_ref().map_or(&[0u8; 32], |p| &p.key));
        let th_hello = sha256(&[&self.msg1, hdr]);
        let r2i = expand32(&secret.0, b"hs r2i", &th_hello);
        let mut body2 = sealed.to_vec();
        let n = prim::open(&aead_key(&r2i.0), [0u8; 12], hdr, &mut body2).ok_or(Error::Decrypt)?;
        if n != BODY2_LEN {
            return Err(Error::Malformed);
        }
        body2.truncate(n);
        let (identity, sig, finished) = (&body2[..32], &body2[32..96], &body2[96..128]);
        if identity != self.identity {
            return Err(Error::WrongIdentity);
        }
        let th_id = sha256(&[&self.msg1, hdr, identity]);
        signature::UnparsedPublicKey::new(&signature::ED25519, identity)
            .verify(&prim::info(b"responder signature", &th_id), sig)
            .map_err(|_| Error::BadSignature)?;
        let th_sig = sha256(&[&self.msg1, hdr, identity, sig]);
        mac_verify(&expand32(&secret.0, b"finished r", &th_hello).0, b"finished", &th_sig, finished)?;
        let mut transcript = self.msg1.to_vec();
        transcript.extend_from_slice(hdr);
        transcript.extend_from_slice(&body2);
        Ok(VerifiedHello {
            identity: self.identity,
            i2r: expand32(&secret.0, b"hs i2r", &th_hello),
            fin_i: expand32(&secret.0, b"finished i", &th_hello),
            secret,
            version: chosen,
            transcript,
        })
    }
}

impl Proof {
    /// What the device key signs.
    pub fn challenge(&self) -> &[u8; 32] {
        &self.challenge
    }

    /// Message 3 and the session, given the device key's `r || s`.
    pub fn finish(self, sig: &[u8; 64]) -> Result<(Session, Vec<u8>), Error> {
        let (session, message, _) = self.finish_with_launch(sig)?;
        Ok((session, message))
    }

    pub(crate) fn finish_with_launch(mut self, sig: &[u8; 64]) -> Result<(Session, Vec<u8>, LaunchTicket), Error> {
        self.body.push(PROOF_RAW);
        self.body.extend_from_slice(sig);
        if let Some(k) = &self.pair_mac {
            let tag = mac(&k.0, b"pair", &sha256(&[&self.verified.transcript, &self.body]));
            self.body.extend_from_slice(&tag);
        }
        self.verified.finish(self.body)
    }
}

impl VerifiedHello {
    fn finish(self, mut body: Vec<u8>) -> Result<(Session, Vec<u8>, LaunchTicket), Error> {
        let tag = mac(&self.fin_i.0, b"finished", &sha256(&[&self.transcript, &body]));
        body.extend_from_slice(&tag);
        let th_final = sha256(&[&self.transcript, &body]);
        let mut msg3 = vec![3u8];
        prim::seal(&aead_key(&self.i2r.0), [0u8; 12], &[3], &body, &mut msg3)?;
        prim::zero(&mut body);
        let master = expand32(&self.secret.0, b"master", &th_final);
        let session = Session::new(self.version, expand32(&master.0, b"traffic i2r", &[]), expand32(&master.0, b"traffic r2i", &[]));
        let mut id = [0; 16];
        prim::expand(&master.0, b"resume id", &[], &mut id);
        let ticket = LaunchTicket { identity: self.identity, id, key: expand32(&master.0, b"launch", &[]) };
        Ok((session, msg3, ticket))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_version_chosen_is_the_highest_both_speak() {
        assert_eq!(super::choose((1, 3), (2, 5)), Some(3));
        assert_eq!(super::choose((1, 1), (2, 2)), None);
        assert_eq!(super::choose((2, 1), (1, 2)), None, "an empty range meets nothing");
    }
}
