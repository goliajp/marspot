//! The functions the page calls, over plain wasm imports and exports.
//!
//! The page writes a call's bytes into the input buffer (`mr_input`
//! sizes it and returns where it is), calls the function, and reads
//! what it made from the output buffer (`mr_output`, `mr_output_len`).
//! Every function returns 0, or an `Error` number.  A message made for
//! the transport goes out as one or more length-prefixed parts
//! (`u32 big endian` each).  The page provides `env.mr_now()`, a clock
//! in milliseconds.

use std::cell::RefCell;

use marspot_remote_proto::{self as proto, Coll, Cursor, Msg};

use crate::handshake::{Fresh, Pair};
use crate::{Client, Error, json};

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn mr_now() -> f64;
}

// ring links getrandom, but nothing here asks it for bytes: the page makes
// the ephemeral key and the nonce
fn no_random(_: &mut [u8]) -> Result<(), getrandom::Error> {
    Err(getrandom::Error::UNSUPPORTED)
}

getrandom::register_custom_getrandom!(no_random);

fn now() -> f64 {
    // SAFETY: an import that takes nothing
    unsafe { mr_now() }
}

#[derive(Default)]
struct Core {
    client: Client,
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static CORE: RefCell<Core> = RefCell::default();
}

fn with(f: impl FnOnce(&mut Client, &mut [u8]) -> Result<Vec<u8>, Error>) -> u32 {
    CORE.with_borrow_mut(|c| {
        let mut input = std::mem::take(&mut c.input);
        let r = f(&mut c.client, &mut input);
        c.input = input;
        match r {
            Ok(out) => {
                c.output = out;
                0
            }
            Err(e) => e as u32,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_input(len: usize) -> *mut u8 {
    CORE.with_borrow_mut(|c| {
        c.input.clear();
        c.input.resize(len, 0);
        c.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_output() -> *const u8 {
    CORE.with_borrow(|c| c.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_output_len() -> usize {
    CORE.with_borrow(|c| c.output.len())
}

/// Input: the studio's identity key, the device's X25519 public key
/// for this handshake, a nonce (32 bytes each), then 0 and the device
/// id, or (pairing) 1, the pairing key (32), the device's public key
/// (65) and the device id.
#[unsafe(no_mangle)]
pub extern "C" fn mr_start() -> u32 {
    with(|cl, i| {
        let get = |at: usize, n: usize| i.get(at..at + n).ok_or(Error::Malformed);
        let part = |n: usize| -> Result<[u8; 32], Error> { get(n * 32, 32)?.try_into().map_err(|_| Error::Malformed) };
        let fresh = Fresh { ephemeral: part(1)?, nonce: part(2)? };
        let (pair, id_at) = match get(96, 1)?[0] {
            0 => (None, 97),
            1 => {
                let key = get(97, 32)?.try_into().map_err(|_| Error::Malformed)?;
                let device_public = get(129, 65)?.try_into().map_err(|_| Error::Malformed)?;
                (Some(Pair { key, device_public }), 194)
            }
            _ => return Err(Error::Malformed),
        };
        cl.start(part(0)?, i.get(id_at..).unwrap_or_default(), &fresh, pair)
    })
}

/// Input: the X25519 shared secret (32 bytes), then message 2.  Output:
/// the challenge.
#[unsafe(no_mangle)]
pub extern "C" fn mr_hello() -> u32 {
    with(|cl, i| {
        let dh: [u8; 32] = i.get(..32).and_then(|b| b.try_into().ok()).ok_or(Error::Malformed)?;
        cl.hello(&i[32..], &dh).map(|c| c.to_vec())
    })
}

/// Input: the signature `r || s`.  Output: message 3.
#[unsafe(no_mangle)]
pub extern "C" fn mr_finish() -> u32 {
    with(|cl, i| cl.finish(<&[u8; 64]>::try_from(&*i).map_err(|_| Error::Malformed)?))
}

fn send(cl: &mut Client, m: &Msg) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for part in cl.send(now(), m)? {
        out.extend_from_slice(&(part.len() as u32).to_be_bytes());
        out.extend_from_slice(&part);
    }
    Ok(out)
}

fn text(i: &[u8]) -> Result<String, Error> {
    String::from_utf8(i.to_vec()).map_err(|_| Error::Malformed)
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_send_hello() -> u32 {
    with(|cl, _| send(cl, &Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT }))
}

fn coll(n: u32) -> Coll {
    if n == 1 { Coll::Panes } else { Coll::Convo }
}

/// Input: the session (empty for the panes).  `coll` 1 is the panes,
/// 2 a conversation.
#[unsafe(no_mangle)]
pub extern "C" fn mr_send_subscribe(coll_n: u32, has_cursor: u32, epoch: u64, rev: u64) -> u32 {
    with(|cl, i| {
        let cursor = (has_cursor != 0).then_some(Cursor { epoch, rev });
        send(cl, &Msg::Subscribe { coll: coll(coll_n), session: text(i)?, cursor })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_send_unsubscribe(coll_n: u32) -> u32 {
    with(|cl, i| send(cl, &Msg::Unsubscribe { coll: coll(coll_n), session: text(i)? }))
}

/// Input: the session.  A page before `before`, or message `expand` in full.
#[unsafe(no_mangle)]
pub extern "C" fn mr_send_read(req: u64, has_before: u32, before: u64, limit: u32, has_expand: u32, expand: u64) -> u32 {
    with(|cl, i| {
        let m = Msg::ConvoRead { req, session: text(i)?, before: (has_before != 0).then_some(before), limit, expand: (has_expand != 0).then_some(expand) };
        send(cl, &m)
    })
}

/// Input: one transport message.  Output: the JSON of what it carried,
/// empty for an end-of-stream record.
#[unsafe(no_mangle)]
pub extern "C" fn mr_recv() -> u32 {
    with(|cl, i| Ok(cl.recv(now(), i)?.map(|m| json::to_json(&m).into_bytes()).unwrap_or_default()))
}
