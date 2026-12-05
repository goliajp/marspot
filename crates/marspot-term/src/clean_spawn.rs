//! Children that take along no descriptor they were not given.
//!
//! macOS has no `SOCK_CLOEXEC`, no `pipe2` and no `accept4`: std's
//! sockets, socket pairs, accepted connections and the pipes of a piped
//! stdin, stdout or stderr are made first and marked close-on-exec after,
//! and a child that another thread forks in between inherits them. A
//! child holding one end of a control socket keeps the other end from
//! ever seeing EOF, and one holding a pty's slave keeps the pty from
//! seeing the hangup.
//!
//! Rather than keeping creators and spawners apart with a lock (a spawn
//! returns only once the child has exec'd, and the first exec of a new
//! binary can take most of a minute), every child closes the inheritance
//! itself: between fork and exec it marks every descriptor from 3 up that
//! lacks `FD_CLOEXEC`, except those it is handed on purpose, so the exec
//! drops them. Its copy of the descriptor table is the one forked, so a
//! descriptor caught in its window in the parent is caught here too.
//! Nothing is held while spawning.
//!
//! Guaranteed: every child the shell, the session or the libraries they
//! link start through this module, and the pane's shell forked in `pty`,
//! starts with descriptors 0-2 and the ones it is handed, nothing else.
//! Not covered: children started any other way (the source scan in
//! `clean_spawn_scan_tests` fails on a new one in the shell, the session
//! and their libraries), the core binary, and `crates/marspot-embed`.
//! A process replacing its own image is the other half: see `exec_lock`.

use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Output, Stdio};

use crate::inherited_fds;

/// `cmd.spawn()`; the child keeps 0-2 only.
pub fn spawn(cmd: &mut Command) -> io::Result<Child> {
    spawn_keeping(cmd, &[])
}

/// `cmd.spawn()`; the child keeps 0-2 and `keep`, which a `pre_exec`
/// hook set on `cmd` before this call puts in place (that hook runs
/// first). Each call adds a hook to `cmd`: build a command per spawn.
pub fn spawn_keeping(cmd: &mut Command, keep: &'static [RawFd]) -> io::Result<Child> {
    // read before fork: getrlimit is not for a forked child of a multithreaded parent
    let limit = inherited_fds::close_limit();
    // SAFETY: the hook only calls fcntl, async-signal-safe, and allocates nothing
    unsafe {
        cmd.pre_exec(move || {
            inherited_fds::close_inherited(limit, keep);
            Ok(())
        });
    }
    cmd.spawn()
}

/// `cmd.status()`: the child inherits the stdio it was given.
pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
    spawn(cmd)?.wait()
}

/// `cmd.output()`, except that the stdio is always set here: stdin from
/// `/dev/null`, stdout and stderr captured.
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    spawn(cmd)?.wait_with_output()
}

/// [`output`] with stderr thrown away instead of captured.
pub fn output_quiet(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    spawn(cmd)?.wait_with_output()
}

/// The same as methods, for a command built in one chain.
pub trait CleanSpawn {
    fn clean_spawn(&mut self) -> io::Result<Child>;
    fn clean_status(&mut self) -> io::Result<ExitStatus>;
    fn clean_output(&mut self) -> io::Result<Output>;
    fn clean_output_quiet(&mut self) -> io::Result<Output>;
}

impl CleanSpawn for Command {
    fn clean_spawn(&mut self) -> io::Result<Child> {
        spawn(self)
    }

    fn clean_status(&mut self) -> io::Result<ExitStatus> {
        status(self)
    }

    fn clean_output(&mut self) -> io::Result<Output> {
        output(self)
    }

    fn clean_output_quiet(&mut self) -> io::Result<Output> {
        output_quiet(self)
    }
}

#[cfg(test)]
#[path = "clean_spawn_scan_tests.rs"]
mod scan;

#[cfg(test)]
#[path = "clean_spawn_tests.rs"]
mod tests;
