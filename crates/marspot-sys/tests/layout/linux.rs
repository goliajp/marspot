//! Linux only.

#[cfg(target_arch = "x86_64")]
same_struct!(
    stat,
    stat {
        st_dev,
        st_ino,
        st_nlink,
        st_mode,
        st_uid,
        st_gid,
        st_rdev,
        st_size,
        st_blksize,
        st_blocks,
        st_atime,
        st_atime_nsec,
        st_mtime,
        st_mtime_nsec,
        st_ctime,
        st_ctime_nsec,
    }
);
#[cfg(target_arch = "aarch64")]
same_struct!(
    stat,
    stat {
        st_dev,
        st_ino,
        st_mode,
        st_nlink,
        st_uid,
        st_gid,
        st_rdev,
        st_size,
        st_blksize,
        st_blocks,
        st_atime,
        st_atime_nsec,
        st_mtime,
        st_mtime_nsec,
        st_ctime,
        st_ctime_nsec,
    }
);
same_struct!(sockaddr, sockaddr { sa_family, sa_data });
same_struct!(
    termios,
    termios {
        c_iflag,
        c_oflag,
        c_cflag,
        c_lflag,
        c_line,
        c_cc,
        c_ispeed,
        c_ospeed,
    }
);
same_struct!(sigaction, sigaction { sa_restorer });

same_types!(types_linux: __rlimit_resource_t);

same_fns!(fns_linux:
    getrlimit: fn(__rlimit_resource_t, *mut rlimit) -> c_int;
    setrlimit: fn(__rlimit_resource_t, *const rlimit) -> c_int;
    shm_open: fn(*const c_char, c_int, mode_t) -> c_int;
    mincore: fn(*mut c_void, size_t, *mut c_uchar) -> c_int;
    forkpty: fn(*mut c_int, *mut c_char, *const termios, *const winsize) -> pid_t;
    openpty: fn(*mut c_int, *mut c_int, *mut c_char, *const termios, *const winsize) -> c_int;
    posix_fallocate: fn(c_int, off_t, off_t) -> c_int;
);
