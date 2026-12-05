//! What both targets declare.

same_struct!(timespec, timespec { tv_sec, tv_nsec });
same_struct!(timeval, timeval { tv_sec, tv_usec });
same_struct!(rlimit, rlimit { rlim_cur, rlim_max });
same_struct!(iovec, iovec { iov_base, iov_len });
same_struct!(
    pollfd,
    pollfd {
        fd,
        events,
        revents
    }
);
same_struct!(
    winsize,
    winsize {
        ws_row,
        ws_col,
        ws_xpixel,
        ws_ypixel
    }
);
same_struct!(
    rusage,
    rusage {
        ru_maxrss,
        ru_ixrss,
        ru_idrss,
        ru_isrss,
        ru_minflt,
        ru_majflt,
        ru_nswap,
        ru_inblock,
        ru_oublock,
        ru_msgsnd,
        ru_msgrcv,
        ru_nsignals,
        ru_nvcsw,
        ru_nivcsw,
    }
    nested { ru_utime, ru_stime }
);
same_struct!(
    tm,
    tm {
        tm_sec,
        tm_min,
        tm_hour,
        tm_mday,
        tm_mon,
        tm_year,
        tm_wday,
        tm_yday,
        tm_isdst,
        tm_gmtoff,
        tm_zone,
    }
);
same_struct!(
    sigaction_common,
    sigaction {
        sa_sigaction,
        sa_flags
    }
    // a struct on Linux; macOS's integer is compared by `same_types`
    nested { sa_mask }
);
same_struct!(
    siginfo_common,
    siginfo_t {
        si_signo,
        si_errno,
        si_code
    }
);
same_struct!(sigset, sigset_t {});

same_types!(types_common:
    c_char, c_double, c_int, c_long, c_short, c_uchar, c_uint, c_ulong, c_ushort, c_void,
    size_t, ssize_t, intptr_t, uintptr_t, pid_t, uid_t, gid_t, id_t, off_t, time_t, socklen_t,
    sighandler_t, cc_t, mode_t, suseconds_t, rlim_t, idtype_t, nfds_t, sa_family_t, pthread_t,
    tcflag_t, speed_t, dev_t, ino_t, nlink_t, blkcnt_t, blksize_t,
);

same_consts!(consts_common:
    EIO, ESRCH, EBADF,
    O_RDONLY, O_RDWR, O_CREAT, O_EXCL, O_NONBLOCK, AT_FDCWD,
    F_DUPFD, F_GETFD, F_SETFD, F_GETFL, F_SETFL, FD_CLOEXEC,
    LOCK_EX, LOCK_NB, LOCK_UN,
    PROT_READ, PROT_WRITE, MAP_SHARED, MADV_DONTNEED,
    POLLIN, POLLERR, POLLHUP, POLLNVAL, MSG_PEEK, SOL_SOCKET, SO_RCVLOWAT,
    TIOCGWINSZ, TIOCSWINSZ, TIOCSCTTY,
    SIGHUP, SIGINT, SIGQUIT, SIGKILL, SIGUSR1, SIGPIPE, SIGTERM, SIGCONT,
    SIG_DFL, SIG_BLOCK, SIG_UNBLOCK, SIG_SETMASK, SA_SIGINFO, SA_RESTART,
    WNOHANG, WEXITED, WNOWAIT, P_PID,
    RUSAGE_SELF, RLIMIT_FSIZE, RLIMIT_NOFILE, _SC_CLK_TCK, _SC_PAGESIZE, NCCS,
);

#[test]
fn map_failed() {
    // a pointer: compared at run time, not in a const
    assert_eq!(marspot_sys::MAP_FAILED as usize, libc::MAP_FAILED as usize);
}

#[test]
fn si_pid_reads_the_same_bytes() {
    // a sender pid planted where the kernel puts it, read through both
    // declarations
    let mut ours: marspot_sys::siginfo_t = unsafe { core::mem::zeroed() };
    let bytes = unsafe {
        core::slice::from_raw_parts_mut(
            (&raw mut ours).cast::<u8>(),
            size_of::<marspot_sys::siginfo_t>(),
        )
    };
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = i as u8;
    }
    let theirs: libc::siginfo_t = unsafe { core::mem::transmute(ours) };
    assert_eq!(unsafe { ours.si_pid() }, unsafe { theirs.si_pid() });
}

