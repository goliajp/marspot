//! Starting a pane's shell on a new terminal without forking.
//!
//! The shell needs the terminal as its controlling one, which takes
//! `setsid` and `TIOCSCTTY` in the child before the exec: a posix_spawn
//! attribute starts a session but cannot take a terminal.  The process
//! asking has other threads, and a fork of it can be killed before its
//! exec (see `launch`).  So the shell is started through a trampoline:
//! this process's own executable, launched with the terminal's slave as
//! 0-2 and `FLAG` as its first argument.  Every binary that links this
//! crate runs [`trampoline`] as a load-time initialiser, before `main`
//! and before any thread of its own: given `FLAG` it takes the terminal
//! and execs the shell, so the new image never runs a line of its own
//! `main`.  The process keeps one pid from the spawn to the shell.
//!
//! The file at our executable's path may not be the image we run: an
//! update renames another build there.  So the trampoline writes
//! [`HELLO`], which names the protocol, on a pipe its spawner waits on,
//! once it holds the terminal.  A build without the initialiser, or with
//! another protocol, never says it, and the spawn fails with that cause
//! instead of waiting on a process that is no trampoline.
//!
//! [`spawn`] returns at the hello, with the terminal the child's and its
//! group in front, as a fork returned: a caller that asks at once who
//! has the terminal's foreground gets the shell's pid, not "nobody" for
//! as long as this binary takes to load.  What follows (entering the
//! directory, which a hung network mount holds for seconds, and the
//! exec, which syspolicyd may hold longer) the spawn does not wait for,
//! as it did not for a fork's child; a failed exec is the shell's exit
//! with 127, as then.

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::launch::{self, Opts};
use crate::pty::PtyConfig;

/// The first argument that makes a process the trampoline.
pub const FLAG: &str = "--marspot-pty-exec";

macro_rules! protocol {
    () => {
        "1"
    };
}

/// The second argument: the argv layout and [`HELLO`] this build
/// speaks, bumped whenever either changes.
pub const PROTOCOL: &str = protocol!();

/// What the trampoline writes on [`READY_FD`] once the terminal is its.
pub const HELLO: &[u8] = concat!("marspot-pty-exec ", protocol!(), "\n").as_bytes();

/// How long the trampoline gets from its spawn to its hello: the load of
/// the file at our path.  That file is the one this process was started
/// from moments ago, or one an update put there after probing it
/// (`binary_tree::can_start`), so the system's verdict on it is cached
/// and the load takes milliseconds.  The first exec of a build nobody
/// ran yet, which took 38.6 s for an adhoc-signed one, does not happen
/// here: the probe paid it, within its own 20 s.  What is left is a
/// stalled syspolicyd (114 s for twenty sessions, 204 s once), which no
/// bound short of minutes covers, and which is better reported as a
/// failed start than shown as a pane that sits starting; the bound is
/// the probe's, the longest this code gives a verdict on our own binary.
pub const EXEC_DEADLINE: Duration = Duration::from_secs(20);

/// The trampoline's end of the pipe its spawner waits on.
const READY_FD: c_int = 3;

