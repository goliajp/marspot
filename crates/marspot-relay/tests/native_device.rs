mod common;

use grpcx_crypto::e2e::{DeviceKey, ProofForm, Responder, ResponderConfig};
use grpcx_crypto::{Ed25519KeyPair, Kx, X25519, fill_random};
use marspot_relay::wt_client::{DeviceCall, Event};
use marspot_remote::keys::{self, Table};
use marspot_remote::relay::link_put;
use marspot_remote::studio_link::{StudioLink, recv_within, send_within};
use marspot_remote_client::handshake::studio_ephemeral;
use marspot_remote_client::native::*;
use marspot_remote_proto::relay::{self as rp, LINK_DATA};
use marspot_remote_proto::{self as proto, ConvoMsg, Msg, Role};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use std::slice;
use std::time::Duration;

use common::{T, device, relay};

struct Native(*mut RemoteClient);

impl Native {
    fn output(&self) -> &[u8] {
        let mut len = 0;
        // SAFETY: the handle is live and no other caller uses it
        let out = unsafe { mr_native_output(self.0, &mut len) };
        assert!(!out.is_null());
        // SAFETY: the borrow ends before the next use of the handle
        unsafe { slice::from_raw_parts(out, len) }
    }

    fn handshake(&mut self, step: u32, input: &[u8]) -> &[u8] {
        // SAFETY: input comes from outside the handle's storage
        assert_eq!(unsafe { mr_native_handshake(self.0, step, input.as_ptr(), input.len()) }, 0);
        self.output()
    }

    fn read_before(&mut self, session: &str) -> &[u8] {
        // SAFETY: the handle is live and session storage is independent
        assert_eq!(unsafe { mr_native_read_before(self.0, 0.0, session.as_ptr(), session.len(), 9, 21, 10) }, 0);
        let (prefix, record) = self.output().split_first_chunk::<4>().unwrap();
        assert_eq!(u32::from_be_bytes(*prefix) as usize, record.len());
        record
    }

    fn receive(&mut self, record: &[u8]) -> &[u8] {
        // SAFETY: the record comes from the relay and cannot alias the handle
        assert_eq!(unsafe { mr_native_receive(self.0, 0.0, record.as_ptr(), record.len()) }, 0);
        self.output()
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: this object uniquely owns its live handle
        unsafe { mr_native_free(self.0) };
    }
}

fn next_device_data(call: &DeviceCall) -> Vec<u8> {
    let Event::Message(message) = call.recv(T).unwrap() else { panic!("device call ended") };
    assert_eq!(message.first(), Some(&LINK_DATA));
    message[1..].to_vec()
}

#[test]
fn native_device_reads_an_encrypted_conversation_page_through_the_relay() {
    let r = relay("native-page", true);
    let route_key = Ed25519KeyPair::generate().unwrap();
    let identity = Ed25519KeyPair::generate().unwrap();
    let public_identity = identity.public_key();
    let studio = StudioLink::connect(&r.ws, &route_key, Duration::from_secs(240)).unwrap();
    let call = device(&r, &rp::hex(&studio.route()));
    let (session, token) = studio.next_arrival().unwrap().unwrap();
    let (tx, rx) = studio.accept(session, &token).unwrap();

    let rng = SystemRandom::new();
    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
    let device = EcdsaKeyPair::from_pkcs8(algorithm, pkcs8.as_ref(), &rng).unwrap();
    let device_id = b"native-test";
    let device_key = DeviceKey { public_key: device.public_key().as_ref().try_into().unwrap(), form: ProofForm::Signature };
    keys::enroll(&r.dir, device_id, &device_key, "Native test").unwrap();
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
    call.send(&link_put(LINK_DATA, native.handshake(1, &start))).unwrap();
    let incoming = recv_within(&rx, T).unwrap().unwrap();
    assert_eq!(incoming[0], LINK_DATA);
    let (responder, hello) = Responder::accept(&cfg, &incoming[1..]).unwrap();
    send_within(&tx, &link_put(LINK_DATA, &hello), T).unwrap();
    let hello = next_device_data(&call);
    let mut answer = ephemeral.agree(&studio_ephemeral(&hello).unwrap()).unwrap();
    answer.extend(hello);
    let proof = device.sign(&rng, native.handshake(2, &answer)).unwrap();
    call.send(&link_put(LINK_DATA, native.handshake(3, proof.as_ref()))).unwrap();
    let incoming = recv_within(&rx, T).unwrap().unwrap();
    assert_eq!(incoming[0], LINK_DATA);
    let mut session = responder.finish(&cfg, &Table::read(&r.dir), &incoming[1..]).unwrap().session;

    let name = "native-history";
    call.send(&link_put(LINK_DATA, native.read_before(name))).unwrap();
    let mut record = recv_within(&rx, T).unwrap().unwrap();
    assert_eq!(record[0], LINK_DATA);
    let stream = u32::from_be_bytes(record[1..5].try_into().unwrap());
    let plain = session.opener(stream).unwrap().open(&mut record[5..]).unwrap();
    assert_eq!(proto::decode(plain).unwrap().unwrap().0, Msg::ConvoRead {
        req: 9, session: name.into(), before: Some(21), limit: 10, expand: None,
    });

    let private = "The native client alone reads this conversation text";
    let page = Msg::ConvoPage { req: 9, session: name.into(), older: true, expanded: false, msgs: vec![ConvoMsg {
        seq: 20, role: Role::Assistant, at: 1, text: private.into(), tool: String::new(), call_id: String::new(),
        status: None, truncated: false, full_len: 0,
    }] };
    let mut payload = Vec::new();
    proto::encode(&page, &mut payload);
    let (stream, mut sealer) = session.next_sealer().unwrap();
    let mut frame = stream.to_be_bytes().to_vec();
    sealer.seal(&payload, &mut frame).unwrap();
    send_within(&tx, &link_put(LINK_DATA, &frame), T).unwrap();
    let output = native.receive(&next_device_data(&call));
    assert_eq!(output, marspot_remote_client::json::to_json(&page).as_bytes());
    let captured = std::fs::read(r.dir.join("capture")).unwrap();
    assert!(captured.windows(frame.len()).any(|bytes| bytes == frame));
    assert!(!captured.windows(private.len()).any(|bytes| bytes == private.as_bytes()));
    call.close();
    assert!(recv_within(&rx, T).unwrap().is_none());
}
