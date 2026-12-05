//! Starting a child process without forking this one.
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
//! it), descriptors 0-2 and those in `Opts::fds`, and nothing else;
//! the calling thread's signal mask, as a fork gives it, and SIGPIPE
//! back to its default, as `Command` gives every child.

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};

use marspot_sys as sys;

/// How the child starts beyond what its `Command` says.
#[derive(Clone, Copy, Debug, Default)]
pub struct Opts<'a> {
    /// `(ours, theirs)`: our descriptor `ours` is the child's `theirs`.
    /// An `ours` must not be another pair's `theirs`.
    pub fds: &'a [(RawFd, RawFd)],
    /// The child leads a new session (and so a new process group).
    pub setsid: bool,
    /// The child joins process group `pgid`, or a new one of its own at 0.
    pub pgroup: Option<sys::pid_t>,
    /// The child's environment is only what the `Command` sets, as after
    /// `Command::env_clear` (which a `Command` does not let us read back).
    pub clear_env: bool,
}

/// A child started by [`spawn`].  Dropping it neither kills nor reaps,
/// as with `std::process::Child`.
#[derive(Debug)]
pub struct Child {
    pid: sys::pid_t,
    status: Option<ExitStatus>,
}

/// Start `cmd`'s program as described above.  The program must be a
/// path: no `PATH` search is made.
pub fn spawn(cmd: &Command, opts: &Opts) -> io::Result<Child> {
    let path = cstr(cmd.get_program())?;
    if !path.as_bytes().contains(&b'/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "launch needs a path, not a name"));
    }
    let mut argv = vec![path.clone()];
    for a in cmd.get_args() {
        argv.push(cstr(a)?);
    }
    let envp = environment(cmd, opts.clear_env)?;
    let cwd = cmd.get_current_dir().map(|d| cstr(d.as_os_str())).transpose()?;
    let mut actions = Actions::new()?;
    for fd in 0..3 {
        if !opts.fds.iter().any(|&(_, theirs)| theirs == fd) {
            actions.inherit(fd)?;
        }
    }
    for &(ours, theirs) in opts.fds {
        if ours == theirs { actions.inherit(theirs)? } else { actions.dup2(ours, theirs)? }
    }
    if let Some(cwd) = &cwd {
        actions.chdir(cwd)?;
    }
    let attr = Attr::new(opts)?;
    let argv_p = pointers(&argv);
    let envp_p = pointers(&envp);
    let mut pid: sys::pid_t = 0;
    // SAFETY: every pointer refers to a value alive until the call returns
    let r = unsafe { sys::posix_spawn(&mut pid, path.as_ptr(), &actions.0, &attr.0, argv_p.as_ptr(), envp_p.as_ptr()) };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    Ok(Child { pid, status: None })
}

impl Child {
    pub fn id(&self) -> u32 {
        self.pid as u32
    }

    /// Its exit status if it has exited, reaping it then.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.status.is_none() {
            self.status = self.waitpid(sys::WNOHANG)?;
        }
        Ok(self.status)
    }

    /// Wait for its exit and reap it.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(s) = self.status {
            return Ok(s);
        }
        // a blocking waitpid returns only with the child's status or an error
        let s = self.waitpid(0)?.ok_or_else(|| io::Error::other("waitpid returned no child"))?;
        self.status = Some(s);
        Ok(s)
    }

    /// SIGKILL, unless it has been reaped already.
    pub fn kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        // SAFETY: the pid is our unreaped child, so it is not reused yet
        if unsafe { sys::kill(self.pid, sys::SIGKILL) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn waitpid(&self, options: sys::c_int) -> io::Result<Option<ExitStatus>> {
        let mut st = 0;
        loop {
            // SAFETY: the pid is our own child
            let r = unsafe { sys::waitpid(self.pid, &mut st, options) };
            if r == self.pid {
                return Ok(Some(ExitStatus::from_raw(st)));
            }
            if r == 0 {
                return Ok(None);
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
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

fn check(r: sys::c_int) -> io::Result<()> {
    if r == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(r)) }
}

struct Actions(sys::posix_spawn_file_actions_t);

impl Actions {
    fn new() -> io::Result<Self> {
        let mut a = std::ptr::null_mut();
        // SAFETY: initialises the value it is given
        check(unsafe { sys::posix_spawn_file_actions_init(&mut a) })?;
        Ok(Self(a))
    }
    fn inherit(&mut self, fd: RawFd) -> io::Result<()> {
        // SAFETY: an initialised action list
        check(unsafe { sys::posix_spawn_file_actions_addinherit_np(&mut self.0, fd) })
    }
    fn dup2(&mut self, ours: RawFd, theirs: RawFd) -> io::Result<()> {
        // SAFETY: an initialised action list
        check(unsafe { sys::posix_spawn_file_actions_adddup2(&mut self.0, ours, theirs) })
    }
    fn chdir(&mut self, dir: &CString) -> io::Result<()> {
        // SAFETY: an initialised action list; the path is copied
        check(unsafe { sys::posix_spawn_file_actions_addchdir_np(&mut self.0, dir.as_ptr()) })
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`
        unsafe { sys::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

struct Attr(sys::posix_spawnattr_t);

impl Attr {
    fn new(opts: &Opts) -> io::Result<Self> {
        let mut a = std::ptr::null_mut();
        // SAFETY: initialises the value it is given
        check(unsafe { sys::posix_spawnattr_init(&mut a) })?;
        let mut attr = Self(a);
        let mut flags = sys::POSIX_SPAWN_CLOEXEC_DEFAULT | sys::POSIX_SPAWN_SETSIGMASK | sys::POSIX_SPAWN_SETSIGDEF;
        let mut mask: sys::sigset_t = 0;
        let mut pipe: sys::sigset_t = 0;
        // SAFETY: plain values; an initialised attribute set.  The mask
        // read is this thread's, the one a fork here would have passed on
        unsafe {
            sys::sigprocmask(sys::SIG_BLOCK, std::ptr::null(), &mut mask);
            sys::sigemptyset(&mut pipe);
            sys::sigaddset(&mut pipe, sys::SIGPIPE);
            check(sys::posix_spawnattr_setsigmask(&mut attr.0, &mask))?;
            check(sys::posix_spawnattr_setsigdefault(&mut attr.0, &pipe))?;
        }
        if opts.setsid {
            flags |= sys::POSIX_SPAWN_SETSID;
        }
        if let Some(pgid) = opts.pgroup {
            flags |= sys::POSIX_SPAWN_SETPGROUP;
            // SAFETY: an initialised attribute set
            check(unsafe { sys::posix_spawnattr_setpgroup(&mut attr.0, pgid) })?;
        }
        // SAFETY: an initialised attribute set
        check(unsafe { sys::posix_spawnattr_setflags(&mut attr.0, flags as sys::c_short) })?;
        Ok(attr)
    }
}

impl Drop for Attr {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`
        unsafe { sys::posix_spawnattr_destroy(&mut self.0) };
    }
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
