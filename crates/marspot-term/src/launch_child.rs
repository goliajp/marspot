//! A launched child and the pipes of its piped streams.

use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{ChildStderr, ChildStdin, ChildStdout, ExitStatus, Output};

use marspot_sys as sys;

use super::Io;

/// The pipes for the streams that are `Io::Piped`: `(ours, theirs)`.
pub(super) struct Pipes([Option<(OwnedFd, OwnedFd)>; 3]);

impl Pipes {
    pub(super) fn new(ios: [Io; 3]) -> io::Result<Self> {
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

    pub(super) fn theirs(&self, fd: RawFd) -> RawFd {
        self.0[fd as usize].as_ref().map_or(-1, |(_, t)| t.as_raw_fd())
    }

    /// Our ends; the child's ends close here, its copies being in the child.
    pub(super) fn into_ours(self) -> [Option<OwnedFd>; 3] {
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

/// A child started by [`super::spawn`].  Dropping it neither kills nor
/// reaps, as with `std::process::Child`.
#[derive(Debug)]
pub struct Child {
    pid: sys::pid_t,
    status: Option<ExitStatus>,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl Child {
    pub(super) fn new(pid: sys::pid_t, [i, o, e]: [Option<OwnedFd>; 3]) -> Self {
        Self { pid, status: None, stdin: i.map(Into::into), stdout: o.map(Into::into), stderr: e.map(Into::into) }
    }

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

    /// Close its stdin, if piped, then wait for its exit and reap it.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        if let Some(s) = self.status {
            return Ok(s);
        }
        // a blocking waitpid returns only with the child's status or an error
        let s = self.waitpid(0)?.ok_or_else(|| io::Error::other("waitpid returned no child"))?;
        self.status = Some(s);
        Ok(s)
    }

    /// Close its stdin, read its stdout and stderr to their ends, both
    /// at once so neither fills while the other is read, and reap it.
    pub fn wait_with_output(mut self) -> io::Result<Output> {
        drop(self.stdin.take());
        let (stdout, stderr) = read_both(self.stdout.take(), self.stderr.take())?;
        let status = self.wait()?;
        Ok(Output { status, stdout, stderr })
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

fn read_both(out: Option<ChildStdout>, err: Option<ChildStderr>) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let (mut o, mut e) = (Vec::new(), Vec::new());
    match (out, err) {
        (None, None) => {}
        (Some(mut out), None) => {
            out.read_to_end(&mut o)?;
        }
        (None, Some(mut err)) => {
            err.read_to_end(&mut e)?;
        }
        (Some(mut out), Some(mut err)) => {
            let mut open = [true, true];
            while open.iter().any(|&o| o) {
                let mut p = [out.as_raw_fd(), err.as_raw_fd()].map(|fd| sys::pollfd { fd, events: sys::POLLIN, revents: 0 });
                for (pf, &is_open) in p.iter_mut().zip(&open) {
                    if !is_open {
                        pf.fd = -1;
                    }
                }
                // SAFETY: two live pollfds; a negative fd is skipped
                if unsafe { sys::poll(p.as_mut_ptr(), 2, -1) } < 0 {
                    let x = io::Error::last_os_error();
                    if x.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(x);
                }
                for (k, pf) in p.iter().enumerate() {
                    if open[k] && pf.revents != 0 {
                        let mut buf = [0u8; 8192];
                        let n = if k == 0 { out.read(&mut buf)? } else { err.read(&mut buf)? };
                        if n == 0 {
                            open[k] = false;
                        } else {
                            (if k == 0 { &mut o } else { &mut e }).extend_from_slice(&buf[..n]);
                        }
                    }
                }
            }
        }
    }
    Ok((o, e))
}
