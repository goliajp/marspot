//! A per-connection C ABI for native device clients.

use std::ptr;
use std::slice;

use marspot_remote_proto::{self as proto, Coll, Cursor, Msg};

use crate::{Client, Error, bridge};

#[path = "native_pairing.rs"]
mod pairing;
pub use pairing::mr_native_pairing_offer;

/// A handle is used by one caller at a time. It owns its output buffer.
#[derive(Default)]
pub struct RemoteClient {
    client: Client,
    output: Vec<u8>,
    pairing: Option<pairing::Offer>,
}

#[unsafe(no_mangle)]
pub extern "C" fn mr_native_new() -> *mut RemoteClient {
    Box::into_raw(Box::new(RemoteClient::default()))
}

/// # Safety
///
/// A non-null handle must be live and returned by `mr_native_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_free(client: *mut RemoteClient) {
    if !client.is_null() {
        // SAFETY: the caller transfers ownership of the live handle
        drop(unsafe { Box::from_raw(client) });
    }
}

/// # Safety
///
/// A non-null handle must be live. A non-null `len` must be writable and
/// must not alias the handle or its output. The returned
/// pointer stays valid until the next operation on the handle or its release.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_output(
    client: *const RemoteClient,
    len: *mut usize,
) -> *const u8 {
    if len.is_null() {
        return ptr::null();
    }
    // SAFETY: the caller provides a live handle or null
    let output = unsafe { client.as_ref() }.map_or(&[][..], |client| client.output.as_slice());
    // SAFETY: len is writable and does not have to be initialized
    unsafe { len.write(output.len()) };
    if output.is_empty() {
        ptr::null()
    } else {
        output.as_ptr()
    }
}

fn store(client: &mut RemoteClient, result: Result<Vec<u8>, Error>) -> u32 {
    match result {
        Ok(output) => {
            client.output = output;
            0
        }
        Err(error) => {
            client.output.clear();
            error as u32
        }
    }
}

/// # Safety
///
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable input of `len` bytes that does not alias the handle or its output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_handshake(
    client: *mut RemoteClient,
    step: u32,
    input: *const u8,
    len: usize,
) -> u32 {
    // SAFETY: input and the handle follow the caller contract above
    unsafe {
        with_input(client, input, len, |client, input| {
            let pairing = client.pairing.take();
            let state = &mut client.client;
            let result = match step {
                1 => bridge::start(state, input),
                2 => bridge::hello(state, input),
                3 => bridge::finish(state, input),
                4 => resume_start(state, input),
                5 => resume_hello(state, input),
                6 => pairing.ok_or(Error::State).and_then(|offer| offer.start(state, input)),
                _ => Err(Error::Malformed),
            };
            if result.is_err() {
                if matches!(step, 4 | 5) {
                    state.disconnect();
                } else {
                    *state = Client::default();
                }
            }
            result
        })
    }
}

fn resume_start(client: &mut Client, input: &[u8]) -> Result<Vec<u8>, Error> {
    let (ephemeral, nonce) = input.split_first_chunk::<32>().ok_or(Error::Malformed)?;
    let nonce = nonce.try_into().map_err(|_| Error::Malformed)?;
    client.start_resume(&crate::handshake::Fresh { ephemeral: *ephemeral, nonce })
}

fn resume_hello(client: &mut Client, input: &[u8]) -> Result<Vec<u8>, Error> {
    let (secret, msg) = input.split_first_chunk().ok_or(Error::Malformed)?;
    client.resume_hello(msg, secret)
}

unsafe fn with_input(
    client: *mut RemoteClient,
    input: *const u8,
    len: usize,
    operation: impl FnOnce(&mut RemoteClient, &[u8]) -> Result<Vec<u8>, Error>,
) -> u32 {
    // SAFETY: the caller gives exclusive access to the handle
    let Some(client) = (unsafe { client.as_mut() }) else {
        return Error::Malformed as u32;
    };
    let result = if len == 0 {
        operation(client, &[])
    } else if input.is_null() || len > isize::MAX as usize {
        client.client = Client::default();
        client.pairing = None;
        Err(Error::Malformed)
    } else {
        // SAFETY: the caller owns len readable, non-aliasing bytes
        let input = unsafe { slice::from_raw_parts(input, len) };
        operation(client, input)
    };
    store(client, result)
}

/// # Safety
///
/// A non-null handle must be live and exclusively used for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_say_hello(client: *mut RemoteClient, now_ms: f64) -> u32 {
    // SAFETY: only the live handle is accessed, with an empty input
    unsafe {
        with_input(client, ptr::null(), 0, |client, _| {
            bridge::send(
                &mut client.client,
                now_ms,
                &Msg::Hello {
                    min_compat: proto::MIN_COMPAT,
                    current: proto::CURRENT,
                },
            )
        })
    }
}

/// # Safety
///
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable session name of `len` bytes that does not alias its storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_follow(
    client: *mut RemoteClient,
    now_ms: f64,
    follow: u8,
    session: *const u8,
    len: usize,
    has_cursor: u8,
    epoch: u64,
    rev: u64,
) -> u32 {
    // SAFETY: the session and handle follow the caller contract above
    unsafe {
        with_input(client, session, len, |client, input| {
            let session = bridge::session(input)?;
            let coll = if session.is_empty() {
                Coll::Panes
            } else {
                Coll::Convo
            };
            let message = if follow != 0 {
                let cursor = (has_cursor != 0).then_some(Cursor { epoch, rev });
                Msg::Subscribe {
                    coll,
                    session,
                    cursor,
                }
            } else {
                Msg::Unsubscribe { coll, session }
            };
            bridge::send(&mut client.client, now_ms, &message)
        })
    }
}

/// # Safety
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable session name of `len` bytes that does not alias its storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_read_before(
    client: *mut RemoteClient,
    now_ms: f64,
    session: *const u8,
    len: usize,
    request: u64,
    before: u64,
    limit: u32,
) -> u32 {
    // SAFETY: the session and handle follow the caller contract above
    unsafe {
        with_input(client, session, len, |client, input| {
            convo_read(&mut client.client, now_ms, input, request, Some(before), limit, None)
        })
    }
}

/// # Safety
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable session name of `len` bytes that does not alias its storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_expand(
    client: *mut RemoteClient,
    now_ms: f64,
    session: *const u8,
    len: usize,
    request: u64,
    sequence: u64,
) -> u32 {
    // SAFETY: the session and handle follow the caller contract above
    unsafe {
        with_input(client, session, len, |client, input| {
            convo_read(&mut client.client, now_ms, input, request, None, 1, Some(sequence))
        })
    }
}

fn convo_read(
    client: &mut Client,
    now_ms: f64,
    input: &[u8],
    req: u64,
    before: Option<u64>,
    limit: u32,
    expand: Option<u64>,
) -> Result<Vec<u8>, Error> {
    if input.is_empty() {
        return Err(Error::Malformed);
    }
    bridge::send(
        client,
        now_ms,
        &Msg::ConvoRead { req, session: bridge::session(input)?, before, limit, expand },
    )
}

/// # Safety
///
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable input of `len` bytes that does not alias the handle or its output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_receive(
    client: *mut RemoteClient,
    now_ms: f64,
    input: *const u8,
    len: usize,
) -> u32 {
    // SAFETY: input and the handle follow the caller contract above
    unsafe {
        with_input(client, input, len, |client, bytes| {
            bridge::recv(&mut client.client, now_ms, &mut bytes.to_vec())
        })
    }
}
