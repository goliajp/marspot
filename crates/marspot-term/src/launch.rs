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
//! reaches it.  The calling thread's signal mask, as a fork gives it,
//! and SIGPIPE back to its default, as `Command` gives every child.

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, ExitStatus, Output};

use marspot_sys as sys;

#[path = "launch_child.rs"]
mod child;
#[path = "launch_posix.rs"]
mod posix;

pub use child::Child;
use posix::{Actions, Attr};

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
    /// The child starts with no signal blocked and SIGHUP, SIGINT,
    /// SIGQUIT and SIGTERM at their defaults too: for a pane's shell,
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
    let mut argv = vec![cstr(cmd.get_program())?];
    for a in cmd.get_args() {
        argv.push(cstr(a)?);
    }
    let envp = environment(cmd, opts.clear_env)?;
    let mut actions = Actions::new()?;
    let pipes = child::Pipes::new([opts.stdin, opts.stdout, opts.stderr])?;
    for (fd, io) in [opts.stdin, opts.stdout, opts.stderr].into_iter().enumerate() {
        let fd = fd as RawFd;
        let handed = opts.fds.iter().any(|&(_, theirs)| theirs == fd);
        match io {
            _ if handed && io != Io::Inherit => {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a stream both handed over and redirected"));
            }
            Io::Inherit if handed => {}
            Io::Inherit => actions.inherit(fd)?,
            Io::Null => actions.open(fd, c"/dev/null", sys::O_RDWR)?,
            Io::Piped => actions.dup2(pipes.theirs(fd), fd)?,
        }
    }
    for &(ours, theirs) in opts.fds {
        if ours == theirs { actions.inherit(theirs)? } else { actions.dup2(ours, theirs)? }
    }
    if let Some(dir) = cmd.get_current_dir() {
        actions.chdir(&cstr(dir.as_os_str())?)?;
    }
    let attr = Attr::new(opts)?;
    let pid = spawn_found(&argv, &envp, &actions, &attr)?;
    Ok(Child::new(pid, pipes.into_ours()))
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

/// posix_spawn `argv[0]`, or the first match of it on the `PATH` in
/// `envp` when it has no `/`.  The child's `argv[0]` stays as given.
fn spawn_found(argv: &[CString], envp: &[CString], actions: &Actions, attr: &Attr) -> io::Result<sys::pid_t> {
    let argv_p = pointers(argv);
    let envp_p = pointers(envp);
    let try_path = |path: &CString| {
        let mut pid: sys::pid_t = 0;
        // SAFETY: every pointer refers to a value alive until the call returns
        let r = unsafe { sys::posix_spawn(&mut pid, path.as_ptr(), &actions.0, &attr.0, argv_p.as_ptr(), envp_p.as_ptr()) };
        if r == 0 { Ok(pid) } else { Err(io::Error::from_raw_os_error(r)) }
    };
    let name = argv[0].as_bytes();
    if name.contains(&b'/') {
        return try_path(&argv[0]);
    }
    if name.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let search = envp.iter().find_map(|kv| kv.as_bytes().strip_prefix(b"PATH=")).unwrap_or(b"/usr/bin:/bin:/usr/sbin:/sbin");
    let mut denied = None;
    for dir in search.split(|&b| b == b':') {
        let dir = if dir.is_empty() { &b"."[..] } else { dir };
        let mut full = dir.to_vec();
        full.push(b'/');
        full.extend_from_slice(name);
        let Ok(full) = CString::new(full) else { continue };
        match try_path(&full) {
            Ok(pid) => return Ok(pid),
            // as execvp: a match that cannot be run is reported only if nothing later can be
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => denied = Some(e),
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {}
            Err(e) => return Err(e),
        }
    }
    Err(denied.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
}

fn cstr(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul byte in a spawn argument"))
}

/// This process's environment, or none at `clear`, with `cmd`'s changes
/// applied.
fn environment(cmd: &Command, clear: bool) -> io::Result<Vec<CString>> {
    let mut vars: Vec<(OsString, OsString)> = if clear { Vec::new() } else { std::env::vars_os().collect() };
    for (k, v) in cmd.get_envs() {
        vars.retain(|(have, _)| have != k);
        if let Some(v) = v {
            vars.push((k.to_os_string(), v.to_os_string()));
        }
    }
    vars.iter()
        .map(|(k, v)| {
            let mut kv = k.as_bytes().to_vec();
            kv.push(b'=');
            kv.extend_from_slice(v.as_bytes());
            CString::new(kv).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul byte in the environment"))
        })
        .collect()
}

fn pointers(v: &[CString]) -> Vec<*mut sys::c_char> {
    v.iter().map(|s| s.as_ptr() as *mut sys::c_char).chain(std::iter::once(std::ptr::null_mut())).collect()
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
