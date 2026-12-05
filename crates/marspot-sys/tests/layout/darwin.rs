//! macOS only.

same_struct!(
    stat,
    stat {
        st_dev,
        st_mode,
        st_nlink,
        st_ino,
        st_uid,
        st_gid,
        st_rdev,
        st_atime,
        st_atime_nsec,
        st_mtime,
        st_mtime_nsec,
        st_ctime,
        st_ctime_nsec,
        st_birthtime,
        st_birthtime_nsec,
        st_size,
        st_blocks,
        st_blksize,
        st_flags,
        st_gen,
        st_lspare,
        st_qspare,
    }
);
same_struct!(
    sockaddr,
    sockaddr {
        sa_len,
        sa_family,
        sa_data
    }
);
same_struct!(
    termios,
    termios {
        c_iflag,
        c_oflag,
        c_cflag,
        c_lflag,
        c_cc,
        c_ispeed,
        c_ospeed,
    }
);
same_struct!(
    siginfo,
    siginfo_t {
        si_signo,
        si_errno,
        si_code,
        si_pid,
        si_uid,
        si_status,
        si_addr,
    }
);
same_struct!(
    kevent,
    kevent {
        ident,
        filter,
        flags,
        fflags,
        data,
        udata
    }
);
same_struct!(
    fstore,
    fstore_t {
        fst_flags,
        fst_posmode,
        fst_offset,
        fst_length,
        fst_bytesalloc,
    }
);
same_struct!(
    proc_bsdinfo,
    proc_bsdinfo {
        pbi_flags,
        pbi_status,
        pbi_xstatus,
        pbi_pid,
        pbi_ppid,
        pbi_uid,
        pbi_gid,
        pbi_ruid,
        pbi_rgid,
        pbi_svuid,
        pbi_svgid,
        rfu_1,
        pbi_comm,
        pbi_name,
        pbi_nfiles,
        pbi_pgid,
        pbi_pjobc,
        e_tdev,
        e_tpgid,
        pbi_nice,
        pbi_start_tvsec,
        pbi_start_tvusec,
    }
);
same_struct!(
    proc_taskinfo,
    proc_taskinfo {
        pti_virtual_size,
        pti_resident_size,
        pti_total_user,
        pti_total_system,
        pti_threads_user,
        pti_threads_system,
        pti_policy,
        pti_faults,
        pti_pageins,
        pti_cow_faults,
        pti_messages_sent,
        pti_messages_received,
        pti_syscalls_mach,
        pti_syscalls_unix,
        pti_csw,
        pti_threadnum,
        pti_numrunning,
        pti_priority,
    }
);
same_struct!(
    time_value,
    time_value_t {
        seconds,
        microseconds
    }
);
same_struct!(
    thread_basic_info,
    thread_basic_info {
        cpu_usage,
        policy,
        run_state,
        flags,
        suspend_count,
        sleep_time,
    }
    nested { user_time, system_time }
);
same_struct!(
    rusage_info_v4,
    rusage_info_v4 {
        ri_uuid,
        ri_user_time,
        ri_system_time,
        ri_pkg_idle_wkups,
        ri_interrupt_wkups,
        ri_pageins,
        ri_wired_size,
        ri_resident_size,
        ri_phys_footprint,
        ri_proc_start_abstime,
        ri_proc_exit_abstime,
        ri_child_user_time,
        ri_child_system_time,
        ri_child_pkg_idle_wkups,
        ri_child_interrupt_wkups,
        ri_child_pageins,
        ri_child_elapsed_abstime,
        ri_diskio_bytesread,
        ri_diskio_byteswritten,
        ri_cpu_time_qos_default,
        ri_cpu_time_qos_maintenance,
        ri_cpu_time_qos_background,
        ri_cpu_time_qos_utility,
        ri_cpu_time_qos_legacy,
        ri_cpu_time_qos_user_initiated,
        ri_cpu_time_qos_user_interactive,
        ri_billed_system_time,
        ri_serviced_system_time,
        ri_logical_writes,
        ri_lifetime_max_phys_footprint,
        ri_instructions,
        ri_cycles,
        ri_billed_energy,
        ri_serviced_energy,
        ri_interval_max_phys_footprint,
        ri_runnable_time,
    }
);

