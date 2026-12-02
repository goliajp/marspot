//! A device and the studio side over a real loopback WebSocket: the
//! handshake with the device table, hello, and a refusal that comes back
//! encrypted.  The shell is not running here, so a subscription is
//! refused; what is tested is the channel.

use std::io;
use std::net::TcpListener;
use std::path::PathBuf;

use grpcx_crypto::e2e::{DeviceProof, InitiatorConfig, InitiatorMode, ResponderConfig, Verified};
use grpcx_crypto::{EcdsaP256, Ed25519KeyPair};
use marspot_remote::{E2E_VERSIONS, keys, link, serve, ws};
use marspot_remote_proto::{self as proto, Coll, Msg, refusal};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-remote-hs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The studio side of one connection, on a thread; its verdict.
fn studio(d: &std::path::Path, seed: [u8; 32]) -> (String, std::thread::JoinHandle<io::Result<Verified>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let d = d.to_path_buf();
    let t = std::thread::spawn(move || {
        let (s, _) = listener.accept()?;
        let (mut r, mut w) = ws::accept(s)?;
        let cfg = ResponderConfig { identity: Ed25519KeyPair::from_seed(&seed).unwrap(), versions: E2E_VERSIONS, pairing: None, relying_party: None };
        let table = keys::Table::read(&d);
        let done = match link::respond(&mut r, &mut w, &cfg, &table) {
            Ok(done) => done,
            Err(e) => {
                w.close();
                return Err(e);
            }
        };
        let verified = done.verified.clone();
        let (inp, out) = link::split(r, w, done.session)?;
        serve::run(&serve::Device { control: d.join("no-shell.sock"), epoch: 1, name: "t".into() }, inp, out);
        Ok(verified)
    });
    (addr, t)
}

fn device(addr: &str, identity: [u8; 32], id: &[u8], pkcs8: &[u8]) -> io::Result<(link::In, link::Out)> {
    let (mut r, mut w) = ws::connect(addr, "/")?;
    let cfg = InitiatorConfig { responder_identity: identity, versions: E2E_VERSIONS, mode: InitiatorMode::Full { device_id: id.to_vec() } };
    let done = link::initiate(&mut r, &mut w, cfg, |c| EcdsaP256::sign_der(pkcs8, c).map(DeviceProof::Der).map_err(|e| io::Error::other(format!("{e:?}"))))?;
    link::split(r, w, done.session)
}

fn send(out: &mut link::Out, m: &Msg) {
    let mut b = Vec::new();
    proto::encode(m, &mut b);
    out.send(link::CONTROL, &b).unwrap();
}

fn next(inp: &mut link::In) -> Msg {
    match inp.recv().unwrap() {
        link::Incoming::Record(_, b) => proto::decode(&b).unwrap().unwrap().0,
        _ => panic!("the channel ended"),
    }
}

#[test]
fn a_recorded_device_is_served_over_the_encrypted_channel() {
    let d = dir("ok");
    let key = keys::identity(&d).unwrap();
    let (seed, public) = (*key.seed(), key.public_key());
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let dk = EcdsaP256::public_key_of(&pkcs8).unwrap();
    std::fs::write(d.join("devices.tsv"), format!("0a0b\t{}\tsig\tphone\n", keys::hex(&dk))).unwrap();
    let (addr, t) = studio(&d, seed);
    let (mut inp, mut out) = device(&addr, public, &[10, 11], &pkcs8).unwrap();
    let raw = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&raw);
    inp.tap = Some(Box::new(move |b| seen.lock().unwrap().extend_from_slice(b)));
    send(&mut out, &Msg::Hello { min_compat: 1, current: 1 });
    assert_eq!(next(&mut inp), Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT });
    send(&mut out, &Msg::Subscribe { coll: Coll::Panes, session: String::new(), cursor: None });
    let Msg::Refused { code, text, .. } = next(&mut inp) else { panic!("no refusal") };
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
    let (addr, t) = studio(&d, seed);
    assert!(device(&addr, public, &[1], &pkcs8).and_then(|(mut i, _)| i.recv()).is_err() || t.join().unwrap().is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_device_expecting_another_studio_stops_at_its_identity() {
    let d = dir("wrong");
    let key = keys::identity(&d).unwrap();
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let (addr, t) = studio(&d, *key.seed());
    let err = device(&addr, [7u8; 32], &[1], &pkcs8).err().expect("a wrong identity must not connect");
    assert!(err.to_string().contains("WrongIdentity"), "{err}");
    drop(t);
    let _ = std::fs::remove_dir_all(&d);
}
