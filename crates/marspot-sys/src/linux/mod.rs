//! Linux (glibc, 64-bit x86_64 and aarch64): only what the portable
//! part of marspot-term builds against.  The macOS-only modules of that
//! crate are not compiled here, so nothing of theirs is declared.

use crate::{c_char, c_int, c_long, c_uint, c_ulong, off_t, pid_t, time_t};

mod consts;
mod fns;
pub use consts::*;
pub use fns::*;

pub type mode_t = u32;
pub type dev_t = u64;
pub type ino_t = u64;
pub type blkcnt_t = i64;
#[cfg(target_arch = "x86_64")]
pub type nlink_t = u64;
#[cfg(target_arch = "aarch64")]
pub type nlink_t = u32;
#[cfg(target_arch = "x86_64")]
pub type blksize_t = i64;
#[cfg(target_arch = "aarch64")]
pub type blksize_t = i32;
pub type __rlimit_resource_t = c_uint;
pub type tcflag_t = c_uint;
pub type speed_t = c_uint;
pub type suseconds_t = i64;
pub type rlim_t = c_ulong;
pub type idtype_t = c_uint;
pub type nfds_t = c_ulong;
pub type sa_family_t = u16;
pub type pthread_t = c_ulong;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct timeval {
    pub tv_sec: time_t,
    pub tv_usec: suseconds_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct tm {
    pub tm_sec: c_int,
    pub tm_min: c_int,
    pub tm_hour: c_int,
    pub tm_mday: c_int,
    pub tm_mon: c_int,
    pub tm_year: c_int,
    pub tm_wday: c_int,
    pub tm_yday: c_int,
    pub tm_isdst: c_int,
    pub tm_gmtoff: c_long,
    pub tm_zone: *const c_char,
}

pub const NCCS: usize = 32;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct termios {
    pub c_iflag: tcflag_t,
    pub c_oflag: tcflag_t,
    pub c_cflag: tcflag_t,
    pub c_lflag: tcflag_t,
    pub c_line: crate::cc_t,
    pub c_cc: [crate::cc_t; NCCS],
    pub c_ispeed: speed_t,
    pub c_ospeed: speed_t,
}

#[cfg(target_arch = "x86_64")]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct stat {
    pub st_dev: dev_t,
    pub st_ino: ino_t,
    pub st_nlink: nlink_t,
    pub st_mode: mode_t,
    pub st_uid: crate::uid_t,
    pub st_gid: crate::gid_t,
    __pad0: c_int,
    pub st_rdev: dev_t,
    pub st_size: off_t,
    pub st_blksize: blksize_t,
    pub st_blocks: blkcnt_t,
    pub st_atime: time_t,
    pub st_atime_nsec: i64,
    pub st_mtime: time_t,
    pub st_mtime_nsec: i64,
    pub st_ctime: time_t,
    pub st_ctime_nsec: i64,
    __unused: [i64; 3],
}

#[cfg(target_arch = "aarch64")]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct stat {
    pub st_dev: dev_t,
    pub st_ino: ino_t,
    pub st_mode: mode_t,
    pub st_nlink: nlink_t,
    pub st_uid: crate::uid_t,
    pub st_gid: crate::gid_t,
    pub st_rdev: dev_t,
    __pad1: dev_t,
    pub st_size: off_t,
    pub st_blksize: blksize_t,
    __pad2: c_int,
    pub st_blocks: blkcnt_t,
    pub st_atime: time_t,
    pub st_atime_nsec: c_long,
    pub st_mtime: time_t,
    pub st_mtime_nsec: c_long,
    pub st_ctime: time_t,
    pub st_ctime_nsec: c_long,
    __unused: [c_int; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct sockaddr {
    pub sa_family: sa_family_t,
    pub sa_data: [c_char; 14],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct sigset_t {
    __val: [c_ulong; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct sigaction {
    pub sa_sigaction: crate::sighandler_t,
    pub sa_mask: sigset_t,
    pub sa_flags: c_int,
    pub sa_restorer: Option<extern "C" fn()>,
}

// the kernel's 128-byte siginfo: three ints, then a union whose
// SIGCHLD/kill member starts with the sender's pid at the first
// pointer-aligned offset
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct siginfo_t {
    pub si_signo: c_int,
    pub si_errno: c_int,
    pub si_code: c_int,
    _pad: [c_int; 29],
    _align: [u64; 0],
}

impl siginfo_t {
    /// # Safety
    /// Only meaningful for the signals that carry a sender (`kill`,
    /// `SIGCHLD`); for others the bytes belong to another union member.
    pub unsafe fn si_pid(&self) -> pid_t {
        // the union starts at offset 16 (12 rounded up to 8)
        self._pad[1]
    }
}
