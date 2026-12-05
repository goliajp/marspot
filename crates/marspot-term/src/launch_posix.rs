//! The posix_spawn attribute set and file action list `launch` builds.

use std::ffi::CStr;
use std::io;
use std::os::fd::RawFd;

use marspot_sys as sys;

use super::Opts;

fn check(r: sys::c_int) -> io::Result<()> {
    if r == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(r)) }
}

pub(super) struct Actions(pub(super) sys::posix_spawn_file_actions_t);

impl Actions {
    pub(super) fn new() -> io::Result<Self> {
        let mut a = std::ptr::null_mut();
        // SAFETY: initialises the value it is given
        check(unsafe { sys::posix_spawn_file_actions_init(&mut a) })?;
        Ok(Self(a))
    }
    pub(super) fn inherit(&mut self, fd: RawFd) -> io::Result<()> {
        // SAFETY: an initialised action list
        check(unsafe { sys::posix_spawn_file_actions_addinherit_np(&mut self.0, fd) })
    }
    pub(super) fn dup2(&mut self, ours: RawFd, theirs: RawFd) -> io::Result<()> {
        // SAFETY: an initialised action list
        check(unsafe { sys::posix_spawn_file_actions_adddup2(&mut self.0, ours, theirs) })
    }
    pub(super) fn open(&mut self, fd: RawFd, path: &CStr, oflag: sys::c_int) -> io::Result<()> {
        // SAFETY: an initialised action list; the path is copied
        check(unsafe { sys::posix_spawn_file_actions_addopen(&mut self.0, fd, path.as_ptr(), oflag, 0) })
    }
    pub(super) fn chdir(&mut self, dir: &CStr) -> io::Result<()> {
        // SAFETY: an initialised action list; the path is copied
        check(unsafe { sys::posix_spawn_file_actions_addchdir_np(&mut self.0, dir.as_ptr()) })
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`
        unsafe { sys::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

pub(super) struct Attr(pub(super) sys::posix_spawnattr_t);

impl Attr {
    pub(super) fn new(opts: &Opts) -> io::Result<Self> {
        let mut a = std::ptr::null_mut();
        // SAFETY: initialises the value it is given
        check(unsafe { sys::posix_spawnattr_init(&mut a) })?;
        let mut attr = Self(a);
        let mut flags = sys::POSIX_SPAWN_CLOEXEC_DEFAULT | sys::POSIX_SPAWN_SETSIGMASK | sys::POSIX_SPAWN_SETSIGDEF;
        let mut mask: sys::sigset_t = 0;
        let mut dfl: sys::sigset_t = 0;
        // SAFETY: plain values; an initialised attribute set.  The mask
        // read is this thread's, the one a fork here would have passed on
        unsafe {
            if opts.reset_signals {
                sys::sigemptyset(&mut mask);
            } else {
                sys::sigprocmask(sys::SIG_BLOCK, std::ptr::null(), &mut mask);
            }
            sys::sigemptyset(&mut dfl);
            sys::sigaddset(&mut dfl, sys::SIGPIPE);
            if opts.reset_signals {
                for sig in [sys::SIGHUP, sys::SIGINT, sys::SIGQUIT, sys::SIGTERM] {
                    sys::sigaddset(&mut dfl, sig);
                }
            }
            check(sys::posix_spawnattr_setsigmask(&mut attr.0, &mask))?;
            check(sys::posix_spawnattr_setsigdefault(&mut attr.0, &dfl))?;
        }
        if opts.setsid {
            flags |= sys::POSIX_SPAWN_SETSID;
        }
        if let Some(pgid) = opts.pgroup {
            flags |= sys::POSIX_SPAWN_SETPGROUP;
            // SAFETY: an initialised attribute set
            check(unsafe { sys::posix_spawnattr_setpgroup(&mut attr.0, pgid) })?;
        }
        // SAFETY: an initialised attribute set
        check(unsafe { sys::posix_spawnattr_setflags(&mut attr.0, flags as sys::c_short) })?;
        Ok(attr)
    }
}

impl Drop for Attr {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`
        unsafe { sys::posix_spawnattr_destroy(&mut self.0) };
    }
}
