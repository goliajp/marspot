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
//! [`spawn`] returns once the trampoline has exec'd (or given up), as a
//! fork returned with the terminal already the child's: a caller that
//! asks at once who has the terminal's foreground gets the shell, not
//! "nobody" for as long as this binary takes to load.

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::raw::{c_char, c_int};
use std::process::Command;

use crate::launch::{self, Opts};
use crate::pty::PtyConfig;

/// The first argument that makes a process the trampoline.
pub const FLAG: &str = "--marspot-pty-exec";

/// The trampoline's end of the pipe its spawner waits on: closed by the
/// exec, or by the exit when the exec fails.
const READY_FD: c_int = 3;

/// `argv`: [exe, FLAG, cwd or "", program, argv0, args...].  Takes the
/// terminal on 0-2, enters the directory (a stale one leaves the shell
/// where it is, as before) and execs; returns at once in any other
/// process.  Only libc calls: the Rust runtime is not set up yet.
extern "C" fn trampoline(argc: c_int, argv: *const *const c_char, _envp: *const *const c_char) {
    // SAFETY: the loader passes argv with argc entries and a null after them
    unsafe {
        if argc < 5 || CStr::from_ptr(*argv.add(1)).to_bytes() != FLAG.as_bytes() {
            return;
        }
        marspot_sys::setsid();
        marspot_sys::ioctl(0, marspot_sys::TIOCSCTTY as marspot_sys::c_ulong, 0 as c_int);
        let cwd = *argv.add(2);
        if *cwd != 0 {
            marspot_sys::chdir(cwd);
        }
        marspot_sys::fcntl(READY_FD, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC);
        // the environment is the one the spawn gave, the shell's own;
        // execvp searches its PATH for a bare program name
        marspot_sys::execvp(*argv.add(3), argv.add(4));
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
    let exe = crate::platform::pid_exe_path(std::process::id() as i32)
        .ok_or_else(|| io::Error::other("this process's executable could not be read"))?;
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG).arg(config.cwd.as_deref().unwrap_or("")).arg(&config.program);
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
    let child = launch::spawn(&cmd, &opts)?;
    // our copy of the slave closes here: the pane's hangup needs the shell's alone
    drop(slave);
    drop(ready_w);
    // nothing is written: the read ends when the child's copy closes
    let (mut ready, mut buf) = (std::fs::File::from(ready), [0u8; 1]);
    while let Err(e) = std::io::Read::read(&mut ready, &mut buf) {
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    Ok((master, child.id() as i32))
}

/// A pipe, both ends close-on-exec, made under the exec lock: ours to
/// read, the trampoline's to hold until its exec.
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
/// a pane must not inherit, plus what is set for this pane.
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
