//! A studio side and a device over a real loopback WebSocket, for the
//! integration tests.

#![allow(dead_code)] // each test file uses a part

use std::io;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grpcx_crypto::e2e::{DeviceProof, InitiatorConfig, InitiatorMode, ResponderConfig, Verified};
use grpcx_crypto::{EcdsaP256, Ed25519KeyPair};
use marspot_remote::{E2E_VERSIONS, keys, link, serve, ws};
use marspot_remote_proto::{self as proto, Msg};

pub fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-remote-t-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A studio key and one recorded device: (studio seed, studio public
/// key, device pkcs8).
pub fn paired(d: &Path) -> ([u8; 32], [u8; 32], Vec<u8>) {
    let key = keys::identity(d).unwrap();
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let dk = EcdsaP256::public_key_of(&pkcs8).unwrap();
    std::fs::write(d.join("devices.tsv"), format!("0a0b\t{}\tsig\tphone\n", keys::hex(&dk))).unwrap();
    (*key.seed(), key.public_key(), pkcs8)
}

pub fn accept_opts(origins: &[String]) -> ws::Accept<'_> {
    ws::Accept { deadline: Instant::now() + Duration::from_secs(10), write_within: Duration::from_secs(10), origins }
}

/// The studio side of one connection, on a thread; its verdict.
pub fn studio(d: &Path, seed: [u8; 32], control: PathBuf, heartbeat: Duration) -> (String, std::thread::JoinHandle<io::Result<Verified>>) {
    studio_with(d, seed, control, heartbeat, Duration::from_secs(10))
}

/// [`studio`] with how long the shell has to answer a request.
pub fn studio_with(d: &Path, seed: [u8; 32], control: PathBuf, heartbeat: Duration, answer_within: Duration) -> (String, std::thread::JoinHandle<io::Result<Verified>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let d = d.to_path_buf();
    let t = std::thread::spawn(move || {
        let (s, _) = listener.accept()?;
        let (mut r, mut w) = ws::accept(s, &accept_opts(&[]))?;
        let cfg = ResponderConfig { identity: Ed25519KeyPair::from_seed(&seed).unwrap(), versions: E2E_VERSIONS, pairing: None, relying_party: None };
        let table = keys::Table::read(&d);
        let done = match link::respond(&mut r, &mut w, &cfg, &table) {
            Ok(done) => done,
            Err(e) => {
                w.close();
                return Err(e);
            }
        };
        r.set_deadline(None);
        let verified = done.verified.clone();
        let (inp, out) = link::split(r, w, done.session)?;
        serve::run(&serve::Device { control, epoch: 1, name: "t".into(), heartbeat, answer_within }, inp, out);
        Ok(verified)
    });
    (addr, t)
}

pub fn device(addr: &str, identity: [u8; 32], id: &[u8], pkcs8: &[u8]) -> io::Result<(link::In, link::Out)> {
    let (mut r, mut w) = ws::connect(addr, "/")?;
    let cfg = InitiatorConfig { responder_identity: identity, versions: E2E_VERSIONS, mode: InitiatorMode::Full { device_id: id.to_vec() } };
    let done = link::initiate(&mut r, &mut w, cfg, |c| EcdsaP256::sign_der(pkcs8, c).map(DeviceProof::Der).map_err(|e| io::Error::other(format!("{e:?}"))))?;
    link::split(r, w, done.session)
}

pub fn send(out: &mut link::Out, m: &Msg) {
    let mut b = Vec::new();
    proto::encode(m, &mut b);
    out.send(link::CONTROL, &b).unwrap();
}

/// The next message, answering pings on the way.
pub fn next(inp: &mut link::In, out: &mut link::Out) -> Msg {
    loop {
        match inp.recv().unwrap() {
            link::Incoming::Record(_, b) => return proto::decode(&b).unwrap().unwrap().0,
            link::Incoming::Ping(p) => out.pong(&p).unwrap(),
            link::Incoming::Pong => {}
            link::Incoming::Closed => panic!("the channel ended"),
        }
    }
}

/// A connected device that said hello.
pub fn hello(addr: &str, public: [u8; 32], pkcs8: &[u8]) -> (link::In, link::Out) {
    let (mut inp, mut out) = device(addr, public, &[10, 11], pkcs8).unwrap();
    send(&mut out, &Msg::Hello { min_compat: 1, current: 1 });
    assert!(matches!(next(&mut inp, &mut out), Msg::Hello { .. }));
    (inp, out)
}
