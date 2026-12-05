//! Starting a child process without forking this one: the one way any
//! process of this workspace starts a child.
//!
//! `fork` in a process with other threads runs libSystem's at-fork
//! handlers in the child, and they abort the child when another thread
//! was inside a one-time initialisation (libnotify's, say) at that
//! moment: the child is killed before it ever execs.  `Command` avoids
//! fork only while no `pre_exec` is set, and every hook this workspace
//! had there (moving a descriptor to a fixed number, closing the rest,
//! starting a session) has a `posix_spawn` attribute instead, so the
//! child runs none of our code before its exec.
//!
//! What the child gets: the program, arguments, current directory and
//! environment of a `Command` (built the usual way, never spawned by
//! it; its stdio settings are not readable and so not used: say them in
//! [`Opts`]), descriptors 0-2 as `Opts` says and those in `Opts::fds`,
//! and nothing else (`POSIX_SPAWN_CLOEXEC_DEFAULT`): a descriptor
//! another thread holds between its creation and `FD_CLOEXEC` never
//! reaches it.  No signal blocked, whatever the calling thread blocks
//! (a session process blocks SIGTERM around its own exec, and std's
//! `Command` would pass that on), and SIGPIPE back to its default, as
//! `Command` gives every child.

use std::io;
use std::os::fd::RawFd;
use std::process::{Command, ExitStatus, Output};

use marspot_sys as sys;

#[path = "launch_child.rs"]
mod child;
#[cfg(target_os = "macos")]
#[path = "launch_posix.rs"]
mod imp;
#[cfg(not(target_os = "macos"))]
#[path = "launch_fork.rs"]
mod imp;

pub use child::Child;

/// Where one of the child's descriptors 0-2 comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Io {
    /// This process's own.
    #[default]
    Inherit,
    /// `/dev/null`, opened in the child.
    Null,
    /// A new pipe; our end is on the [`Child`].
    Piped,
}

/// How the child starts beyond what its `Command` says.
#[derive(Clone, Copy, Debug, Default)]
pub struct Opts<'a> {
    pub stdin: Io,
    pub stdout: Io,
    pub stderr: Io,
    /// `(ours, theirs)`: our descriptor `ours` is the child's `theirs`.
    /// An `ours` must not be another pair's `theirs`; a `theirs` of 0-2
    /// replaces that stream, whose [`Io`] must then be `Inherit`.
    pub fds: &'a [(RawFd, RawFd)],
    /// The child leads a new session (and so a new process group).
    pub setsid: bool,
    /// The child joins process group `pgid`, or a new one of its own at 0.
    pub pgroup: Option<sys::pid_t>,
    /// The child's environment is only what the `Command` sets, as after
    /// `Command::env_clear` (which a `Command` does not let us read back).
    pub clear_env: bool,
    /// The child starts with SIGHUP, SIGINT, SIGQUIT and SIGTERM at
    /// their defaults too: for a pane's shell,
    /// which must be able to take its hangup whatever this process was
    /// started with.
    pub reset_signals: bool,
}

impl Opts<'static> {
    /// Only the three streams said, everything else as by default.
    pub const fn stdio(stdin: Io, stdout: Io, stderr: Io) -> Self {
        Self { stdin, stdout, stderr, fds: &[], setsid: false, pgroup: None, clear_env: false, reset_signals: false }
    }
}

/// Start `cmd`'s program as described above.  A program without a `/`
/// is looked for on the child's `PATH` (the default path if it has
/// none), as `Command` does.
pub fn spawn(cmd: &Command, opts: &Opts) -> io::Result<Child> {
    for (fd, io) in [opts.stdin, opts.stdout, opts.stderr].into_iter().enumerate() {
        if io != Io::Inherit && opts.fds.iter().any(|&(_, theirs)| theirs == fd as RawFd) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a stream both handed over and redirected"));
        }
    }
    imp::spawn(cmd, opts)
}

/// `cmd`'s output: stdin from `/dev/null`, stdout and stderr captured.
pub fn output(cmd: &Command) -> io::Result<Output> {
    spawn(cmd, &Opts::stdio(Io::Null, Io::Piped, Io::Piped))?.wait_with_output()
}

/// [`output`] with stderr thrown away instead of captured.
pub fn output_quiet(cmd: &Command) -> io::Result<Output> {
    spawn(cmd, &Opts::stdio(Io::Null, Io::Piped, Io::Null))?.wait_with_output()
}

/// `cmd`'s exit status; the child inherits this process's 0-2.
pub fn status(cmd: &Command) -> io::Result<ExitStatus> {
    spawn(cmd, &Opts::default())?.wait()
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
