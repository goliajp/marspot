//! Linux (glibc) values of the header constants the portable part of
//! marspot-term uses, typed as the `libc` crate types them.

use super::{__rlimit_resource_t, idtype_t};
use crate::{c_int, c_short, c_ulong, c_void, sighandler_t};

pub const EIO: c_int = 5;
pub const ESRCH: c_int = 3;
pub const EBADF: c_int = 9;

pub const O_RDONLY: c_int = 0;
pub const O_RDWR: c_int = 2;
pub const O_CREAT: c_int = 0o100;
pub const O_EXCL: c_int = 0o200;
pub const O_NONBLOCK: c_int = 0o4000;
pub const AT_FDCWD: c_int = -100;

pub const F_DUPFD: c_int = 0;
pub const F_GETFD: c_int = 1;
pub const F_SETFD: c_int = 2;
pub const F_GETFL: c_int = 3;
pub const F_SETFL: c_int = 4;
pub const FD_CLOEXEC: c_int = 1;

pub const LOCK_EX: c_int = 2;
pub const LOCK_NB: c_int = 4;
pub const LOCK_UN: c_int = 8;

pub const PROT_READ: c_int = 1;
pub const PROT_WRITE: c_int = 2;
pub const MAP_SHARED: c_int = 1;
pub const MAP_FAILED: *mut c_void = !0 as *mut c_void;
pub const MADV_DONTNEED: c_int = 4;

pub const SOL_SOCKET: c_int = 1;
pub const SO_RCVLOWAT: c_int = 18;

pub const POLLIN: c_short = 0x1;
pub const POLLOUT: c_short = 0x4;
pub const POLLERR: c_short = 0x8;
pub const POLLHUP: c_short = 0x10;
pub const POLLNVAL: c_short = 0x20;

pub const MSG_PEEK: c_int = 0x2;

pub const TIOCGWINSZ: c_ulong = 0x5413;
pub const TIOCSWINSZ: c_ulong = 0x5414;
pub const TIOCSCTTY: c_ulong = 0x540E;

pub const SIGHUP: c_int = 1;
pub const SIGINT: c_int = 2;
pub const SIGQUIT: c_int = 3;
pub const SIGKILL: c_int = 9;
pub const SIGUSR1: c_int = 10;
pub const SIGUSR2: c_int = 12;
pub const SIGPIPE: c_int = 13;
pub const SIGTERM: c_int = 15;
pub const SIGCONT: c_int = 18;
pub const SIG_DFL: sighandler_t = 0;
pub const SIG_BLOCK: c_int = 0;
pub const SIG_UNBLOCK: c_int = 1;
pub const SIG_SETMASK: c_int = 2;
pub const SA_SIGINFO: c_int = 0x4;
pub const SA_RESTART: c_int = 0x1000_0000;

pub const WNOHANG: c_int = 0x1;
pub const WEXITED: c_int = 0x4;
pub const WNOWAIT: c_int = 0x0100_0000;
pub const P_PID: idtype_t = 1;

pub const RUSAGE_SELF: c_int = 0;
pub const RLIMIT_FSIZE: __rlimit_resource_t = 1;
pub const RLIMIT_NOFILE: __rlimit_resource_t = 7;
pub const _SC_CLK_TCK: c_int = 2;
pub const _SC_PAGESIZE: c_int = 30;
