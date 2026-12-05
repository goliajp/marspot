//! The calls and structs whose declaration is the same on both targets.
//! Types that differ per target (`sigset_t`, `stat`, `nfds_t`, …) are
//! named through the crate root, which takes them from the target's
//! module.

use crate::{
    c_char, c_int, c_long, c_short, c_ushort, c_void, off_t, pid_t, size_t, socklen_t, ssize_t,
    time_t, uid_t,
};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct timespec {
    pub tv_sec: time_t,
    pub tv_nsec: c_long,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct rlimit {
    pub rlim_cur: crate::rlim_t,
    pub rlim_max: crate::rlim_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct iovec {
    pub iov_base: *mut c_void,
    pub iov_len: size_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct pollfd {
    pub fd: c_int,
    pub events: c_short,
    pub revents: c_short,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct winsize {
    pub ws_row: c_ushort,
    pub ws_col: c_ushort,
    pub ws_xpixel: c_ushort,
    pub ws_ypixel: c_ushort,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct rusage {
    pub ru_utime: crate::timeval,
    pub ru_stime: crate::timeval,
    pub ru_maxrss: c_long,
    pub ru_ixrss: c_long,
    pub ru_idrss: c_long,
    pub ru_isrss: c_long,
    pub ru_minflt: c_long,
    pub ru_majflt: c_long,
    pub ru_nswap: c_long,
    pub ru_inblock: c_long,
    pub ru_oublock: c_long,
    pub ru_msgsnd: c_long,
    pub ru_msgrcv: c_long,
    pub ru_nsignals: c_long,
    pub ru_nvcsw: c_long,
    pub ru_nivcsw: c_long,
}

unsafe extern "C" {
    pub fn _exit(status: c_int) -> !;
    pub fn read(fd: c_int, buf: *mut c_void, count: size_t) -> ssize_t;
    pub fn write(fd: c_int, buf: *const c_void, count: size_t) -> ssize_t;
    pub fn recv(fd: c_int, buf: *mut c_void, len: size_t, flags: c_int) -> ssize_t;
    pub fn pwritev(fd: c_int, iov: *const iovec, iovcnt: c_int, offset: off_t) -> ssize_t;
    pub fn close(fd: c_int) -> c_int;
    pub fn dup(fd: c_int) -> c_int;
    pub fn dup2(src: c_int, dst: c_int) -> c_int;
    pub fn pipe(fds: *mut c_int) -> c_int;
    // variadic in C: the third argument goes where the ABI puts variadic
    // arguments (the stack on arm64 macOS), so these must stay variadic
    pub fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
    pub fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    pub fn ioctl(fd: c_int, request: crate::c_ulong, ...) -> c_int;
    pub fn ftruncate(fd: c_int, length: off_t) -> c_int;
    pub fn fsync(fd: c_int) -> c_int;
    pub fn flock(fd: c_int, operation: c_int) -> c_int;
    pub fn mkfifo(path: *const c_char, mode: crate::mode_t) -> c_int;
    pub fn chdir(dir: *const c_char) -> c_int;
    pub fn utimes(filename: *const c_char, times: *const crate::timeval) -> c_int;
    pub fn utimensat(
        dirfd: c_int,
        path: *const c_char,
        times: *const timespec,
        flag: c_int,
    ) -> c_int;

    pub fn mmap(
        addr: *mut c_void,
        len: size_t,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: off_t,
    ) -> *mut c_void;
    pub fn munmap(addr: *mut c_void, len: size_t) -> c_int;
    pub fn madvise(addr: *mut c_void, len: size_t, advice: c_int) -> c_int;

    pub fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
    pub fn bind(socket: c_int, address: *const crate::sockaddr, address_len: socklen_t) -> c_int;
    pub fn connect(socket: c_int, address: *const crate::sockaddr, len: socklen_t) -> c_int;
    pub fn listen(socket: c_int, backlog: c_int) -> c_int;
    pub fn accept(socket: c_int, address: *mut crate::sockaddr, address_len: *mut socklen_t) -> c_int;
    pub fn setsockopt(
        socket: c_int,
        level: c_int,
        name: c_int,
        value: *const c_void,
        option_len: socklen_t,
    ) -> c_int;
    pub fn getsockopt(socket: c_int, level: c_int, name: c_int, value: *mut c_void, option_len: *mut socklen_t) -> c_int;
    pub fn poll(fds: *mut pollfd, nfds: crate::nfds_t, timeout: c_int) -> c_int;

    pub fn getpid() -> pid_t;
    pub fn getppid() -> pid_t;
    pub fn getpgrp() -> pid_t;
    pub fn getsid(pid: pid_t) -> pid_t;
    pub fn setsid() -> pid_t;
    pub fn tcgetpgrp(fd: c_int) -> pid_t;
    pub fn fork() -> pid_t;
    pub fn getuid() -> uid_t;
    pub fn geteuid() -> uid_t;
    pub fn kill(pid: pid_t, sig: c_int) -> c_int;
    pub fn killpg(pgrp: pid_t, sig: c_int) -> c_int;
    pub fn waitpid(pid: pid_t, status: *mut c_int, options: c_int) -> pid_t;
    pub fn waitid(
        idtype: crate::idtype_t,
        id: crate::id_t,
        infop: *mut crate::siginfo_t,
        options: c_int,
    ) -> c_int;
    pub fn execv(prog: *const c_char, argv: *const *const c_char) -> c_int;
    pub fn execvp(c: *const c_char, argv: *const *const c_char) -> c_int;
    pub fn getrusage(resource: c_int, usage: *mut rusage) -> c_int;

    pub fn signal(signum: c_int, handler: crate::sighandler_t) -> crate::sighandler_t;
    pub fn sigaction(
        signum: c_int,
        act: *const crate::sigaction,
        oldact: *mut crate::sigaction,
    ) -> c_int;
    pub fn sigemptyset(set: *mut crate::sigset_t) -> c_int;
    pub fn sigaddset(set: *mut crate::sigset_t, signum: c_int) -> c_int;
    pub fn sigismember(set: *const crate::sigset_t, signum: c_int) -> c_int;
    pub fn sigprocmask(
        how: c_int,
        set: *const crate::sigset_t,
        oldset: *mut crate::sigset_t,
    ) -> c_int;

    pub fn sysconf(name: c_int) -> c_long;
    pub fn confstr(name: c_int, buf: *mut c_char, len: size_t) -> size_t;
    pub fn gethostname(name: *mut c_char, len: size_t) -> c_int;
    pub fn getentropy(buf: *mut c_void, buflen: size_t) -> c_int;
    pub fn getloadavg(loadavg: *mut crate::c_double, nelem: c_int) -> c_int;
    pub fn localtime_r(time_p: *const time_t, result: *mut crate::tm) -> *mut crate::tm;
    pub fn pthread_self() -> crate::pthread_t;
}