/// `argv`: [exe, FLAG, PROTOCOL, cwd or "", program, argv0, args...].
/// Takes the terminal on 0-2, says [`HELLO`], enters the directory (a
/// stale one leaves the shell where it is, as before), marks every
/// descriptor from 3 on to close at the exec, and execs; returns at once
/// in any other process.  Only libc calls: the Rust runtime is not set
/// up yet.
extern "C" fn trampoline(argc: c_int, argv: *const *const c_char, _envp: *const *const c_char) {
    // SAFETY: the loader passes argv with argc entries and a null after them
    unsafe {
        if argc < 2 || CStr::from_ptr(*argv.add(1)).to_bytes() != FLAG.as_bytes() {
            return;
        }
        // asked to be a trampoline, it never goes on as anything else: a
        // short argv, or a spawner of another build, gets no hello, so
        // the spawner reports it
        if argc < 6 || CStr::from_ptr(*argv.add(2)).to_bytes() != PROTOCOL.as_bytes() {
            marspot_sys::_exit(126);
        }
        // a new session, whose group the terminal puts in front; without
        // either the shell cannot take its hangup or its keys
        if marspot_sys::setsid() < 0 {
            marspot_sys::_exit(126);
        }
        if marspot_sys::ioctl(0, marspot_sys::TIOCSCTTY as marspot_sys::c_ulong, 0 as c_int) < 0 {
            marspot_sys::_exit(126);
        }
        // shorter than PIPE_BUF, so written whole or not at all
        if marspot_sys::write(READY_FD, HELLO.as_ptr().cast(), HELLO.len()) != HELLO.len() as isize {
            marspot_sys::_exit(126);
        }
        let cwd = *argv.add(3);
        if *cwd != 0 {
            marspot_sys::chdir(cwd);
        }
        // the spawn handed over only 0-3, but what loaded before this
        // initialiser may have opened more; READY_FD is among those marked
        crate::inherited_fds::close_inherited(crate::inherited_fds::close_limit(), &[]);
        // the environment is the one the spawn gave, the shell's own;
        // execvp searches its PATH for a bare program name
        marspot_sys::execvp(*argv.add(4), argv.add(5));
        marspot_sys::_exit(127);
    }
}

#[used]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(target_os = "linux", unsafe(link_section = ".init_array"))]
static TRAMPOLINE: extern "C" fn(c_int, *const *const c_char, *const *const c_char) = trampoline;

/// A new terminal of `config.size` and the shell on it: the master and
/// the shell's pid.
pub(crate) fn spawn(config: &PtyConfig) -> io::Result<(OwnedFd, i32)> {
    // the initialiser is linked in wherever this is
    std::hint::black_box(&TRAMPOLINE);
    // a test puts a slow or silent stand-in there, with a shorter deadline
    let exe = match std::env::var_os("MARSPOT_TEST_PTY_TRAMPOLINE") {
        Some(p) => p.into(),
        None => crate::platform::pid_exe_path(std::process::id() as i32)
            .ok_or_else(|| io::Error::other("this process's executable could not be read"))?,
    };
    let ms = std::env::var("MARSPOT_TEST_PTY_DEADLINE_MS").ok().and_then(|v| v.parse().ok());
    spawn_through(&exe, config, ms.map_or(EXEC_DEADLINE, Duration::from_millis))
}

/// [`spawn`] with the trampoline at `exe` and the deadline spelled out,
/// so a test can put another program there without waiting it out.
pub(crate) fn spawn_through(exe: &Path, config: &PtyConfig, deadline: Duration) -> io::Result<(OwnedFd, i32)> {
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG).arg(PROTOCOL).arg(config.cwd.as_deref().unwrap_or("")).arg(&config.program);
    cmd.arg(config.argv0.as_deref().unwrap_or(&config.program)).args(&config.args);
    let filtered = !(config.env_remove_prefixes.is_empty() && config.env_set.is_empty());
    if filtered {
        cmd.envs(environment(config));
    }
    let (master, slave) = open_pair(config)?;
    let (ready, ready_w) = ready_pipe()?;
    let s = slave.as_raw_fd();
    let fds = [(s, 0), (s, 1), (s, 2), (ready_w.as_raw_fd(), READY_FD)];
    // nothing of ours but the terminal; no signal blocked and SIGPIPE,
    // SIGHUP, SIGINT, SIGQUIT and SIGTERM at their defaults whatever this
    // process ignores or was started ignoring (nohup, a background job):
    // a shell that cannot take its hangup outlives its pane
    let opts = Opts { fds: &fds, clear_env: filtered, reset_signals: true, ..Default::default() };
    let mut child = launch::spawn(&cmd, &opts)?;
    // our copy of the slave closes here: the pane's hangup needs the shell's alone
    drop(slave);
    drop(ready_w);
    if let Err(e) = await_hello(&ready, Instant::now() + deadline) {
        // what did not say it is our trampoline is no shell of ours: it
        // goes, and the pane takes its failed start
        // one that has exited already is a zombie, which kill may not find
        let stopped = match child.kill() {
            Err(k) if k.raw_os_error() != Some(marspot_sys::ESRCH) => Err(k),
            _ => child.wait().map(drop),
        };
        let cause = format!("the pane's shell did not start through {}: {e}", exe.display());
        return Err(match stopped {
            Ok(()) => io::Error::new(e.kind(), cause),
            Err(k) => io::Error::new(e.kind(), format!("{cause}; and it could not be stopped: {k}")),
        });
    }
    Ok((master, child.id() as i32))
}

