mod common;

use std::ffi::c_void;
use std::slice;
use std::sync::Mutex;
use std::time::Duration;

use grpcx_crypto::e2e::{DeviceKey, ProofForm, Responder, ResponderConfig};
use grpcx_crypto::{Ed25519KeyPair, Kx, X25519, fill_random};
use marspot_remote::keys::{self, Table};
use marspot_remote::relay::link_put;
use marspot_remote::studio_link::{StudioLink, recv_within, send_within};
use marspot_remote_client::handshake::studio_ephemeral;
use marspot_remote_client::link_abi::*;
use marspot_remote_client::native::*;
use marspot_remote_proto::relay::LINK_DATA;
use marspot_remote_proto::{self as proto, Msg};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

use common::{Fixture, T, relay};

/// What the test's stand-in for the platform trust store saw and says.
struct Trust {
    leaf: Vec<u8>,
    refuse: Option<&'static str>,
    seen: Mutex<Vec<(usize, String)>>,
}

unsafe extern "C" fn check(
    context: *mut c_void,
    der: *const *const u8,
    der_len: *const usize,
    count: usize,
    name: *const u8,
    name_len: usize,
    reason: *mut u8,
    reason_cap: usize,
    reason_len: *mut usize,
) -> u32 {
    // SAFETY: the test passes a live `Trust` and the core valid arrays
    let (trust, ders, lens, name) = unsafe {
        (&*(context as *const Trust), slice::from_raw_parts(der, count), slice::from_raw_parts(der_len, count), slice::from_raw_parts(name, name_len))
    };
    // SAFETY: each certificate is readable for its length
    let leaf = unsafe { slice::from_raw_parts(ders[0], lens[0]) };
    trust.seen.lock().unwrap().push((count, String::from_utf8(name.to_vec()).unwrap()));
    let why = match trust.refuse {
        Some(why) => why,
        None if leaf == trust.leaf => return 0,
        None => "not the relay's certificate",
    };
    let n = why.len().min(reason_cap);
    // SAFETY: the reason buffer holds `reason_cap` writable bytes
    unsafe {
        std::ptr::copy_nonoverlapping(why.as_ptr(), reason, n);
        reason_len.write(n);
    }
    1
}

fn trust(r: &Fixture, refuse: Option<&'static str>) -> Box<Trust> {
    let pem = std::fs::read(r.dir.join("cert.pem")).unwrap();
    let leaf = grpcx_crypto::pem::certificates(&pem).unwrap().remove(0);
    Box::new(Trust { leaf, refuse, seen: Mutex::default() })
}

struct Link(*mut RemoteLink);

// SAFETY: the link's functions are made for use from several threads
unsafe impl Send for Link {}
// SAFETY: as above
unsafe impl Sync for Link {}

impl Link {
    fn connect(r: &Fixture, trust: &Trust, route: &[u8]) -> Link {
        // SAFETY: `trust` outlives the link in every test
        let link = Link(unsafe { mr_link_new(check, trust as *const Trust as *mut c_void) });
        // SAFETY: the inputs are readable for their lengths
        assert_eq!(unsafe { mr_link_connect(link.0, r.wt.as_ptr(), r.wt.len(), route.as_ptr(), route.len()) }, 0);
        link
    }

    fn send(&self, message: &[u8]) {
        // SAFETY: the message is readable for its length
        assert_eq!(unsafe { mr_link_send(self.0, message.as_ptr(), message.len()) }, 0);
    }

    fn receive(&self) -> Result<Vec<u8>, (u32, String)> {
        // SAFETY: only this thread receives
        let status = unsafe { mr_link_receive(self.0) };
        let mut len = 0;
        // SAFETY: as above
        let at = unsafe { mr_link_received(self.0, &mut len) };
        // SAFETY: the output stays put until the next receive
        let out = if len == 0 { Vec::new() } else { unsafe { slice::from_raw_parts(at, len) }.to_vec() };
        if status == 0 { Ok(out) } else { Err((status, String::from_utf8(out).unwrap())) }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // SAFETY: no call runs on the link any more
        unsafe { mr_link_free(self.0) };
    }
}

struct Native(*mut RemoteClient);

impl Native {
    fn step(&mut self, step: u32, input: &[u8]) -> Vec<u8> {
        // SAFETY: input comes from outside the handle's storage
        assert_eq!(unsafe { mr_native_handshake(self.0, step, input.as_ptr(), input.len()) }, 0);
        let mut len = 0;
        // SAFETY: the handle is live
        let out = unsafe { mr_native_output(self.0, &mut len) };
        // SAFETY: copied before the next use of the handle
        unsafe { slice::from_raw_parts(out, len) }.to_vec()
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: this object owns its live handle
        unsafe { mr_native_free(self.0) };
    }
}

