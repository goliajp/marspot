//! Pairing through the studio's admission over a real loopback
//! WebSocket: a device pairs, pairs again with the key it is recorded
//! with (its first pairing cut off before it saw the studio take it),
//! and a pairing under its id with another key is refused with the
//! reason, as is one with no offer open.

mod common;

use std::io;
use std::net::TcpListener;
use std::path::Path;

use common::{accept_opts, dir};
use grpcx_crypto::EcdsaP256;
use grpcx_crypto::e2e::{DeviceProof, InitiatorConfig, InitiatorMode, Secret32};
use marspot_remote::admit::Admission;
use marspot_remote::{E2E_VERSIONS, keys, link, pairing, ws};
use marspot_remote_proto::pairing::Pairing;

const ID: [u8; 2] = [10, 11];

/// One pairing handshake of `pkcs8` with the pairing key `key`: the
/// studio's verdict (how it let the device in, or why not).
fn pair(d: &Path, key: [u8; 32], pkcs8: &[u8]) -> Result<&'static str, String> {
    let identity = keys::identity(d).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let adm = Admission::new(d.to_path_buf(), *identity.seed());
    let studio = std::thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        let (mut r, mut w) = ws::accept(s, &accept_opts(&[])).unwrap();
        adm.admit(&mut r, &mut w).map(|a| a.how).map_err(|e| e.to_string())
    });
    let (mut r, mut w) = ws::connect(&addr, "/").unwrap();
    let mode = InitiatorMode::Pair { device_id: ID.to_vec(), device_public: EcdsaP256::public_key_of(pkcs8).unwrap(), pairing_key: Secret32::from_bytes(key) };
    let cfg = InitiatorConfig { responder_identity: identity.public_key(), versions: E2E_VERSIONS, mode };
    let sent = link::initiate(&mut r, &mut w, cfg, |c| EcdsaP256::sign_der(pkcs8, c).map(DeviceProof::Der).map_err(|e| io::Error::other(format!("{e:?}"))));
    drop((r, w, sent));
    studio.join().unwrap()
}

fn offer(d: &Path) -> [u8; 32] {
    Pairing::decode(&pairing::offer(d, "relay.example:4433").unwrap()).unwrap().key
}

#[test]
fn a_device_pairs_again_with_its_key_and_another_key_is_refused_with_the_reason() {
    let d = dir("pair-again");
    let own = EcdsaP256::generate_pkcs8().unwrap();
    assert_eq!(pair(&d, offer(&d), &own), Ok("pair"));
    let table = std::fs::read_to_string(d.join("devices.tsv")).unwrap();
    assert_eq!(pairing::open_offer(&d), None, "a pairing closes its offer");

    assert_eq!(pair(&d, offer(&d), &own), Ok("pair again"));
    assert_eq!(std::fs::read_to_string(d.join("devices.tsv")).unwrap(), table, "the line is kept");
    assert_eq!(pairing::open_offer(&d), None, "pairing again closes its offer too");

    let other = EcdsaP256::generate_pkcs8().unwrap();
    let got = pair(&d, offer(&d), &other);
    assert!(got.as_ref().is_err_and(|e| e.contains("device-other-key")), "{got:?}");
    assert_eq!(std::fs::read_to_string(d.join("devices.tsv")).unwrap(), table, "another key changes nothing");

    pairing::close(&d);
    let got = pair(&d, [5; 32], &own);
    assert!(got.as_ref().is_err_and(|e| e.contains("pairing-closed")), "{got:?}");
    let _ = std::fs::remove_dir_all(&d);
}
