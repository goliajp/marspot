//! The device side here against the studio side's responder (grpcx):
//! the handshake completes, records cross both ways and open as wire
//! messages, and a studio with another identity is refused.

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{DeviceKey, Devices, LaunchRecord, ProofForm, Responder, ResponderConfig, Verified, VersionRange};
use marspot_remote_client::handshake::{Fresh, studio_ephemeral};
use marspot_remote_client::{Client, Error};
use marspot_remote_proto::{self as proto, Coll, Msg};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

struct Table(Vec<u8>, [u8; 65]);

impl Devices for Table {
    fn device(&self, id: &[u8]) -> Option<DeviceKey> {
        (id == self.0).then_some(DeviceKey { public_key: self.1, form: ProofForm::Signature })
    }
    fn launch(&self, _: &[u8; 16]) -> Option<LaunchRecord> {
        None
    }
}

fn device_key() -> EcdsaKeyPair {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).unwrap()
}

fn sign(k: &EcdsaKeyPair, challenge: &[u8; 32]) -> [u8; 64] {
    k.sign(&SystemRandom::new(), challenge).unwrap().as_ref().try_into().unwrap()
}

/// A device ephemeral key and what message 1 carries of it.
fn fresh() -> (EphemeralPrivateKey, Fresh) {
    let rng = SystemRandom::new();
    let k = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
    let mut nonce = [0u8; 32];
    rng.fill(&mut nonce).unwrap();
    let ephemeral = k.compute_public_key().unwrap().as_ref().try_into().unwrap();
    (k, Fresh { ephemeral, nonce })
}

fn dh(k: EphemeralPrivateKey, msg2: &[u8]) -> [u8; 32] {
    let peer = studio_ephemeral(msg2).unwrap();
    agreement::agree_ephemeral(k, &UnparsedPublicKey::new(&X25519, &peer), |s| s.try_into().unwrap()).unwrap()
}

fn config(seed: [u8; 32]) -> ResponderConfig {
    ResponderConfig { identity: Ed25519KeyPair::from_seed(&seed).unwrap(), versions: VersionRange { min: 1, cur: 1 }, pairing: None, relying_party: None }
}

#[test]
fn the_studio_side_accepts_the_handshake_and_records_cross_both_ways() {
    let seed = [9u8; 32];
    let cfg = config(seed);
    let identity = Ed25519KeyPair::from_seed(&seed).unwrap().public_key();
    let key = device_key();
    let table = Table(vec![0xab, 0xcd], key.public_key().as_ref().try_into().unwrap());

    let mut cl = Client::default();
    let (k, f) = fresh();
    let msg1 = cl.start(identity, &[0xab, 0xcd], &f).unwrap();
    let (state, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let challenge = cl.hello(&msg2, &dh(k, &msg2)).unwrap();
    let msg3 = cl.finish(&sign(&key, &challenge)).unwrap();
    let done = state.finish(&cfg, &table, &msg3).unwrap();
    assert!(matches!(&done.verified, Verified::Device { device_id, .. } if device_id == &vec![0xab, 0xcd]));
    let mut studio = done.session;

    // device to studio, on the device's first stream
    let hello = Msg::Hello { min_compat: 1, current: 1 };
    let sub = Msg::Subscribe { coll: Coll::Convo, session: "s1".into(), cursor: None };
    let mut opener = None;
    for m in [&hello, &sub] {
        for mut part in cl.send(0.0, m).unwrap() {
            let id = u32::from_be_bytes(part[..4].try_into().unwrap());
            let o = opener.get_or_insert_with(|| studio.opener(id).unwrap());
            let plain = o.open(&mut part[4..]).unwrap();
            assert_eq!(&proto::decode(plain).unwrap().unwrap().0, m);
        }
    }

    // studio to device, on both of its streams
    let (control, mut sealer_c) = studio.next_sealer().unwrap();
    let (bulk, mut sealer_b) = studio.next_sealer().unwrap();
    let refused = Msg::Refused { req: 3, code: 2, text: "no".into() };
    for on_bulk in [false, true, false] {
        let (id, sealer) = if on_bulk { (bulk, &mut sealer_b) } else { (control, &mut sealer_c) };
        let mut wire = Vec::new();
        proto::encode(&refused, &mut wire);
        let mut rec = id.to_be_bytes().to_vec();
        sealer.seal(&wire, &mut rec).unwrap();
        assert_eq!(cl.recv(0.0, &mut rec).unwrap(), Some(refused.clone()));
    }
    let mut end = control.to_be_bytes().to_vec();
    sealer_c.seal_end(&mut end).unwrap();
    assert_eq!(cl.recv(0.0, &mut end).unwrap(), None, "the end of a stream carries no message");
}

#[test]
fn another_studio_is_refused_and_a_tampered_hello_does_not_open() {
    let cfg = config([9u8; 32]);
    let mut cl = Client::default();
    let (k, f) = fresh();
    let msg1 = cl.start([1u8; 32], &[1], &f).unwrap();
    let (_, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    assert_eq!(cl.hello(&msg2, &dh(k, &msg2)), Err(Error::WrongIdentity));

    let identity = Ed25519KeyPair::from_seed(&[9u8; 32]).unwrap().public_key();
    let (k, f) = fresh();
    let msg1 = cl.start(identity, &[1], &f).unwrap();
    let (_, mut msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let secret = dh(k, &msg2);
    let last = msg2.len() - 1;
    msg2[last] ^= 1;
    assert_eq!(cl.hello(&msg2, &secret), Err(Error::Decrypt));
    assert_eq!(cl.send(0.0, &Msg::Hello { min_compat: 1, current: 1 }).err(), Some(Error::State), "nothing is sent before a handshake");
}
