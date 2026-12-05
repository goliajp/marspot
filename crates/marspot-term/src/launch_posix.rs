//! macOS: the child started by posix_spawn, its descriptors given by
//! file actions and `POSIX_SPAWN_CLOEXEC_DEFAULT`, the rest by attributes.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

use marspot_sys as sys;

use super::child::Child;
use super::{Io, Opts};

pub(super) fn spawn(cmd: &Command, opts: &Opts) -> io::Result<Child> {
    let mut argv = vec![cstr(cmd.get_program())?];
    for a in cmd.get_args() {
        argv.push(cstr(a)?);
    }
    let envp = environment(cmd, opts.clear_env)?;
    let mut actions = Actions::new()?;
    let pipes = Pipes::new([opts.stdin, opts.stdout, opts.stderr])?;
    for (fd, io) in [opts.stdin, opts.stdout, opts.stderr].into_iter().enumerate() {
        let fd = fd as RawFd;
        let handed = opts.fds.iter().any(|&(_, theirs)| theirs == fd);
        match io {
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
    fn open(&mut self, fd: RawFd, path: &CStr, oflag: sys::c_int) -> io::Result<()> {
        // SAFETY: an initialised action list; the path is copied
        check(unsafe { sys::posix_spawn_file_actions_addopen(&mut self.0, fd, path.as_ptr(), oflag, 0) })
    }
    fn chdir(&mut self, dir: &CStr) -> io::Result<()> {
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
        let mut dfl: sys::sigset_t = 0;
        // SAFETY: plain values; an initialised attribute set.  The mask
        // read is this thread's, the one a fork here would have passed on
        unsafe {
            if opts.reset_signals {
                sys::sigemptyset(&mut mask);
            } else {
                sys::sigprocmask(sys::SIG_BLOCK, std::ptr::null(), &mut mask);
            }
            sys::sigemptyset(&mut dfl);
            sys::sigaddset(&mut dfl, sys::SIGPIPE);
            if opts.reset_signals {
                for sig in [sys::SIGHUP, sys::SIGINT, sys::SIGQUIT, sys::SIGTERM] {
                    sys::sigaddset(&mut dfl, sig);
                }
            }
            check(sys::posix_spawnattr_setsigmask(&mut attr.0, &mask))?;
            check(sys::posix_spawnattr_setsigdefault(&mut attr.0, &dfl))?;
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

/// The pipes for the streams that are `Io::Piped`: `(ours, theirs)`.
struct Pipes([Option<(OwnedFd, OwnedFd)>; 3]);

impl Pipes {
    fn new(ios: [Io; 3]) -> io::Result<Self> {
        let mut out = [None, None, None];
        for (fd, io) in ios.into_iter().enumerate() {
            if io == Io::Piped {
                let (r, w) = pipe()?;
                // the child reads its stdin and writes the other two
                out[fd] = Some(if fd == 0 { (w, r) } else { (r, w) });
            }
        }
        Ok(Self(out))
    }

    fn theirs(&self, fd: RawFd) -> RawFd {
        self.0[fd as usize].as_ref().map_or(-1, |(_, t)| t.as_raw_fd())
    }

    /// Our ends; the child's ends close here, its copies being in the child.
    fn into_ours(self) -> [Option<OwnedFd>; 3] {
        self.0.map(|p| p.map(|(ours, _)| ours))
    }
}

/// A pipe, both ends close-on-exec, made under the exec lock so no exec
/// of this image catches it half made.
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    crate::exec_lock::creating(|| {
        let mut fds = [0; 2];
        // SAFETY: two ints for pipe to fill
        if unsafe { sys::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just made, owned by nothing else
        let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [&r, &w] {
            // SAFETY: fcntl on a descriptor owned above
            if unsafe { sys::fcntl(fd.as_raw_fd(), sys::F_SETFD, sys::FD_CLOEXEC) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((r, w))
    })
}
