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

use crate::{Client, Error, bridge};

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
    with(|cl, input| bridge::start(cl, input))
}

/// Input: the X25519 shared secret (32 bytes), then message 2.  Output:
/// the challenge.
#[unsafe(no_mangle)]
pub extern "C" fn mr_hello() -> u32 {
    with(|cl, input| bridge::hello(cl, input))
}

/// Input: the signature `r || s`.  Output: message 3.
#[unsafe(no_mangle)]
pub extern "C" fn mr_finish() -> u32 {
    with(|cl, input| bridge::finish(cl, input))
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_send_hello() -> u32 {
    with(|cl, _| bridge::send(cl, now(), &Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT }))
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
        bridge::send(cl, now(), &Msg::Subscribe { coll: coll(coll_n), session: bridge::session(i)?, cursor })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_send_unsubscribe(coll_n: u32) -> u32 {
    with(|cl, i| bridge::send(cl, now(), &Msg::Unsubscribe { coll: coll(coll_n), session: bridge::session(i)? }))
}

/// Input: the session.  A page before `before`, or message `expand` in full.
#[unsafe(no_mangle)]
pub extern "C" fn mr_send_read(req: u64, has_before: u32, before: u64, limit: u32, has_expand: u32, expand: u64) -> u32 {
    with(|cl, i| {
        let m = Msg::ConvoRead { req, session: bridge::session(i)?, before: (has_before != 0).then_some(before), limit, expand: (has_expand != 0).then_some(expand) };
        bridge::send(cl, now(), &m)
    })
}

/// Input: one transport message.  Output: the JSON of what it carried,
/// empty for an end-of-stream record.
#[unsafe(no_mangle)]
pub extern "C" fn mr_recv() -> u32 {
    with(|cl, i| bridge::recv(cl, now(), i))
}
