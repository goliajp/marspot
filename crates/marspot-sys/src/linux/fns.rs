//! Linux calls whose declaration differs from macOS, or that only the
//! Linux side of marspot-term calls.

use super::{__rlimit_resource_t, mode_t, termios};
use crate::{c_char, c_int, c_uchar, c_void, off_t, pid_t, rlimit, size_t, winsize};

unsafe extern "C" {
    pub fn fstat(fildes: c_int, buf: *mut super::stat) -> c_int;
    pub fn getrlimit(resource: __rlimit_resource_t, rlim: *mut rlimit) -> c_int;
    pub fn setrlimit(resource: __rlimit_resource_t, rlim: *const rlimit) -> c_int;
    pub fn mincore(addr: *mut c_void, len: size_t, vec: *mut c_uchar) -> c_int;
    pub fn posix_fallocate(fd: c_int, offset: off_t, len: off_t) -> c_int;
}

// glibc before 2.34 keeps these in libutil and librt; from 2.34 on both
// are empty stubs and the calls live in libc itself
#[link(name = "util")]
unsafe extern "C" {
    pub fn forkpty(
        amaster: *mut c_int,
        name: *mut c_char,
        termp: *const termios,
        winp: *const winsize,
    ) -> pid_t;
    pub fn openpty(
        amaster: *mut c_int,
        aslave: *mut c_int,
        name: *mut c_char,
        termp: *const termios,
        winp: *const winsize,
    ) -> c_int;
}

#[link(name = "rt")]
unsafe extern "C" {
    // not variadic on Linux, unlike macOS
    pub fn shm_open(name: *const c_char, oflag: c_int, mode: mode_t) -> c_int;
    pub fn shm_unlink(name: *const c_char) -> c_int;
}
