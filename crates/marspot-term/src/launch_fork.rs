//! Off macOS: the child started by `Command`, which forks there.  Only
//! the core libraries are built for Linux, to keep them portable; no
//! process of the product runs this.  The hook below does what macOS's
//! spawn attributes and file actions do.

use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use marspot_sys as sys;

use super::child::Child;
use super::{Io, Opts};

pub(super) fn spawn(cmd: &Command, opts: &Opts) -> io::Result<Child> {
    let mut c = Command::new(cmd.get_program());
    c.args(cmd.get_args());
    if opts.clear_env {
        c.env_clear();
    }
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    if let Some(dir) = cmd.get_current_dir() {
        c.current_dir(dir);
    }
    let stdio = |io: Io| match io {
        Io::Inherit => Stdio::inherit(),
        Io::Null => Stdio::null(),
        Io::Piped => Stdio::piped(),
    };
    c.stdin(stdio(opts.stdin)).stdout(stdio(opts.stdout)).stderr(stdio(opts.stderr));
    if let Some(pgid) = opts.pgroup {
        c.process_group(pgid);
    }
    let fds: Vec<(RawFd, RawFd)> = opts.fds.to_vec();
    let keep: Vec<RawFd> = fds.iter().map(|&(_, theirs)| theirs).collect();
    let (setsid, reset) = (opts.setsid, opts.reset_signals);
    let limit = crate::inherited_fds::close_limit();
    // SAFETY: dup2, fcntl, setsid, signal and sigprocmask only, all
    // async-signal-safe; nothing allocates (the vectors were made before)
    unsafe {
        c.pre_exec(move || {
            for &(ours, theirs) in &fds {
                let r = if ours == theirs { sys::fcntl(theirs, sys::F_SETFD, 0) } else { sys::dup2(ours, theirs) };
                if r < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if setsid && sys::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if reset {
                for sig in [sys::SIGHUP, sys::SIGINT, sys::SIGQUIT, sys::SIGTERM] {
                    sys::signal(sig, sys::SIG_DFL);
                }
                let mut none: sys::sigset_t = std::mem::zeroed();
                sys::sigemptyset(&mut none);
                sys::sigprocmask(sys::SIG_SETMASK, &none, std::ptr::null_mut());
            }
            crate::inherited_fds::close_inherited(limit, &keep);
            Ok(())
        });
    }
    let mut child = c.spawn()?;
    let ours = [child.stdin.take().map(Into::into), child.stdout.take().map(Into::into), child.stderr.take().map(Into::into)];
    // the pid is reaped through `Child`; std's handle neither waits nor kills on drop
    Ok(Child::new(child.id() as sys::pid_t, ours))
}