same_fns!(fns_common:
    read: fn(c_int, *mut c_void, size_t) -> ssize_t;
    write: fn(c_int, *const c_void, size_t) -> ssize_t;
    recv: fn(c_int, *mut c_void, size_t, c_int) -> ssize_t;
    pwritev: fn(c_int, *const iovec, c_int, off_t) -> ssize_t;
    close: fn(c_int) -> c_int;
    dup: fn(c_int) -> c_int;
    pipe: fn(*mut c_int) -> c_int;
    open: fn(*const c_char, c_int; ...) -> c_int;
    fcntl: fn(c_int, c_int; ...) -> c_int;
    ioctl: fn(c_int, c_ulong; ...) -> c_int;
    ftruncate: fn(c_int, off_t) -> c_int;
    flock: fn(c_int, c_int) -> c_int;
    mkfifo: fn(*const c_char, mode_t) -> c_int;
    chdir: fn(*const c_char) -> c_int;
    utimes: fn(*const c_char, *const timeval) -> c_int;
    utimensat: fn(c_int, *const c_char, *const timespec, c_int) -> c_int;
    fstat: fn(c_int, *mut stat) -> c_int;
    mmap: fn(*mut c_void, size_t, c_int, c_int, c_int, off_t) -> *mut c_void;
    munmap: fn(*mut c_void, size_t) -> c_int;
    madvise: fn(*mut c_void, size_t, c_int) -> c_int;
    socket: fn(c_int, c_int, c_int) -> c_int;
    bind: fn(c_int, *const sockaddr, socklen_t) -> c_int;
    connect: fn(c_int, *const sockaddr, socklen_t) -> c_int;
    listen: fn(c_int, c_int) -> c_int;
    setsockopt: fn(c_int, c_int, c_int, *const c_void, socklen_t) -> c_int;
    poll: fn(*mut pollfd, nfds_t, c_int) -> c_int;
    getpid: fn() -> pid_t;
    getppid: fn() -> pid_t;
    getpgrp: fn() -> pid_t;
    getsid: fn(pid_t) -> pid_t;
    setsid: fn() -> pid_t;
    tcgetpgrp: fn(c_int) -> pid_t;
    fork: fn() -> pid_t;
    getuid: fn() -> uid_t;
    geteuid: fn() -> uid_t;
    kill: fn(pid_t, c_int) -> c_int;
    killpg: fn(pid_t, c_int) -> c_int;
    waitpid: fn(pid_t, *mut c_int, c_int) -> pid_t;
    waitid: fn(idtype_t, id_t, *mut siginfo_t, c_int) -> c_int;
    execv: fn(*const c_char, *const *const c_char) -> c_int;
    execvp: fn(*const c_char, *const *const c_char) -> c_int;
    getrusage: fn(c_int, *mut rusage) -> c_int;
    signal: fn(c_int, sighandler_t) -> sighandler_t;
    sigaction: fn(c_int, *const sigaction, *mut sigaction) -> c_int;
    sigemptyset: fn(*mut sigset_t) -> c_int;
    sigaddset: fn(*mut sigset_t, c_int) -> c_int;
    sigismember: fn(*const sigset_t, c_int) -> c_int;
    sigprocmask: fn(c_int, *const sigset_t, *mut sigset_t) -> c_int;
    sysconf: fn(c_int) -> c_long;
    confstr: fn(c_int, *mut c_char, size_t) -> size_t;
    gethostname: fn(*mut c_char, size_t) -> c_int;
    getentropy: fn(*mut c_void, size_t) -> c_int;
    getloadavg: fn(*mut c_double, c_int) -> c_int;
    localtime_r: fn(*const time_t, *mut tm) -> *mut tm;
    pthread_self: fn() -> pthread_t;
    shm_unlink: fn(*const c_char) -> c_int;
);

#[test]
fn exit_is_declared_as_never_returning() {
    const _: unsafe extern "C" fn(marspot_sys::c_int) -> ! = marspot_sys::_exit;
    const _: unsafe extern "C" fn(libc::c_int) -> ! = libc::_exit;
}