same_struct!(
    rusage_info_v2,
    rusage_info_v2 {
        ri_uuid,
        ri_user_time,
        ri_system_time,
        ri_pkg_idle_wkups,
        ri_interrupt_wkups,
        ri_pageins,
        ri_wired_size,
        ri_resident_size,
        ri_phys_footprint,
        ri_proc_start_abstime,
        ri_proc_exit_abstime,
        ri_child_user_time,
        ri_child_system_time,
        ri_child_pkg_idle_wkups,
        ri_child_interrupt_wkups,
        ri_child_pageins,
        ri_child_elapsed_abstime,
        ri_diskio_bytesread,
        ri_diskio_byteswritten,
    }
);
// libc keeps the field private: size and alignment only
same_struct!(fsid, fsid_t {});
same_struct!(
    vinfo_stat,
    vinfo_stat {
        vst_dev,
        vst_mode,
        vst_nlink,
        vst_ino,
        vst_uid,
        vst_gid,
        vst_atime,
        vst_atimensec,
        vst_mtime,
        vst_mtimensec,
        vst_ctime,
        vst_ctimensec,
        vst_birthtime,
        vst_birthtimensec,
        vst_size,
        vst_blocks,
        vst_blksize,
        vst_flags,
        vst_gen,
        vst_rdev,
        vst_qspare,
    }
);
same_struct!(vnode_info, vnode_info { vi_type, vi_pad } nested { vi_stat, vi_fsid });
same_struct!(vnode_info_path, vnode_info_path { vip_path } nested { vip_vi });
same_struct!(proc_vnodepathinfo, proc_vnodepathinfo {} nested { pvi_cdir, pvi_rdir });

same_types!(types_darwin:
    integer_t, natural_t, policy_t, kern_return_t, mach_msg_type_number_t, mach_port_t,
    thread_inspect_t, thread_flavor_t, thread_info_t, rusage_info_t, sigset_t,
);

same_consts!(consts_darwin:
    O_NOFOLLOW, O_EVTONLY, O_DIRECTORY, O_CLOEXEC,
    F_PREALLOCATE, F_ALLOCATECONTIG, F_ALLOCATEALL, F_PEOFPOSMODE,
    MADV_FREE_REUSABLE, MADV_FREE_REUSE,
    AF_UNIX, SOCK_STREAM, SOL_SOCKET, SO_NOSIGPIPE, SOMAXCONN, SOL_LOCAL, LOCAL_PEERPID,
    _CS_DARWIN_USER_TEMP_DIR,
    EVFILT_READ, EVFILT_VNODE, EVFILT_PROC, EVFILT_TIMER, EVFILT_USER, EV_ADD, EV_ONESHOT, EV_CLEAR, EV_DELETE,
    NOTE_DELETE, NOTE_WRITE, NOTE_EXTEND, NOTE_ATTRIB, NOTE_RENAME, NOTE_REVOKE, NOTE_TRIGGER,
    NOTE_EXIT, NOTE_EXEC, NOTE_SECONDS, NOTE_MACH_CONTINUOUS_TIME,
    PROC_PIDTBSDINFO, PROC_PIDTASKINFO, PROC_PIDPATHINFO_MAXSIZE, RUSAGE_INFO_V4,
    PROC_PIDVNODEPATHINFO, RUSAGE_INFO_V2, CTL_KERN, KERN_ARGMAX, KERN_PROCARGS2, KERN_PROC, KERN_PROC_ALL,
    SSLEEP, SSTOP, SZOMB, EPERM, ENOMEM, EINVAL, MAP_PRIVATE, MAP_ANON,
    KERN_SUCCESS, THREAD_BASIC_INFO, THREAD_BASIC_INFO_COUNT,
    TH_STATE_RUNNING, TH_STATE_WAITING, TH_STATE_UNINTERRUPTIBLE, MAXCOMLEN,
);

