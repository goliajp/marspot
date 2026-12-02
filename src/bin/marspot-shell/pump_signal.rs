//! A signal that asks the main thread for a pass.

use marspot::app::EventProxy;

/// Wake the main thread when `sig` is sent to this process.  The handler
/// already installed for it still runs; this only makes the pass that
/// reads its flag happen now.
pub(super) fn knock_on_signal(sig: libc::c_int, proxy: EventProxy) -> bool {
    // SAFETY: kqueue returns a new descriptor or -1.
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return false;
    }
    // SAFETY: an all-zero kevent is a valid value.
    let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
    ev.ident = sig as libc::uintptr_t;
    ev.filter = libc::EVFILT_SIGNAL;
    ev.flags = libc::EV_ADD;
    // SAFETY: `kq` is ours; one change read from `ev`, no events asked for.
    let armed = unsafe {
        libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) == 0
    };
    armed
        && marspot_term::threads::Builder::new()
            .name("l1-signal-knock".into())
            .spawn(move || loop {
                // SAFETY: an all-zero kevent is a valid value.
                let mut got: libc::kevent = unsafe { std::mem::zeroed() };
                // SAFETY: room for the one event asked for; no timeout.
                let n = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut got, 1, std::ptr::null()) };
                if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return;
                }
                // the handler may run a moment after this is queued: the
                // knock keeps the clock at a second, which reads the flag
                proxy.wake();
            })
            .is_ok()
}
