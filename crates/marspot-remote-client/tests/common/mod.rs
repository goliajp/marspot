//! What the interop tests share: a device table, keys, and the studio
//! side's responder from grpcx driven through one handshake.

#![allow(dead_code)] // each test file uses its own part of this

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{DeviceKey, Devices, LaunchRecord, ProofForm, Responder, ResponderConfig, Session as StudioSession, VersionRange};
use marspot_remote_client::Client;
use marspot_remote_client::handshake::{Fresh, studio_ephemeral};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

pub struct Table(pub Vec<u8>, pub [u8; 65]);

impl Devices for Table {
    fn device(&self, id: &[u8]) -> Option<DeviceKey> {
        (id == self.0).then_some(DeviceKey { public_key: self.1, form: ProofForm::Signature })
    }
    fn launch(&self, _: &[u8; 16]) -> Option<LaunchRecord> {
        None
    }
}

pub fn device_key() -> EcdsaKeyPair {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).unwrap()
}

pub fn sign(k: &EcdsaKeyPair, challenge: &[u8; 32]) -> [u8; 64] {
    k.sign(&SystemRandom::new(), challenge).unwrap().as_ref().try_into().unwrap()
}

/// A device ephemeral key and what message 1 carries of it.
pub fn fresh() -> (EphemeralPrivateKey, Fresh) {
    let rng = SystemRandom::new();
    let k = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
    let mut nonce = [0u8; 32];
    rng.fill(&mut nonce).unwrap();
    let ephemeral = k.compute_public_key().unwrap().as_ref().try_into().unwrap();
    (k, Fresh { ephemeral, nonce })
}

pub fn dh(k: EphemeralPrivateKey, msg2: &[u8]) -> [u8; 32] {
    let peer = studio_ephemeral(msg2).unwrap();
    agreement::agree_ephemeral(k, &UnparsedPublicKey::new(&X25519, &peer), |s| s.try_into().unwrap()).unwrap()
}

pub fn config(seed: [u8; 32]) -> ResponderConfig {
    ResponderConfig { identity: Ed25519KeyPair::from_seed(&seed).unwrap(), versions: VersionRange { min: 1, cur: 1 }, pairing: None, relying_party: None }
}

pub const SEED: [u8; 32] = [9u8; 32];
pub const DEVICE: [u8; 2] = [0xab, 0xcd];

pub fn identity() -> [u8; 32] {
    Ed25519KeyPair::from_seed(&SEED).unwrap().public_key()
}

/// A device client and the studio's session, after a full handshake.
pub fn connected() -> (Client, StudioSession) {
    let cfg = config(SEED);
    let key = device_key();
    let table = Table(DEVICE.to_vec(), key.public_key().as_ref().try_into().unwrap());
    let mut cl = Client::default();
    let (k, f) = fresh();
    let msg1 = cl.start(identity(), &DEVICE, &f, None).unwrap();
    let (state, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let challenge = cl.hello(&msg2, &dh(k, &msg2)).unwrap();
    let msg3 = cl.finish(&sign(&key, &challenge)).unwrap();
    (cl, state.finish(&cfg, &table, &msg3).unwrap().session)
}
