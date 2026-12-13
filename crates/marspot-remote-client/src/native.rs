//! A per-connection C ABI for native device clients.

use std::ptr;
use std::slice;

use marspot_remote_proto::{self as proto, Coll, Cursor, Msg};

use crate::{Client, Error, bridge};

/// A handle is used by one caller at a time. It owns its output buffer.
#[derive(Default)]
pub struct RemoteClient {
    client: Client,
    output: Vec<u8>,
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
/// A non-null handle must be live, and `len` must be writable. The returned
/// pointer stays valid until the next operation on the handle or its release.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_output(client: *const RemoteClient, len: *mut usize) -> *const u8 {
    // SAFETY: the caller provides a live handle and writable length
    let (Some(client), Some(len)) = (unsafe { client.as_ref() }, unsafe { len.as_mut() }) else {
        return ptr::null();
    };
    *len = client.output.len();
    if client.output.is_empty() {
        return ptr::null();
    }
    client.output.as_ptr()
}

type Operation = fn(&mut Client, &[u8]) -> Result<Vec<u8>, Error>;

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
    client: *mut RemoteClient, step: u32, input: *const u8, len: usize,
) -> u32 {
    let operation: Operation = match step {
        1 => bridge::start,
        2 => bridge::hello,
        3 => bridge::finish,
        _ => return Error::Malformed as u32,
    };
    // SAFETY: input and the handle follow the caller contract above
    unsafe { with_input(client, input, len, operation) }
}

unsafe fn with_input(
    client: *mut RemoteClient, input: *const u8, len: usize,
    operation: impl FnOnce(&mut Client, &[u8]) -> Result<Vec<u8>, Error>,
) -> u32 {
    // SAFETY: the caller gives exclusive access to the handle
    let Some(client) = (unsafe { client.as_mut() }) else { return Error::Malformed as u32 };
    let input = if len == 0 {
        &[]
    } else if input.is_null() || len > isize::MAX as usize {
        return store(client, Err(Error::Malformed));
    } else {
        // SAFETY: the caller owns len readable, non-aliasing bytes
        unsafe { slice::from_raw_parts(input, len) }
    };
    let result = operation(&mut client.client, input);
    store(client, result)
}

/// # Safety
///
/// A non-null handle must be live and exclusively used for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_say_hello(client: *mut RemoteClient, now_ms: f64) -> u32 {
    // SAFETY: only the live handle is accessed, with an empty input
    unsafe { with_input(client, ptr::null(), 0, |client, _| {
        bridge::send(client, now_ms, &Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT })
    }) }
}

/// # Safety
///
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable session name of `len` bytes that does not alias its storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_follow(
    client: *mut RemoteClient, now_ms: f64, follow: u8, session: *const u8, len: usize,
    has_cursor: u8, epoch: u64, rev: u64,
) -> u32 {
    // SAFETY: the session and handle follow the caller contract above
    unsafe { with_input(client, session, len, |client, input| {
        let session = bridge::session(input)?;
        let coll = if session.is_empty() { Coll::Panes } else { Coll::Convo };
        let message = if follow != 0 {
            let cursor = (has_cursor != 0).then_some(Cursor { epoch, rev });
            Msg::Subscribe { coll, session, cursor }
        } else {
            Msg::Unsubscribe { coll, session }
        };
        bridge::send(client, now_ms, &message)
    }) }
}

/// # Safety
///
/// Non-null pointers must refer to a live, exclusively used handle and a
/// readable input of `len` bytes that does not alias the handle or its output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_receive(
    client: *mut RemoteClient, now_ms: f64, input: *const u8, len: usize,
) -> u32 {
    // SAFETY: input and the handle follow the caller contract above
    unsafe { with_input(client, input, len, |client, bytes| bridge::recv(client, now_ms, &mut bytes.to_vec())) }
}
