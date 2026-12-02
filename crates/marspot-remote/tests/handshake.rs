//! A device and the studio side over a real loopback WebSocket: the
//! handshake with the device table, hello, and a refusal that comes back
//! encrypted.  The shell is not running here, so a subscription is
//! refused; what is tested is the channel.

mod common;

use std::time::Duration;

use common::{device, dir, next, send, studio};
use grpcx_crypto::EcdsaP256;
use grpcx_crypto::e2e::Verified;
use marspot_remote::keys;
use marspot_remote_proto::{self as proto, Coll, Msg, refusal};

const HB: Duration = Duration::from_secs(20);

#[test]
fn a_recorded_device_is_served_over_the_encrypted_channel() {
    let d = dir("ok");
    let key = keys::identity(&d).unwrap();
    let (seed, public) = (*key.seed(), key.public_key());
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let dk = EcdsaP256::public_key_of(&pkcs8).unwrap();
    std::fs::write(d.join("devices.tsv"), format!("0a0b\t{}\tsig\tphone\n", keys::hex(&dk))).unwrap();
    let (addr, t) = studio(&d, seed, d.join("no-shell.sock"), HB);
    let (mut inp, mut out) = device(&addr, public, &[10, 11], &pkcs8).unwrap();
    let raw = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&raw);
    inp.tap = Some(Box::new(move |b| seen.lock().unwrap().extend_from_slice(b)));
    send(&mut out, &Msg::Hello { min_compat: 1, current: 1 });
    assert_eq!(next(&mut inp, &mut out), Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT });
    send(&mut out, &Msg::Subscribe { coll: Coll::Panes, session: String::new(), cursor: None });
    let Msg::Refused { code, text, .. } = next(&mut inp, &mut out) else { panic!("no refusal") };
    assert_eq!(code, refusal::BAD_REQUEST);
    assert!(text.contains("not reachable"), "{text}");
    let bytes = raw.lock().unwrap().clone();
    assert!(!bytes.windows(13).any(|w| w == b"not reachable"), "the refusal's text crossed the socket in the clear");
    out.close();
    assert!(matches!(t.join().unwrap(), Ok(Verified::Device { device_id, .. }) if device_id == vec![10, 11]));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_device_not_in_the_table_is_closed_on() {
    let d = dir("unknown");
    let key = keys::identity(&d).unwrap();
    let (seed, public) = (*key.seed(), key.public_key());
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let (addr, t) = studio(&d, seed, d.join("no-shell.sock"), HB);
    assert!(device(&addr, public, &[1], &pkcs8).and_then(|(mut i, _)| i.recv()).is_err() || t.join().unwrap().is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_device_expecting_another_studio_stops_at_its_identity() {
    let d = dir("wrong");
    let key = keys::identity(&d).unwrap();
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let (addr, t) = studio(&d, *key.seed(), d.join("no-shell.sock"), HB);
    let err = device(&addr, [7u8; 32], &[1], &pkcs8).err().expect("a wrong identity must not connect");
    assert!(err.to_string().contains("WrongIdentity"), "{err}");
    drop(t);
    let _ = std::fs::remove_dir_all(&d);
}
