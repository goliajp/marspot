//! Pairing from the device side here against the studio side's
//! responder (grpcx) holding a pairing offer: the right key pairs and
//! records the device's public key, a wrong key or no open offer does
//! not, and a paired session carries records like a full one.

mod common;

use common::{SEED, Table, config, device_key, dh, fresh, identity, sign};
use grpcx_crypto::e2e::{PairingOffer, Responder, Secret32, Verified};
use marspot_remote_client::handshake::Pair;
use marspot_remote_client::{Client, Error};
use marspot_remote_proto::{self as proto, Msg};
use ring::signature::KeyPair;

const KEY: [u8; 32] = [5u8; 32];

fn pair(public: &[u8]) -> Pair {
    Pair { key: KEY, device_public: public.try_into().unwrap() }
}

#[test]
fn the_pairing_key_pairs_a_new_device_and_its_records_open() {
    let mut cfg = config(SEED);
    cfg.pairing = Some(PairingOffer::new(Secret32::from_bytes(KEY)));
    let key = device_key();
    let public = key.public_key().as_ref().to_vec();
    let mut cl = Client::default();
    let (k, f) = fresh();
    let msg1 = cl.start(identity(), &[7, 7], &f, Some(pair(&public))).unwrap();
    assert_eq!(msg1[5], 1, "message 1 asks to pair");
    let (state, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let challenge = cl.hello(&msg2, &dh(k, &msg2)).unwrap();
    let msg3 = cl.finish(&sign(&key, &challenge)).unwrap();
    let empty = Table(Vec::new(), [0; 65]);
    let done = state.finish(&cfg, &empty, &msg3).unwrap();
    match &done.verified {
        Verified::Paired { device_id, key } => {
            assert_eq!(device_id, &vec![7, 7]);
            assert_eq!(key.public_key.as_slice(), public.as_slice());
        }
        v => panic!("not paired: {v:?}"),
    }
    let mut studio = done.session;
    let hello = Msg::Hello { min_compat: 1, current: 1 };
    let mut part = cl.send(0.0, &hello).unwrap().remove(0);
    let id = u32::from_be_bytes(part[..4].try_into().unwrap());
    let plain = studio.opener(id).unwrap().open(&mut part[4..]).unwrap().to_vec();
    assert_eq!(proto::decode(&plain).unwrap().unwrap().0, hello);
}

#[test]
fn another_pairing_key_or_no_offer_pairs_nothing() {
    let key = device_key();
    let public = key.public_key().as_ref().to_vec();
    let empty = Table(Vec::new(), [0; 65]);

    let mut cfg = config(SEED);
    cfg.pairing = Some(PairingOffer::new(Secret32::from_bytes([6u8; 32])));
    let mut cl = Client::default();
    let (k, f) = fresh();
    let msg1 = cl.start(identity(), &[7], &f, Some(pair(&public))).unwrap();
    let (_, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    assert_eq!(cl.hello(&msg2, &dh(k, &msg2)), Err(Error::Decrypt), "the studio's hello is sealed under the other key");

    let cfg = config(SEED);
    let (_, f) = fresh();
    let msg1 = cl.start(identity(), &[7], &f, Some(pair(&public))).unwrap();
    assert!(Responder::accept(&cfg, &msg1).is_err(), "no offer is open");

    // a full handshake's message 3 does not pair, even with an offer open
    let mut cfg = config(SEED);
    cfg.pairing = Some(PairingOffer::new(Secret32::from_bytes(KEY)));
    let (k, f) = fresh();
    let msg1 = cl.start(identity(), &[7], &f, None).unwrap();
    let (state, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let challenge = cl.hello(&msg2, &dh(k, &msg2)).unwrap();
    let msg3 = cl.finish(&sign(&key, &challenge)).unwrap();
    assert!(state.finish(&cfg, &empty, &msg3).is_err(), "an unknown device without pairing");
}