#[test]
fn a_native_link_carries_the_handshake_and_a_record_through_the_relay() {
    let r = relay("link-page", false);
    let (route_key, identity) = (Ed25519KeyPair::generate().unwrap(), Ed25519KeyPair::generate().unwrap());
    let public_identity = identity.public_key();
    let studio = StudioLink::connect(&r.ws, &route_key, Duration::from_secs(240)).unwrap();
    let trust = trust(&r, None);
    let link = Link::connect(&r, &trust, &studio.route());

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let device = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).unwrap();
    let device_id = b"native-link";
    let key = DeviceKey { public_key: device.public_key().as_ref().try_into().unwrap(), form: ProofForm::Signature };
    keys::enroll(&r.dir, device_id, &key, "Native link").unwrap();
    let cfg = ResponderConfig { identity, versions: marspot_remote::E2E_VERSIONS, pairing: None, relying_party: None };

    let mut native = Native(mr_native_new());
    let (ephemeral, public) = X25519::keypair().unwrap();
    let mut nonce = [0; 32];
    fill_random(&mut nonce).unwrap();
    let mut start = public_identity.to_vec();
    start.extend(public);
    start.extend(nonce);
    start.push(0);
    start.extend(device_id);
    link.send(&native.step(1, &start));
    let (session, token) = studio.next_arrival().unwrap().unwrap();
    let (tx, rx) = studio.accept(session, &token).unwrap();
    let incoming = recv_within(&rx, T).unwrap().unwrap();
    let (responder, hello) = Responder::accept(&cfg, &incoming[1..]).unwrap();
    send_within(&tx, &link_put(LINK_DATA, &hello), T).unwrap();
    let hello = link.receive().unwrap();
    let mut answer = ephemeral.agree(&studio_ephemeral(&hello).unwrap()).unwrap();
    answer.extend(hello);
    let proof = device.sign(&rng, &native.step(2, &answer)).unwrap();
    link.send(&native.step(3, proof.as_ref()));
    let incoming = recv_within(&rx, T).unwrap().unwrap();
    let mut session = responder.finish(&cfg, &Table::read(&r.dir), &incoming[1..]).unwrap().session;

    let hello = Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT };
    let mut payload = Vec::new();
    proto::encode(&hello, &mut payload);
    let (stream, mut sealer) = session.next_sealer().unwrap();
    let mut frame = stream.to_be_bytes().to_vec();
    sealer.seal(&payload, &mut frame).unwrap();
    send_within(&tx, &link_put(LINK_DATA, &frame), T).unwrap();
    let mut record = link.receive().unwrap();
    // SAFETY: the record is this test's own buffer
    assert_eq!(unsafe { mr_native_receive(native.0, 0.0, record.as_mut_ptr(), record.len()) }, 0);
    let seen = trust.seen.lock().unwrap().clone();
    assert_eq!(seen, [(1, "127.0.0.1".to_string())]);

    drop(tx);
    let ended = link.receive().unwrap_err();
    assert!(ended.0 == 23 || ended.0 == 24, "{ended:?}");
    assert_eq!(mr_link_retryable(ended.0), 1);
}

#[test]
fn a_chain_the_platform_refuses_ends_the_link_with_its_reason() {
    let r = relay("link-untrusted", false);
    let trust = trust(&r, Some("the chain ends at an untrusted root"));
    let link = Link::connect(&r, &trust, &[7; 16]);
    let (status, why) = link.receive().unwrap_err();
    assert_eq!((status, why.as_str()), (22, "the chain ends at an untrusted root"));
    assert_eq!(mr_link_retryable(status), 0);
}

#[test]
fn a_route_without_a_studio_reads_as_offline() {
    let r = relay("link-offline", false);
    let trust = trust(&r, None);
    let link = Link::connect(&r, &trust, &[9; 16]);
    let (status, why) = link.receive().unwrap_err();
    assert_eq!(status, 20, "{why}");
    assert!(why.starts_with("studio offline"), "{why}");
}

#[test]
fn closing_a_link_releases_a_receive_waiting_on_another_thread() {
    let r = relay("link-close", false);
    let route_key = Ed25519KeyPair::generate().unwrap();
    let studio = StudioLink::connect(&r.ws, &route_key, Duration::from_secs(240)).unwrap();
    let trust = trust(&r, None);
    let link = Link::connect(&r, &trust, &studio.route());
    link.send(b"x");
    let (session, token) = studio.next_arrival().unwrap().unwrap();
    let _accepted = studio.accept(session, &token).unwrap();
    std::thread::scope(|s| {
        let waiting = s.spawn(|| link.receive());
        std::thread::sleep(Duration::from_millis(300));
        // SAFETY: the link is live; closing is safe beside a receive
        unsafe { mr_link_close(link.0) };
        let (status, _) = waiting.join().unwrap().unwrap_err();
        assert_eq!(status, 24);
    });
}

#[test]
fn a_connect_that_finishes_after_close_leaves_the_link_closed() {
    let r = relay("link-close-connect", false);
    let trust = trust(&r, None);
    // SAFETY: `trust` outlives the link
    let link = Link(unsafe { mr_link_new(check, &*trust as *const Trust as *mut c_void) });
    // SAFETY: the link is live
    unsafe { mr_link_close(link.0) };
    let route = [9u8; 16];
    // SAFETY: the inputs are readable for their lengths
    let status = unsafe { mr_link_connect(link.0, r.wt.as_ptr(), r.wt.len(), route.as_ptr(), route.len()) };
    let mut len = 0;
    // SAFETY: only this thread connects and reads the failure
    let at = unsafe { mr_link_failure(link.0, &mut len) };
    // SAFETY: the failure text stays put until the next connect or send
    let why = String::from_utf8(unsafe { slice::from_raw_parts(at, len) }.to_vec()).unwrap();
    assert_eq!((status, why.as_str()), (24, "the link was closed"));
    // nothing was installed, so a receive reports the link unconnected
    let (status, why) = link.receive().unwrap_err();
    assert_eq!(status, 24, "{why}");
}
