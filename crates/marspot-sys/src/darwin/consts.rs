//! macOS values of the header constants, typed as the `libc` crate
//! types them so call sites need no casts beyond what they had.

use super::{idtype_t, mach_msg_type_number_t, thread_basic_info};
use crate::{c_int, c_short, c_uint, c_ulong, c_void, sighandler_t};

pub const EIO: c_int = 5;
pub const ESRCH: c_int = 3;
pub const EBADF: c_int = 9;
pub const EPERM: c_int = 1;
pub const ENOMEM: c_int = 12;
pub const EINVAL: c_int = 22;

pub const O_RDONLY: c_int = 0;
pub const O_RDWR: c_int = 2;
pub const O_NONBLOCK: c_int = 0x4;
pub const O_NOFOLLOW: c_int = 0x100;
pub const O_CREAT: c_int = 0x200;
pub const O_EXCL: c_int = 0x800;
pub const O_EVTONLY: c_int = 0x8000;
pub const O_DIRECTORY: c_int = 0x0010_0000;
pub const O_CLOEXEC: c_int = 0x0100_0000;
pub const AT_FDCWD: c_int = -2;

pub const F_DUPFD: c_int = 0;
pub const F_GETFD: c_int = 1;
pub const F_SETFD: c_int = 2;
pub const F_GETFL: c_int = 3;
pub const F_SETFL: c_int = 4;
pub const F_PREALLOCATE: c_int = 42;
pub const FD_CLOEXEC: c_int = 1;
pub const F_ALLOCATECONTIG: c_uint = 0x2;
pub const F_ALLOCATEALL: c_uint = 0x4;
pub const F_PEOFPOSMODE: c_int = 3;

pub const LOCK_EX: c_int = 2;
pub const LOCK_NB: c_int = 4;
pub const LOCK_UN: c_int = 8;

pub const PROT_READ: c_int = 1;
pub const PROT_WRITE: c_int = 2;
pub const MAP_SHARED: c_int = 1;
pub const MAP_PRIVATE: c_int = 2;
pub const MAP_ANON: c_int = 0x1000;
pub const MAP_FAILED: *mut c_void = !0 as *mut c_void;
pub const MADV_DONTNEED: c_int = 4;
pub const MADV_FREE_REUSABLE: c_int = 7;
pub const MADV_FREE_REUSE: c_int = 8;

pub const AF_UNIX: c_int = 1;
pub const SOCK_STREAM: c_int = 1;
pub const SOL_SOCKET: c_int = 0xffff;
pub const SO_NOSIGPIPE: c_int = 0x1022;
pub const SO_RCVLOWAT: c_int = 0x1004;
pub const SOMAXCONN: c_int = 128;
pub const SOL_LOCAL: c_int = 0;
pub const LOCAL_PEERPID: c_int = 2;

pub const POLLIN: c_short = 0x1;
pub const POLLOUT: c_short = 0x4;
pub const POLLERR: c_short = 0x8;
pub const POLLHUP: c_short = 0x10;
pub const POLLNVAL: c_short = 0x20;

pub const MSG_PEEK: c_int = 0x2;

pub const TIOCGWINSZ: c_ulong = 0x4008_7468;
pub const TIOCSWINSZ: c_ulong = 0x8008_7467;
pub const TIOCSCTTY: c_uint = 0x2000_7461;

pub const SIGHUP: c_int = 1;
pub const SIGINT: c_int = 2;
pub const SIGQUIT: c_int = 3;
pub const SIGKILL: c_int = 9;
pub const SIGPIPE: c_int = 13;
pub const SIGTERM: c_int = 15;
pub const SIGCONT: c_int = 19;
pub const SIGUSR1: c_int = 30;
pub const SIGUSR2: c_int = 31;
pub const SIG_DFL: sighandler_t = 0;
pub const SIG_BLOCK: c_int = 1;
pub const SIG_UNBLOCK: c_int = 2;
pub const SIG_SETMASK: c_int = 3;
pub const SA_RESTART: c_int = 0x2;
pub const SA_SIGINFO: c_int = 0x40;

pub const WNOHANG: c_int = 0x1;
pub const WEXITED: c_int = 0x4;
pub const WNOWAIT: c_int = 0x20;
pub const P_PID: idtype_t = 1;

pub const RUSAGE_SELF: c_int = 0;
pub const RLIMIT_FSIZE: c_int = 1;
pub const RLIMIT_NOFILE: c_int = 8;
pub const _SC_CLK_TCK: c_int = 3;
pub const _SC_PAGESIZE: c_int = 29;
pub const _CS_DARWIN_USER_TEMP_DIR: c_int = 65537;

pub const EVFILT_READ: i16 = -1;
pub const EVFILT_VNODE: i16 = -4;
pub const EVFILT_PROC: i16 = -5;
pub const EVFILT_TIMER: i16 = -7;
pub const EVFILT_USER: i16 = -10;
pub const EV_ADD: u16 = 0x1;
pub const EV_ONESHOT: u16 = 0x10;
pub const EV_CLEAR: u16 = 0x20;
pub const EV_DELETE: u16 = 0x2;
pub const NOTE_DELETE: u32 = 0x1;
pub const NOTE_WRITE: u32 = 0x2;
pub const NOTE_EXTEND: u32 = 0x4;
pub const NOTE_ATTRIB: u32 = 0x8;
pub const NOTE_RENAME: u32 = 0x20;
pub const NOTE_REVOKE: u32 = 0x40;
pub const NOTE_TRIGGER: u32 = 0x0100_0000;
pub const NOTE_EXIT: u32 = 0x8000_0000;
pub const NOTE_EXEC: u32 = 0x2000_0000;
pub const NOTE_SECONDS: u32 = 0x1;
pub const NOTE_MACH_CONTINUOUS_TIME: u32 = 0x80;

pub const PROC_PIDTBSDINFO: c_int = 3;
pub const PROC_PIDTASKINFO: c_int = 4;
pub const PROC_PIDPATHINFO_MAXSIZE: c_int = 4096;
pub const PROC_PIDVNODEPATHINFO: c_int = 9;
pub const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;
pub const RUSAGE_INFO_V2: c_int = 2;
pub const RUSAGE_INFO_V4: c_int = 4;

pub const CTL_KERN: c_int = 1;
pub const KERN_ARGMAX: c_int = 8;
pub const KERN_PROCARGS2: c_int = 49;
pub const KERN_PROC: c_int = 14;
pub const KERN_PROC_ALL: c_int = 0;

// a process's state in proc_bsdinfo.pbi_status
pub const SSLEEP: u32 = 3;
pub const SSTOP: u32 = 4;
pub const SZOMB: u32 = 5;

pub const KERN_SUCCESS: c_int = 0;
pub const THREAD_BASIC_INFO: c_int = 3;
pub const THREAD_BASIC_INFO_COUNT: mach_msg_type_number_t =
    (size_of::<thread_basic_info>() / size_of::<c_int>()) as mach_msg_type_number_t;
pub const TH_STATE_RUNNING: c_int = 1;
pub const TH_STATE_WAITING: c_int = 3;
pub const TH_STATE_UNINTERRUPTIBLE: c_int = 4;
