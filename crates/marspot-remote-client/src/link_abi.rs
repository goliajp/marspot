//! The C functions over a [`Link`]: a relay call that several host
//! threads share, one receiving, others sending or closing.

use std::ffi::c_void;
use std::ptr;
use std::slice;
use std::sync::Mutex;

use crate::link::{CertCheck, HostCheck, Link, LinkEnd};

/// A link and what its last receive gave (the message, or why it failed).
pub struct RemoteLink {
    link: Link,
    received: Mutex<Vec<u8>>,
    /// why the last connect or send failed
    failed: Mutex<Vec<u8>>,
}

/// A new, unconnected link whose certificate chains go to `check`.
///
/// # Safety
///
/// `check` must be callable from any thread, and `context` must stay
/// valid for it until `mr_link_free` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_new(check: CertCheck, context: *mut c_void) -> *mut RemoteLink {
    let link = Link::new(HostCheck::new(check, context));
    Box::into_raw(Box::new(RemoteLink { link, received: Mutex::default(), failed: Mutex::default() }))
}

/// # Safety
///
/// A non-null link must be live, and no other call may be running on it
/// or start on it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_free(link: *mut RemoteLink) {
    if !link.is_null() {
        // SAFETY: the caller transfers ownership of the live link
        drop(unsafe { Box::from_raw(link) });
    }
}

unsafe fn bytes<'a>(at: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if at.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: the caller owns `len` readable bytes at `at`
    Some(unsafe { slice::from_raw_parts(at, len) })
}

fn put(into: &Mutex<Vec<u8>>, result: Result<Vec<u8>, (LinkEnd, String)>) -> u32 {
    let mut out = into.lock().unwrap_or_else(|p| p.into_inner());
    match result {
        Ok(bytes) => {
            *out = bytes;
            0
        }
        Err((end, why)) => {
            *out = why.into_bytes();
            end as u32
        }
    }
}

/// Connect to the relay `relay` (UTF-8 `host:port`, from the pairing
/// code) and open the call for `route` (16 bytes).  Blocks while the
/// relay's name resolves.
///
/// # Safety
///
/// A non-null link must be live; the inputs must be readable for their
/// lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_connect(
    link: *const RemoteLink,
    relay: *const u8,
    relay_len: usize,
    route: *const u8,
    route_len: usize,
) -> u32 {
    // SAFETY: the caller provides a live link or null
    let Some(link) = (unsafe { link.as_ref() }) else { return LinkEnd::Malformed as u32 };
    // SAFETY: the inputs follow the caller contract above
    let (relay, route) = unsafe { (bytes(relay, relay_len), bytes(route, route_len)) };
    let result = match (relay.map(std::str::from_utf8), route) {
        (Some(Ok(relay)), Some(route)) => link.link.connect(relay, route).map(|()| Vec::new()),
        _ => Err((LinkEnd::Malformed, "the relay address or route is malformed".into())),
    };
    put(&link.failed, result)
}

/// Send one message.  Blocks while the call holds its share of unsent
/// bytes.
///
/// # Safety
///
/// A non-null link must be live; the message must be readable for `len`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_send(link: *const RemoteLink, message: *const u8, len: usize) -> u32 {
    // SAFETY: the caller provides a live link or null
    let Some(link) = (unsafe { link.as_ref() }) else { return LinkEnd::Malformed as u32 };
    // SAFETY: the message follows the caller contract above
    let result = match unsafe { bytes(message, len) } {
        Some(message) => link.link.send(message).map(|()| Vec::new()),
        None => Err((LinkEnd::Malformed, "no message".into())),
    };
    put(&link.failed, result)
}

/// Wait for the next message; it, or the reason the call ended, is then
/// at `mr_link_received`.
///
/// # Safety
///
/// A non-null link must be live, and only one thread receives on it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_receive(link: *const RemoteLink) -> u32 {
    // SAFETY: the caller provides a live link or null
    let Some(link) = (unsafe { link.as_ref() }) else { return LinkEnd::Malformed as u32 };
    put(&link.received, link.link.receive())
}

/// What the last receive gave, valid until the next receive or release.
///
/// # Safety
///
/// A non-null link must be live and `len` writable; only the receiving
/// thread reads this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_received(link: *const RemoteLink, len: *mut usize) -> *const u8 {
    // SAFETY: as above
    unsafe { read_out(link, len, |l| &l.received) }
}

/// Why the last connect or send failed, valid until the next one.
///
/// # Safety
///
/// A non-null link must be live and `len` writable; only the thread that
/// connects and sends reads this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_failure(link: *const RemoteLink, len: *mut usize) -> *const u8 {
    // SAFETY: as above
    unsafe { read_out(link, len, |l| &l.failed) }
}

unsafe fn read_out(link: *const RemoteLink, len: *mut usize, which: impl Fn(&RemoteLink) -> &Mutex<Vec<u8>>) -> *const u8 {
    if len.is_null() {
        return ptr::null();
    }
    // SAFETY: the caller provides a live link or null
    let out = unsafe { link.as_ref() }.map(|l| which(l).lock().unwrap_or_else(|p| p.into_inner()));
    let (at, n) = out.as_ref().map_or((ptr::null(), 0), |o| (if o.is_empty() { ptr::null() } else { o.as_ptr() }, o.len()));
    // SAFETY: len is writable
    unsafe { len.write(n) };
    at
}

/// End the call; a blocked receive or send returns.  Safe to call from
/// any thread while others use the link, and more than once.
///
/// # Safety
///
/// A non-null link must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_link_close(link: *const RemoteLink) {
    // SAFETY: the caller provides a live link or null
    if let Some(link) = unsafe { link.as_ref() } {
        link.link.close();
    }
}

/// Whether a link failure (a `mr_link_*` status) can mend by waiting.
#[unsafe(no_mangle)]
pub extern "C" fn mr_link_retryable(status: u32) -> u8 {
    let all = [LinkEnd::Malformed, LinkEnd::Offline, LinkEnd::Refused, LinkEnd::Untrusted, LinkEnd::Ended, LinkEnd::Transport];
    all.into_iter().find(|e| *e as u32 == status).is_some_and(LinkEnd::retryable) as u8
}