same_fns!(fns_darwin:
    getrlimit: fn(c_int, *mut rlimit) -> c_int;
    setrlimit: fn(c_int, *const rlimit) -> c_int;
    shm_open: fn(*const c_char, c_int; ...) -> c_int;
    mincore: fn(*const c_void, size_t, *mut c_char) -> c_int;
    forkpty: fn(*mut c_int, *mut c_char, *mut termios, *mut winsize) -> pid_t;
    openpty: fn(*mut c_int, *mut c_int, *mut c_char, *mut termios, *mut winsize) -> c_int;
    kqueue: fn() -> c_int;
    kevent: fn(c_int, *const kevent, c_int, *mut kevent, c_int, *const timespec) -> c_int;
    sysctl: fn(*mut c_int, c_uint, *mut c_void, *mut size_t, *mut c_void, size_t) -> c_int;
    proc_listallpids: fn(*mut c_void, c_int) -> c_int;
    proc_listpids: fn(u32, u32, *mut c_void, c_int) -> c_int;
    proc_listchildpids: fn(pid_t, *mut c_void, c_int) -> c_int;
    proc_pidfdinfo: fn(c_int, c_int, c_int, *mut c_void, c_int) -> c_int;
    proc_pidinfo: fn(c_int, c_int, u64, *mut c_void, c_int) -> c_int;
    proc_pidpath: fn(c_int, *mut c_void, u32) -> c_int;
    proc_pid_rusage: fn(c_int, c_int, *mut rusage_info_t) -> c_int;
    pthread_mach_thread_np: fn(pthread_t) -> mach_port_t;
    thread_info: fn(
        thread_inspect_t, thread_flavor_t, thread_info_t, *mut mach_msg_type_number_t
    ) -> kern_return_t;
    _NSGetEnviron: fn() -> *mut *mut *mut c_char;
);

same_types!(types_darwin_spawn: posix_spawnattr_t, posix_spawn_file_actions_t);

// POSIX_SPAWN_SETSID, posix_spawn_file_actions_addinherit_np and
// posix_spawn_file_actions_addchdir_np are not in the libc crate this
// workspace locks, so they are checked against <spawn.h> by hand only
same_consts!(consts_darwin_spawn:
    POSIX_SPAWN_SETPGROUP, POSIX_SPAWN_SETSIGDEF, POSIX_SPAWN_SETSIGMASK, POSIX_SPAWN_CLOEXEC_DEFAULT,
);

same_fns!(fns_darwin_spawn:
    posix_spawn: fn(
        *mut pid_t, *const c_char, *const posix_spawn_file_actions_t, *const posix_spawnattr_t,
        *const *mut c_char, *const *mut c_char
    ) -> c_int;
    posix_spawnattr_init: fn(*mut posix_spawnattr_t) -> c_int;
    posix_spawnattr_destroy: fn(*mut posix_spawnattr_t) -> c_int;
    posix_spawnattr_setflags: fn(*mut posix_spawnattr_t, c_short) -> c_int;
    posix_spawnattr_setpgroup: fn(*mut posix_spawnattr_t, pid_t) -> c_int;
    posix_spawnattr_setsigmask: fn(*mut posix_spawnattr_t, *const sigset_t) -> c_int;
    posix_spawnattr_setsigdefault: fn(*mut posix_spawnattr_t, *const sigset_t) -> c_int;
    posix_spawn_file_actions_init: fn(*mut posix_spawn_file_actions_t) -> c_int;
    posix_spawn_file_actions_destroy: fn(*mut posix_spawn_file_actions_t) -> c_int;
    posix_spawn_file_actions_adddup2: fn(*mut posix_spawn_file_actions_t, c_int, c_int) -> c_int;
    posix_spawn_file_actions_addopen: fn(*mut posix_spawn_file_actions_t, c_int, *const c_char, c_int, mode_t) -> c_int;
);
