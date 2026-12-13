#![cfg(feature = "native-ffi")]

mod common;

use common::{DEVICE, SEED, Table, config, device_key, dh, fresh, identity, sign};
use grpcx_crypto::e2e::{DeviceKey, Devices, LaunchRecord, Responder, Secret32, Session, Verified};
use marspot_remote_client::{Error, native::*};
use marspot_remote_proto::{self as proto, Coll, Cursor, Msg};
use ring::signature::KeyPair;
use std::mem::MaybeUninit;
use std::ptr;
use std::slice;

struct Handle(*mut RemoteClient);

impl Handle {
    fn new() -> Self {
        Self(mr_native_new())
    }

    fn handshake(&self, step: u32, input: &[u8]) -> Result<Vec<u8>, u32> {
        let result = unsafe { mr_native_handshake(self.0, step, input.as_ptr(), input.len()) };
        if result == 0 {
            Ok(self.output())
        } else {
            Err(result)
        }
    }

    fn output(&self) -> Vec<u8> {
        let mut len = MaybeUninit::uninit();
        let bytes = unsafe { mr_native_output(self.0, len.as_mut_ptr()) };
        let len = unsafe { len.assume_init() };
        if len == 0 {
            assert!(bytes.is_null());
            return Vec::new();
        }
        assert!(!bytes.is_null());
        unsafe { slice::from_raw_parts(bytes, len).to_vec() }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { mr_native_free(self.0) };
    }
}

#[test]
fn native_client_subscribes_and_receives_a_pane_snapshot() {
    let device = device_key();
    let table = Table(
        DEVICE.to_vec(),
        device.public_key().as_ref().try_into().unwrap(),
    );
    let cfg = config(SEED);
    let (secret, fresh) = fresh();
    let handle = Handle::new();
    let idle = Handle::new();
    let mut input = identity().to_vec();
    input.extend(fresh.ephemeral);
    input.extend(fresh.nonce);
    input.push(0);
    input.extend(DEVICE);
    let msg1 = handle.handshake(1, &input).unwrap();

    let (responder, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let mut input = dh(secret, &msg2).to_vec();
    input.extend(msg2);
    let challenge = handle.handshake(2, &input).unwrap();
    let msg3 = handle
        .handshake(3, &sign(&device, &challenge.try_into().unwrap()))
        .unwrap();
    let mut studio = responder.finish(&cfg, &table, &msg3).unwrap().session;
    assert_eq!(
        unsafe { mr_native_say_hello(idle.0, 0.0) },
        Error::State as u32
    );
    assert!(idle.output().is_empty());

    assert_eq!(unsafe { mr_native_say_hello(handle.0, 0.0) }, 0);
    let mut hello = handle.output();
    let frame_len = u32::from_be_bytes(hello[..4].try_into().unwrap()) as usize;
    assert_eq!(frame_len + 4, hello.len());
    let id = u32::from_be_bytes(hello[4..8].try_into().unwrap());
    let mut opener = studio.opener(id).unwrap();
    let decoded = proto::decode(opener.open(&mut hello[8..]).unwrap())
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        decoded,
        Msg::Hello {
            min_compat: proto::MIN_COMPAT,
            current: proto::CURRENT
        }
    );

    assert_eq!(
        unsafe { mr_native_follow(handle.0, 0.0, 1, ptr::null(), 0, 0, 0, 0) },
        0
    );
    let mut subscription = handle.output();
    let decoded = proto::decode(opener.open(&mut subscription[8..]).unwrap())
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        decoded,
        Msg::Subscribe {
            coll: Coll::Panes,
            session: String::new(),
            cursor: None
        }
    );

    let name = b"session-123";
    assert_eq!(
        unsafe { mr_native_read_before(handle.0, 0.0, name.as_ptr(), name.len(), 7, 0, 25) },
        0
    );
    let mut page = handle.output();
    assert_eq!(
        proto::decode(opener.open(&mut page[8..]).unwrap()).unwrap().unwrap().0,
        Msg::ConvoRead { req: 7, session: "session-123".into(), before: Some(0), limit: 25, expand: None }
    );
    assert_eq!(unsafe { mr_native_expand(handle.0, 0.0, name.as_ptr(), name.len(), 8, 19) }, 0);
    let mut expand = handle.output();
    assert_eq!(
        proto::decode(opener.open(&mut expand[8..]).unwrap()).unwrap().unwrap().0,
        Msg::ConvoRead { req: 8, session: "session-123".into(), before: None, limit: 1, expand: Some(19) }
    );
    assert_eq!(
        unsafe { mr_native_expand(handle.0, 0.0, ptr::null(), 0, 8, 19) },
        Error::Malformed as u32
    );
    assert!(handle.output().is_empty());

    let (stream, mut sealer) = studio.next_sealer().unwrap();
    let message = Msg::PanesSnapshot {
        cursor: Cursor { epoch: 7, rev: 9 },
        rows: Vec::new(),
    };
    let mut payload = Vec::new();
    proto::encode(&message, &mut payload);
    let mut frame = stream.to_be_bytes().to_vec();
    sealer.seal(&payload, &mut frame).unwrap();
    let receive = || unsafe { mr_native_receive(handle.0, 0.0, frame.as_ptr(), frame.len()) };
    assert_eq!(receive(), 0);
    assert_eq!(
        handle.output(),
        marspot_remote_client::json::to_json(&message).as_bytes()
    );
    assert_eq!(receive(), Error::Replay as u32);
    assert!(handle.output().is_empty());

    assert_eq!(handle.handshake(1, &[]), Err(Error::Malformed as u32));
    assert_eq!(
        unsafe { mr_native_say_hello(handle.0, 0.0) },
        Error::State as u32
    );
}

