//! macOS-only calls, and the ones whose declaration differs from Linux.

use super::{
    kern_return_t, mach_msg_type_number_t, mach_port_t, rusage_info_t, termios, thread_flavor_t,
    thread_info_t, thread_inspect_t,
};
use crate::{c_char, c_int, c_void, pid_t, rlimit, size_t, timespec, winsize};

unsafe extern "C" {
    // the 64-bit-inode entry point; arm64 has only that one, under the
    // plain name
    #[cfg_attr(target_arch = "x86_64", link_name = "fstat$INODE64")]
    pub fn fstat(fildes: c_int, buf: *mut super::stat) -> c_int;

    pub fn getrlimit(resource: c_int, rlim: *mut rlimit) -> c_int;
    pub fn setrlimit(resource: c_int, rlim: *const rlimit) -> c_int;
    pub fn shm_open(name: *const c_char, oflag: c_int, ...) -> c_int;
    pub fn shm_unlink(name: *const c_char) -> c_int;
    pub fn mincore(addr: *const c_void, len: size_t, vec: *mut c_char) -> c_int;

    pub fn forkpty(
        amaster: *mut c_int,
        name: *mut c_char,
        termp: *mut termios,
        winp: *mut winsize,
    ) -> pid_t;
    pub fn openpty(
        amaster: *mut c_int,
        aslave: *mut c_int,
        name: *mut c_char,
        termp: *mut termios,
        winp: *mut winsize,
    ) -> c_int;

    pub fn kqueue() -> c_int;
    pub fn kevent(
        kq: c_int,
        changelist: *const super::kevent,
        nchanges: c_int,
        eventlist: *mut super::kevent,
        nevents: c_int,
        timeout: *const timespec,
    ) -> c_int;

    pub fn sysctl(
        name: *mut c_int,
        namelen: crate::c_uint,
        oldp: *mut c_void,
        oldlenp: *mut size_t,
        newp: *mut c_void,
        newlen: size_t,
    ) -> c_int;

    pub fn proc_listallpids(buffer: *mut c_void, buffersize: c_int) -> c_int;
    pub fn proc_listpids(ty: u32, typeinfo: u32, buffer: *mut c_void, buffersize: c_int) -> c_int;
    pub fn proc_listchildpids(ppid: pid_t, buffer: *mut c_void, buffersize: c_int) -> c_int;
    pub fn proc_pidfdinfo(
        pid: c_int,
        fd: c_int,
        flavor: c_int,
        buffer: *mut c_void,
        buffersize: c_int,
    ) -> c_int;
    pub fn proc_pidinfo(
        pid: c_int,
        flavor: c_int,
        arg: u64,
        buffer: *mut c_void,
        buffersize: c_int,
    ) -> c_int;
    pub fn proc_pidpath(pid: c_int, buffer: *mut c_void, buffersize: u32) -> c_int;
    pub fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut rusage_info_t) -> c_int;

    pub fn pthread_mach_thread_np(thread: crate::pthread_t) -> mach_port_t;
    pub fn thread_info(
        target_act: thread_inspect_t,
        flavor: thread_flavor_t,
        thread_info_out: thread_info_t,
        thread_info_out_cnt: *mut mach_msg_type_number_t,
    ) -> kern_return_t;

    pub fn _NSGetEnviron() -> *mut *mut *mut c_char;
}
