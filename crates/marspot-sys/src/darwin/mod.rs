//! macOS: the types and structs of `<sys/*.h>`, `<libproc.h>` and the
//! Mach headers that differ from Linux or exist only here.

use crate::{c_char, c_int, c_long, c_uint, c_ulong, c_void, gid_t, off_t, pid_t, time_t};

mod consts;
mod fns;
mod spawn;
pub use consts::*;
pub use fns::*;
pub use spawn::*;

pub type dev_t = i32;
pub type mode_t = u16;
pub type nlink_t = u16;
pub type ino_t = u64;
pub type blkcnt_t = i64;
pub type blksize_t = i32;
pub type suseconds_t = i32;
pub type rlim_t = u64;
pub type sigset_t = u32;
pub type idtype_t = c_uint;
pub type nfds_t = c_uint;
pub type sa_family_t = u8;
pub type pthread_t = crate::uintptr_t;
pub type tcflag_t = c_ulong;
pub type speed_t = c_ulong;

pub type integer_t = c_int;
pub type natural_t = u32;
pub type policy_t = c_int;
pub type kern_return_t = c_int;
pub type mach_msg_type_number_t = natural_t;
pub type mach_port_t = c_uint;
pub type thread_inspect_t = mach_port_t;
pub type thread_flavor_t = natural_t;
pub type thread_info_t = *mut integer_t;
pub type rusage_info_t = *mut c_void;

pub const NCCS: usize = 20;
pub const MAXCOMLEN: usize = 16;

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
    pub tm_zone: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct stat {
    pub st_dev: dev_t,
    pub st_mode: mode_t,
    pub st_nlink: nlink_t,
    pub st_ino: ino_t,
    pub st_uid: crate::uid_t,
    pub st_gid: gid_t,
    pub st_rdev: dev_t,
    pub st_atime: time_t,
    pub st_atime_nsec: c_long,
    pub st_mtime: time_t,
    pub st_mtime_nsec: c_long,
    pub st_ctime: time_t,
    pub st_ctime_nsec: c_long,
    pub st_birthtime: time_t,
    pub st_birthtime_nsec: c_long,
    pub st_size: off_t,
    pub st_blocks: blkcnt_t,
    pub st_blksize: blksize_t,
    pub st_flags: u32,
    pub st_gen: u32,
    pub st_lspare: i32,
    pub st_qspare: [i64; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct sockaddr {
    pub sa_len: u8,
    pub sa_family: sa_family_t,
    pub sa_data: [c_char; 14],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct termios {
    pub c_iflag: tcflag_t,
    pub c_oflag: tcflag_t,
    pub c_cflag: tcflag_t,
    pub c_lflag: tcflag_t,
    pub c_cc: [crate::cc_t; NCCS],
    pub c_ispeed: speed_t,
    pub c_ospeed: speed_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct siginfo_t {
    pub si_signo: c_int,
    pub si_errno: c_int,
    pub si_code: c_int,
    pub si_pid: pid_t,
    pub si_uid: crate::uid_t,
    pub si_status: c_int,
    pub si_addr: *mut c_void,
    // si_value (a union) and the reserved words
    _pad: [usize; 9],
}

impl siginfo_t {
    /// # Safety
    /// Same contract as the Linux accessor: only meaningful for the
    /// signals that carry a sender.
    pub unsafe fn si_pid(&self) -> pid_t {
        self.si_pid
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct sigaction {
    // a union of the one- and three-argument handler in C
    pub sa_sigaction: crate::sighandler_t,
    pub sa_mask: sigset_t,
    pub sa_flags: c_int,
}

// <sys/event.h> packs this to 4 so the i386 and x86_64 layouts agree
#[repr(C, packed(4))]
#[derive(Clone, Copy, Debug)]
pub struct kevent {
    pub ident: crate::uintptr_t,
    pub filter: i16,
    pub flags: u16,
    pub fflags: u32,
    pub data: crate::intptr_t,
    pub udata: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fstore_t {
    pub fst_flags: c_uint,
    pub fst_posmode: c_int,
    pub fst_offset: off_t,
    pub fst_length: off_t,
    pub fst_bytesalloc: off_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct proc_bsdinfo {
    pub pbi_flags: u32,
    pub pbi_status: u32,
    pub pbi_xstatus: u32,
    pub pbi_pid: u32,
    pub pbi_ppid: u32,
    pub pbi_uid: crate::uid_t,
    pub pbi_gid: gid_t,
    pub pbi_ruid: crate::uid_t,
    pub pbi_rgid: gid_t,
    pub pbi_svuid: crate::uid_t,
    pub pbi_svgid: gid_t,
    pub rfu_1: u32,
    pub pbi_comm: [c_char; MAXCOMLEN],
    pub pbi_name: [c_char; 2 * MAXCOMLEN],
    pub pbi_nfiles: u32,
    pub pbi_pgid: u32,
    pub pbi_pjobc: u32,
    pub e_tdev: u32,
    pub e_tpgid: u32,
    pub pbi_nice: i32,
    pub pbi_start_tvsec: u64,
    pub pbi_start_tvusec: u64,
}

/// `proc_pidinfo(PROC_PIDUNIQIDENTIFIERINFO)`.  Not in the public SDK
/// headers (xnu's `proc_info_private.h`).  `p_idversion` takes a new
/// value at every fork and every exec; `p_uniqueid` keeps its value
/// across exec.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct proc_uniqidentifierinfo {
    pub p_uuid: [u8; 16],
    pub p_uniqueid: u64,
    pub p_puniqueid: u64,
    pub p_idversion: i32,
    pub p_orig_ppidversion: i32,
    pub p_reserve2: u64,
    pub p_reserve3: u64,
}

const _: () = assert!(core::mem::size_of::<proc_uniqidentifierinfo>() == 56);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct proc_taskinfo {
    pub pti_virtual_size: u64,
    pub pti_resident_size: u64,
    pub pti_total_user: u64,
    pub pti_total_system: u64,
    pub pti_threads_user: u64,
    pub pti_threads_system: u64,
    pub pti_policy: i32,
    pub pti_faults: i32,
    pub pti_pageins: i32,
    pub pti_cow_faults: i32,
    pub pti_messages_sent: i32,
    pub pti_messages_received: i32,
    pub pti_syscalls_mach: i32,
    pub pti_syscalls_unix: i32,
    pub pti_csw: i32,
    pub pti_threadnum: i32,
    pub pti_numrunning: i32,
    pub pti_priority: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct time_value_t {
    pub seconds: integer_t,
    pub microseconds: integer_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct thread_basic_info {
    pub user_time: time_value_t,
    pub system_time: time_value_t,
    pub cpu_usage: integer_t,
    pub policy: policy_t,
    pub run_state: integer_t,
    pub flags: integer_t,
    pub suspend_count: integer_t,
    pub sleep_time: integer_t,
}

mod rusage_info;
pub use rusage_info::{rusage_info_v2, rusage_info_v4};
mod proc_vnode;
pub use proc_vnode::*;