#[test]
fn invalid_operation_clears_the_previous_output() {
    let handle = Handle::new();
    let mut input = vec![0; 97];
    input.extend(DEVICE);
    assert!(!handle.handshake(1, &input).unwrap().is_empty());
    assert_eq!(handle.handshake(0, &[]), Err(Error::Malformed as u32));
    assert!(handle.output().is_empty());
}

#[test]
fn null_handle_reports_empty_output() {
    let mut len = MaybeUninit::uninit();
    let result = unsafe { mr_native_output(ptr::null(), len.as_mut_ptr()) };
    assert!(result.is_null());
    assert_eq!(unsafe { len.assume_init() }, 0);
}

struct KnownLaunch(LaunchRecord);

impl Devices for KnownLaunch {
    fn device(&self, _: &[u8]) -> Option<DeviceKey> {
        None
    }

    fn launch(&self, id: &[u8; 16]) -> Option<LaunchRecord> {
        (id == &self.0.resume_id).then(|| LaunchRecord {
            device_id: self.0.device_id.clone(),
            resume_id: self.0.resume_id,
            key: Secret32::from_bytes(*self.0.key.expose()),
        })
    }
}

fn studio_hello(studio: &mut Session) -> Vec<u8> {
    let (id, mut sealer) = studio.next_sealer().unwrap();
    let mut plain = Vec::new();
    proto::encode(&Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT }, &mut plain);
    let mut frame = id.to_be_bytes().to_vec();
    sealer.seal(&plain, &mut frame).unwrap();
    frame
}

#[test]
fn native_client_resumes_a_confirmed_launch_twice_with_fresh_channel_keys() {
    let device = device_key();
    let table = Table(DEVICE.to_vec(), device.public_key().as_ref().try_into().unwrap());
    let cfg = config(SEED);
    let handle = Handle::new();
    let (secret, nonce) = fresh();
    let full = [identity().as_slice(), &nonce.ephemeral, &nonce.nonce, &[0], &DEVICE].concat();
    let msg1 = handle.handshake(1, &full).unwrap();
    let (responder, msg2) = Responder::accept(&cfg, &msg1).unwrap();
    let challenge = handle.handshake(2, &[dh(secret, &msg2).as_slice(), &msg2].concat()).unwrap();
    let msg3 = handle.handshake(3, &sign(&device, &challenge.try_into().unwrap())).unwrap();
    let mut done = responder.finish(&cfg, &table, &msg3).unwrap();
    let record = KnownLaunch(done.launch);
    let receive = |frame: &[u8]| unsafe { mr_native_receive(handle.0, 0.0, frame.as_ptr(), frame.len()) };
    let mut previous = studio_hello(&mut done.session);
    assert_eq!(receive(&previous), 0);
    assert_eq!(handle.handshake(4, &[]), Err(Error::Malformed as u32));
    assert_eq!(unsafe { mr_native_say_hello(handle.0, 0.0) }, Error::State as u32);

    for _ in 0..2 {
        let (secret, nonce) = fresh();
        let resume = [nonce.ephemeral, nonce.nonce].concat();
        assert_eq!(Handle::new().handshake(4, &resume), Err(Error::State as u32));
        let msg1 = handle.handshake(4, &resume).unwrap();
        let (responder, msg2) = Responder::accept(&cfg, &msg1).unwrap();
        let msg3 = handle.handshake(5, &[dh(secret, &msg2).as_slice(), &msg2].concat()).unwrap();
        let mut done = responder.finish(&cfg, &record, &msg3).unwrap();
        assert!(matches!(done.verified, Verified::Resumed { device_id } if device_id == DEVICE));
        let new = studio_hello(&mut done.session);
        assert_ne!(new, previous, "the same hello uses fresh traffic keys");
        assert_eq!(receive(&new), 0);
        assert_eq!(receive(&previous), Error::Replay as u32);
        previous = new;
    }
}