/// Wait on `ready` until `end` for [`HELLO`].
fn await_hello(ready: &OwnedFd, end: Instant) -> io::Result<()> {
    let (mut got, mut buf) = (Vec::with_capacity(HELLO.len()), [0u8; HELLO.len()]);
    while got != HELLO {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "it did not say it is a trampoline within the deadline"));
        }
        let mut pfd = marspot_sys::pollfd { fd: ready.as_raw_fd(), events: marspot_sys::POLLIN, revents: 0 };
        // SAFETY: one pollfd on the stack
        let r = unsafe { marspot_sys::poll(&mut pfd, 1, left.as_millis().clamp(1, c_int::MAX as u128) as c_int) };
        if r == 0 {
            continue;
        }
        let want = HELLO.len() - got.len();
        // SAFETY: a read into a buffer on the stack from a pipe we own
        let n = if r < 0 { -1 } else { unsafe { marspot_sys::read(ready.as_raw_fd(), buf.as_mut_ptr().cast(), want) } };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            let msg = format!("it closed the pipe after {:?}, not protocol {PROTOCOL}", String::from_utf8_lossy(&got));
            return Err(io::Error::new(io::ErrorKind::InvalidData, msg));
        }
        got.extend_from_slice(&buf[..n as usize]);
        if !HELLO.starts_with(&got) {
            let msg = format!("it answered {:?}, not protocol {PROTOCOL}", String::from_utf8_lossy(&got));
            return Err(io::Error::new(io::ErrorKind::InvalidData, msg));
        }
    }
    Ok(())
}

/// A pipe, both ends close-on-exec, made under the exec lock: ours to
/// read, the trampoline's to say its hello on.
fn ready_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    crate::exec_lock::creating(|| {
        let mut fds = [0; 2];
        // SAFETY: two ints for pipe to fill
        if unsafe { marspot_sys::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just made, owned by nothing else
        let pair = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in fds {
            // SAFETY: fcntl on a descriptor owned above
            if unsafe { marspot_sys::fcntl(fd, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(pair)
    })
}

/// The environment the shell gets: this process's, less the prefixes
/// a pane must not inherit, plus what is set for this pane.  None of it
/// can hold a NUL (an environment arrives as C strings, and what is set
/// is a token and a PATH built from it); one that did would fail the
/// spawn with `InvalidInput`.
fn environment(config: &PtyConfig) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    use std::os::unix::ffi::OsStrExt;
    let mut kept: Vec<_> = std::env::vars_os()
        .filter(|(k, _)| !config.env_remove_prefixes.iter().any(|p| k.as_bytes().starts_with(p.as_bytes())))
        .collect();
    for (k, v) in &config.env_set {
        kept.retain(|(have, _)| have.as_bytes() != k.as_bytes());
        kept.push((k.into(), v.into()));
    }
    kept
}

/// The terminal's two ends, close-on-exec, made under the exec lock so no
/// exec of this image carries them off half made.
fn open_pair(config: &PtyConfig) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut winsize = marspot_sys::winsize {
        ws_row: config.size.rows,
        ws_col: config.size.cols,
        ws_xpixel: config.size.pixel_width,
        ws_ypixel: config.size.pixel_height,
    };
    crate::exec_lock::creating(|| {
        let (mut m, mut s): (RawFd, RawFd) = (-1, -1);
        // SAFETY: two ints to fill; no name asked for, default termios
        let r = unsafe { marspot_sys::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), &raw mut winsize) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just opened, owned by nothing else
        let pair = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
        for fd in [m, s] {
            // SAFETY: fcntl on a descriptor owned above
            if unsafe { marspot_sys::fcntl(fd, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(pair)
    })
}

#[cfg(all(test, target_os = "macos"))]
#[path = "pty_spawn_tests.rs"]
mod tests;
