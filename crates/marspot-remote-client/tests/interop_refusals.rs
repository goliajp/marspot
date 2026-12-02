//! What the device side refuses from grpcx's studio side: a message 2
//! from the right studio whose signature or finished MAC was changed
//! (re-sealed, so only that field is wrong), a downgraded version, and
//! records replayed, reordered or skipping a key generation; and the
//! records it must still take across a key change.

mod common;

use std::time::{Duration, Instant};

use common::{SEED, config, dh, fresh, identity};
use grpcx_crypto::e2e::{RecordSealer, Responder, ResponderConfig, VersionRange};
use marspot_remote_client::handshake::{self, Hello};
use marspot_remote_client::{Client, Error};
use marspot_remote_proto::{self as proto, Msg};
use ring::{aead, digest, hkdf};

const HEADER2: usize = 71;
const HOUR_MS: f64 = 3_600_000.0;

fn info(label: &[u8]) -> Vec<u8> {
    [b"grpcx-e2e/1 ".as_slice(), label, &[0]].concat()
}

struct Len;

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        32
    }
}

/// Open message 2's body with the handshake keys, let `change` edit it,
/// and seal it again: the studio's AEAD still opens, only the field
/// `change` touched is wrong.
fn reseal(msg1: &[u8], msg2: &mut [u8], dh: &[u8; 32], change: impl FnOnce(&mut [u8])) {
    let hs_prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[0u8; 32]).extract(dh);
    let mut hs = [0u8; 32];
    hs_prk.expand(&[&info(b"handshake")], Len).unwrap().fill(&mut hs).unwrap();
    let (hdr, body) = msg2.split_at_mut(HEADER2);
    let th = digest::digest(&digest::SHA256, &[msg1, &*hdr].concat());
    let mut k = [0u8; 32];
    let r2i_info = [info(b"hs r2i"), th.as_ref().to_vec()].concat();
    hkdf::Prk::new_less_safe(hkdf::HKDF_SHA256, &hs).expand(&[&r2i_info], Len).unwrap().fill(&mut k).unwrap();
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &k).unwrap());
    let nonce = || aead::Nonce::assume_unique_for_key([0u8; 12]);
    let n = key.open_in_place(nonce(), aead::Aad::from(&*hdr), body).unwrap().len();
    change(&mut body[..n]);
    let tag = key.seal_in_place_separate_tag(nonce(), aead::Aad::from(&*hdr), &mut body[..n]).unwrap();
    body[n..].copy_from_slice(tag.as_ref());
}

/// Message 1 and 2 with the right studio, message 2 re-sealed after
/// `change`; what the device makes of it.
fn hello_after(change: impl FnOnce(&mut [u8])) -> Result<[u8; 32], Error> {
    let mut cl = Client::default();
    let (k, f) = fresh();
    let msg1 = cl.start(identity(), &[1], &f, None).unwrap();
    let (_, mut msg2) = Responder::accept(&config(SEED), &msg1).unwrap();
    let secret = dh(k, &msg2);
    reseal(&msg1, &mut msg2, &secret, change);
    cl.hello(&msg2, &secret)
}

#[test]
fn the_right_studio_with_a_wrong_signature_or_finished_mac_is_refused() {
    assert!(hello_after(|_| {}).is_ok(), "re-sealing alone changes nothing");
    assert_eq!(hello_after(|b| b[40] ^= 1), Err(Error::BadSignature), "sig_R");
    assert_eq!(hello_after(|b| b[127] ^= 1), Err(Error::BadMac), "finished_R");
}

#[test]
fn a_downgraded_version_is_refused() {
    let cfg = ResponderConfig { versions: VersionRange { min: 1, cur: 2 }, ..config(SEED) };
    let (k, f) = fresh();
    let (h, msg1): (Hello, _) = handshake::start(identity(), &[1], (1, 2), &f, None).unwrap();
    let (_, mut msg2) = Responder::accept(&cfg, &msg1).unwrap();
    assert_eq!(u16::from_be_bytes([msg2[1], msg2[2]]), 2);
    msg2[2] = 1;
    assert!(matches!(h.on_hello(&msg2, &dh(k, &msg2)), Err(Error::Version)));
}

fn record(sealer: &mut RecordSealer, id: u32, at: Instant, m: &Msg) -> Vec<u8> {
    let mut wire = Vec::new();
    proto::encode(m, &mut wire);
    let mut rec = id.to_be_bytes().to_vec();
    sealer.seal_at(at, &wire, &mut rec).unwrap();
    rec
}

fn refused(n: u64) -> Msg {
    Msg::Refused { req: n, code: 1, text: format!("r{n}") }
}

#[test]
fn records_open_across_a_key_change_and_a_skipped_generation_is_refused() {
    let (mut cl, mut studio) = common::connected();
    let (id, mut s) = studio.next_sealer().unwrap();
    let t0 = Instant::now();
    let hour = Duration::from_secs(3600);
    for g in 0..3u32 {
        let mut rec = record(&mut s, id, t0 + hour * g, &refused(g.into()));
        assert_eq!(u64::from_be_bytes(rec[4..12].try_into().unwrap()) >> 24, u64::from(g), "a new key each hour");
        assert_eq!(cl.recv(HOUR_MS * f64::from(g), &mut rec).unwrap(), Some(refused(g.into())));
    }

    // a relay drops every record under generation 1, so the next comes
    // under generation 2; the device's clock has not retired its key
    let (id, mut s) = studio.next_sealer().unwrap();
    let mut first = record(&mut s, id, t0, &refused(10));
    cl.recv(0.0, &mut first).unwrap();
    let _dropped = record(&mut s, id, t0 + hour, &refused(11));
    let mut skipped = record(&mut s, id, t0 + hour * 2, &refused(12));
    assert_eq!(cl.recv(0.0, &mut skipped), Err(Error::Replay));
}

#[test]
fn replayed_and_reordered_records_end_their_stream() {
    let (mut cl, mut studio) = common::connected();
    let t0 = Instant::now();
    let (id, mut s) = studio.next_sealer().unwrap();
    let a = record(&mut s, id, t0, &refused(1));
    cl.recv(0.0, &mut a.clone()).unwrap();
    assert_eq!(cl.recv(0.0, &mut a.clone()), Err(Error::Replay), "replayed");
    let mut b = record(&mut s, id, t0, &refused(2));
    assert_eq!(cl.recv(0.0, &mut b), Err(Error::StreamInUse), "a refused record ended the stream");

    let (id, mut s) = studio.next_sealer().unwrap();
    let (c, mut d) = (record(&mut s, id, t0, &refused(3)), record(&mut s, id, t0, &refused(4)));
    assert_eq!(cl.recv(0.0, &mut d), Err(Error::BadRecord), "the second record before the first");
    assert_eq!(cl.recv(0.0, &mut c.clone()), Err(Error::StreamInUse), "the first, too late");

    // a stream the window has slid past is closed, a new one opens
    let (id, mut s) = studio.next_sealer().unwrap();
    let e = record(&mut s, id, t0, &refused(5));
    let far = id + 1024;
    let mut f = studio.sealer(far).map(|mut s| record(&mut s, far, t0, &refused(6))).unwrap();
    assert_eq!(cl.recv(0.0, &mut f).unwrap(), Some(refused(6)));
    assert_eq!(cl.recv(0.0, &mut e.clone()), Err(Error::StreamInUse));
}
