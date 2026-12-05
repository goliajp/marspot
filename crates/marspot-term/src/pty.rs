//! Pseudo-terminal management.
//!
//! Wraps macOS's `forkpty` syscall to spawn a child process with a controlling
//! terminal attached. Read/write happens on the master file descriptor; the
//! child's stdin/stdout/stderr are wired to the slave side.

use std::ffi::CString;
use std::io;
use std::os::raw::{c_char, c_int};
use std::os::unix::io::RawFd;
use std::ptr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PtyConfig {
    pub program: String,
    /// Extra args (does **not** include argv[0]; we push `program` for that).
    /// Matches `std::process::Command::args` semantics.
    pub args: Vec<String>,
    pub size: TerminalSize,
    /// Override for argv[0] passed to execvp.  `None` → use `program`
    /// directly.  `Some("-zsh")` → tells the shell to behave as a
    /// login shell (Unix convention: leading `-`).  iTerm2 / Terminal.app
    /// do this; marspot now matches so .zprofile / .bash_profile run and
    /// zsh's PROMPT_EOL_MARK doesn't fire on a fresh prompt because the
    /// non-login startup path leaves the cursor mid-line.
    pub argv0: Option<String>,
    /// Working directory for the child.  `None` → inherit marspot's
    /// cwd (which is `/` when launched via LaunchServices and would
    /// drop the user in the root directory).  Set to `$HOME` so a
    /// freshly-spawned shell opens where the user expects.
    pub cwd: Option<String>,
    /// Env-var name prefixes to strip from the child's environment.
    /// Empty (the default) → child inherits the parent env verbatim,
    /// as before.  Marspot's shell-spawn sites pass `["MARSPOT_"]`:
    /// the process-plumbing vars L1/L2 set on the way down
    /// (MARSPOT_SESSION_ID, MARSPOT_SHM_FD, surface ids, …) are
    /// meaningful only to marspot's own layers, and letting the
    /// user's shell inherit them caused real damage — a `cargo test`
    /// run inside a marspot pane picked up MARSPOT_SESSION_ID and
    /// overwrote that session's on-disk scrollback (2026-07-03).
    /// Only the parent-side snapshot is filtered; the parent's own
    /// env is untouched (L3 self-execv still sees its vars).
    pub env_remove_prefixes: Vec<String>,
    /// Variables to set in the child, applied **after** the removals.
    ///
    /// The order is the whole point. `env_remove_prefixes` exists
    /// because a pane must never inherit the launcher's session
    /// identity, and that stays true: whatever came down from the
    /// parent is stripped first. What goes in here is minted by
    /// marspot for *this* pane, in this spawn, so the rule it has to
    /// respect -- a pane gets the user's environment, never another
    /// session's -- is not weakened by it.
    ///
    /// Without this there is no way to hand a pane anything at all:
    /// every `MARSPOT_` name is removed by the filter it would have
    /// had to pass through.
    pub env_set: Vec<(String, String)>,
}

/// Environment prefixes a pane's shell must never inherit.
///
/// Two families, one reason.  `MARSPOT_` is this terminal's own
/// process plumbing (session id, shm and surface ids): a `cargo test`
/// run inside a pane once picked up `MARSPOT_SESSION_ID` and
/// overwrote that session's on-disk scrollback (2026-07-03).
///
/// The agent families are the same defect from the other direction.
/// A terminal inherits the environment of whatever launched it, and
/// if that was an agent session — `install-local.sh` run from inside
/// a claudecode pane, say — then every pane it opens carries that
/// session's identity: `CLAUDE_CODE_CHILD_SESSION`, its session id,
/// and its messaging socket and token.  Agents started in those panes
/// then believe they are children of that session: measured
/// 2026-09-07, four of them disabled transcript saving and exited
/// without a word, all pointing at one socket that was never theirs.
///
/// A pane gets the user's environment, never the launcher's session.
/// An agent the user starts INSIDE a pane still sets its own vars for
/// its own children — that happens below this boundary and is
/// untouched.
// gemini marks its children with the session id alone; `GEMINI_API_KEY`
// and the like are the user's own and stay
pub const SESSION_ENV_PREFIXES: &[&str] = &["MARSPOT_", "CLAUDE_CODE_", "CLAUDECODE", "CODEX_", "GEMINI_SESSION_ID"];

/// Owned handle to a spawned child process attached to a pseudo-terminal.
///
/// Drop sends SIGHUP, then SIGKILL after a short wait, and waits for the
/// child to be reaped. The master fd is closed in Drop. There is no path
/// where the fd or the child PID outlives the `Pty`.
pub struct Pty {
    master: RawFd,
    child: i32,
}

impl Pty {
    pub fn spawn(config: PtyConfig) -> io::Result<Self> {
        // Pre-allocate everything we'll need post-fork. The window between
        // fork and execv must only call async-signal-safe functions, so no
        // allocations after forkpty() returns in the child.
        let program = CString::new(config.program.as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "program path contains NUL")
        })?;
        let argv0 = match config.argv0.as_ref() {
            Some(s) => CString::new(s.as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "argv0 contains NUL"))?,
            None => program.clone(),
        };
        let arg_cstrings: Vec<CString> = config
            .args
            .iter()
            .map(|a| CString::new(a.as_bytes()))
            .collect::<Result<_, _>>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "argument contains NUL"))?;
        let cwd_cstring: Option<CString> = match config.cwd.as_ref() {
            Some(p) => Some(
                CString::new(p.as_bytes())
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "cwd contains NUL"))?,
            ),
            None => None,
        };

        // argv[0] = override-or-program, argv[1..] = args, argv[last] = NULL
        let mut argv: Vec<*const c_char> = Vec::with_capacity(arg_cstrings.len() + 2);
        argv.push(argv0.as_ptr());
        for arg in &arg_cstrings {
            argv.push(arg.as_ptr());
        }
        argv.push(ptr::null());

        // Filtered child environment, built pre-fork (allocation is
        // banned post-fork).  `None` when no prefixes are configured —
        // the child then inherits the parent env untouched, exactly
        // the pre-existing behaviour.  The child can't call
        // `unsetenv` (not async-signal-safe), so instead we swap the
        // global `environ` POINTER to this snapshot in the child —
        // a plain store, AS-safe — and let execvp (which reads
        // `environ` for both the child env and its PATH search) pick
        // it up.  Parent-side env is never modified.
        let filtered_env: Option<(Vec<CString>, Vec<*const c_char>)> =
            if config.env_remove_prefixes.is_empty() && config.env_set.is_empty() {
                None
            } else {
                use std::os::unix::ffi::OsStrExt;
                let mut kept: Vec<CString> = Vec::new();
                for (k, v) in std::env::vars_os() {
                    let kb = k.as_bytes();
                    if config
                        .env_remove_prefixes
                        .iter()
                        .any(|p| kb.starts_with(p.as_bytes()))
                    {
                        continue;
                    }
                    let mut kv = Vec::with_capacity(kb.len() + 1 + v.as_bytes().len());
                    kv.extend_from_slice(kb);
                    kv.push(b'=');
                    kv.extend_from_slice(v.as_bytes());
                    match CString::new(kv) {
                        Ok(c) => kept.push(c),
                        // An interior NUL can't be expressed in envp;
                        // such an entry is already unusable — drop it.
                        Err(_) => continue,
                    }
                }
                // After the removals, so a name the filter would have
                // taken out can still be handed to this pane on
                // purpose. Anything already present under the same
                // name is dropped -- the inherited one is the
                // launcher's, this one is ours.
                for (k, v) in &config.env_set {
                    let prefix = format!("{k}=");
                    kept.retain(|c| !c.to_bytes().starts_with(prefix.as_bytes()));
                    if let Ok(c) = CString::new(format!("{k}={v}")) {
                        kept.push(c);
                    }
                }
                let mut ptrs: Vec<*const c_char> = kept.iter().map(|c| c.as_ptr()).collect();
                ptrs.push(ptr::null());
                Some((kept, ptrs))
            };

        let winsize = marspot_sys::winsize {
            ws_row: config.size.rows,
            ws_col: config.size.cols,
            ws_xpixel: config.size.pixel_width,
            ws_ypixel: config.size.pixel_height,
        };

        let mut master_fd: c_int = -1;
        let close_limit = crate::inherited_fds::close_limit();
        // SAFETY: forkpty is the standard POSIX/BSD primitive for spawning a
        // controlling-terminal child.  We pass NULL for the slave name (we
        // don't need it back) and NULL termios (use defaults).
        // forkpty opens the pty pair and forks at once: under the spawn
        // gate no other thread's child is forked while the slave is open
        // here. The child never leaves the closure: it execs or exits.
        let pid = crate::spawn_gate::creating(|| {
            let pid = unsafe {
                marspot_sys::forkpty(
                    &mut master_fd,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &winsize as *const _ as *mut _,
                )
            };
            if pid == 0 {
                // Child.  Only async-signal-safe calls allowed here.
                // `chdir` is on the AS-safe list (POSIX-2008); falling
                // through to execvp on chdir failure rather than crashing
                // means a stale cwd path just leaves the shell wherever
                // forkpty put us.
                unsafe {
                    if let Some(ref c) = cwd_cstring {
                        marspot_sys::chdir(c.as_ptr());
                    }
                    // the shell needs its terminal and nothing else of ours
                    crate::inherited_fds::close_inherited(close_limit, &[]);
                    // nor our signals: this process is Rust and ignores
                    // SIGPIPE, and an ignored signal survives exec -- the
                    // shell's `yes | head` would end in "Broken pipe".
                    // A blocked mask would survive the same way, and so
                    // does what this process was started with: one that
                    // ignores SIGHUP (nohup, a background job) had a shell
                    // that cannot trap it and outlives its pane.
                    for sig in [marspot_sys::SIGPIPE, marspot_sys::SIGHUP, marspot_sys::SIGINT, marspot_sys::SIGQUIT, marspot_sys::SIGTERM] {
                        marspot_sys::signal(sig, marspot_sys::SIG_DFL);
                    }
                    let mut none: marspot_sys::sigset_t = std::mem::zeroed();
                    marspot_sys::sigemptyset(&mut none);
                    marspot_sys::sigprocmask(marspot_sys::SIG_SETMASK, &none, ptr::null_mut());
                    // Swap in the filtered env before exec.  The pointer
                    // store is async-signal-safe
                    // (no allocation, no locks) — this is why the array
                    // was fully built pre-fork.  execvp reads `environ`
                    // for the child env AND its PATH search, so the
                    // filtered PATH (kept — only configured prefixes are
                    // dropped) still resolves relative program names.
                    if let Some((_, ref ptrs)) = filtered_env {
                        crate::platform::set_environ(ptrs.as_ptr() as *mut *mut c_char);
                    }
                    // execvp does PATH search for relative names (e.g. "tmux")
                    // while still matching execv's behaviour for absolute
                    // paths.  Strict execv would refuse "tmux" outright.
                    marspot_sys::execvp(program.as_ptr(), argv.as_ptr());
                    // execvp only returns on failure.
                    marspot_sys::_exit(127);
                }
            }
            if pid < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(pid)
        })?;

        Ok(Pty {
            master: master_fd,
            child: pid,
        })
    }

    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_shared(buf)
    }

    pub fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_shared(buf)
    }

    /// Shared-reference variants of read/write — the kernel already
    /// serialises concurrent fd ops at its end, so Rust's `&mut`
    /// exclusivity isn't load-bearing here.  These let an `Arc<Pty>`
    /// be split between a reader thread (loop on `read_shared`) and
    /// a writer thread (loop on `write_shared`) without any extra
    /// Mutex.  Used by `marspot-shelld` where one PTY is shared
    /// between multiple subscriber threads.
    pub fn read_shared(&self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: master is a valid fd as long as `self` is alive (Drop closes it).
        let n = unsafe {
            marspot_sys::read(
                self.master,
                buf.as_mut_ptr() as *mut marspot_sys::c_void,
                buf.len(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }

    pub fn write_shared(&self, buf: &[u8]) -> io::Result<usize> {
        // SAFETY: master is a valid fd as long as `self` is alive.
        let n = unsafe { marspot_sys::write(self.master, buf.as_ptr() as *const marspot_sys::c_void, buf.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }

    /// Update the terminal's window size.  TIOCSWINSZ also delivers SIGWINCH
    /// to the foreground process group, so curses-style apps repaint.
    pub fn resize(&mut self, size: TerminalSize) -> io::Result<()> {
        let ws = marspot_sys::winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.pixel_width,
            ws_ypixel: size.pixel_height,
        };
        // SAFETY: master is a valid fd; ioctl is async-signal-safe and the
        // pointer outlives the call.
        let r = unsafe { marspot_sys::ioctl(self.master, marspot_sys::TIOCSWINSZ, &ws) };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn raw_master(&self) -> RawFd {
        self.master
    }

    pub fn child_pid(&self) -> i32 {
        self.child
    }

    /// Re-wrap an already-running child process whose master fd we still hold.
    ///
    /// Used by the shelld execv self-update path: the pre-exec image hands its
    /// (master_fd, child_pid) pairs across `execv` via an inherited fd table +
    /// a handoff manifest; the post-exec image reconstructs the `Pty` so Drop
    /// still owns SIGHUP-on-shutdown and master-fd close-on-shutdown for it.
    ///
    /// Caller guarantees `master` is a live PTY master fd (CLOEXEC cleared
    /// before `execv` so it survived) and `child` is a process that is still
    /// our direct child (`waitpid()`-reapable). PID is preserved across
    /// `execv` so the parent/child relationship spans the image swap.
    pub fn from_raw_master(master: RawFd, child: i32) -> Self {
        Pty { master, child }
    }

    /// Disassemble without firing `Drop`: take ownership of the (fd, pid)
    /// pair, skip the SIGHUP-and-close path. Used by the pre-exec image to
    /// extract every session's PTY before `execv` — once Drop runs we have
    /// killed the children, which is exactly what we are trying to avoid.
    pub fn into_raw_parts(self) -> (RawFd, i32) {
        let me = std::mem::ManuallyDrop::new(self);
        (me.master, me.child)
    }

}

impl Drop for Pty {
    /// Teardown, in the order the kernel needs rather than the order
    /// that reads naturally.
    ///
    /// The master fd is closed FIRST.  A child that is mid-exit can
    /// block indefinitely tearing down its controlling terminal while
    /// the master is still open and nobody is reading it — measured:
    /// with a `^Z`-suspended job in the pane, `waitpid` after `SIGKILL`
    /// never returned, the child sat in the `E` (exiting) state, and a
    /// test hung for 13 minutes until the runner killed it.  Closing
    /// the master drops the last reader, the slave side sees EOF, and
    /// the exit completes.
    ///
    /// Then: `SIGCONT` before the polite `SIGHUP`, because a stopped
    /// process never runs a signal handler — the shell has to be
    /// running to flush its history and hang up its own jobs.
    ///
    /// And finally the wait is BOUNDED at every step.  Leaving a
    /// zombie behind for a moment is a bounded, local cost; blocking
    /// the caller forever is not, and this runs on paths (pane close,
    /// L3 teardown) where forever means a wedged app.
    fn drop(&mut self) {
        if self.master >= 0 {
            unsafe {
                marspot_sys::close(self.master);
            }
            self.master = -1;
        }
        if self.child > 0 {
            unsafe {
                // Wake a stopped shell so the SIGHUP below is more than
                // a queued signal on a process that will never run.
                marspot_sys::kill(self.child, marspot_sys::SIGCONT);
                marspot_sys::kill(self.child, marspot_sys::SIGHUP);
            }
            if !self.reap_within(std::time::Duration::from_millis(100)) {
                unsafe {
                    marspot_sys::kill(self.child, marspot_sys::SIGCONT);
                    marspot_sys::kill(self.child, marspot_sys::SIGKILL);
                }
                // A SIGKILL'd process still has to be torn down by the
                // kernel; give that a bounded moment, then move on.
                let _ = self.reap_within(std::time::Duration::from_millis(500));
            }
            self.child = 0;
        }
    }
}

impl Pty {
    /// Poll for the child to be reapable until `budget` runs out.
    /// True = reaped (or already gone).  Never blocks past the budget.
    fn reap_within(&self, budget: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + budget;
        loop {
            let mut status: c_int = 0;
            let r = unsafe { marspot_sys::waitpid(self.child, &mut status, marspot_sys::WNOHANG) };
            if r > 0 {
                return true;
            }
            // not ours to reap: a shell launchd started for the pane,
            // or one already reaped.  it is gone when it no longer
            // takes a signal; pids are handed out in order, so the
            // number is not another process's within this budget
            if r < 0 && unsafe { marspot_sys::kill(self.child, 0) } != 0 {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Read from PTY until `needle` appears in the accumulated bytes, or until
    /// `timeout` elapses, or until EOF.  Used when the child stays alive and
    /// we just want to wait for a specific output to appear.
    fn read_until(pty: &mut Pty, needle: &[u8], timeout: Duration) -> Vec<u8> {
        let deadline = Instant::now() + timeout;
        let mut acc: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            if acc.windows(needle.len()).any(|w| w == needle) || Instant::now() >= deadline {
                break;
            }
            let mut pfd = marspot_sys::pollfd {
                fd: pty.raw_master(),
                events: marspot_sys::POLLIN,
                revents: 0,
            };
            let r = unsafe { marspot_sys::poll(&mut pfd, 1, 100) };
            if r < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if r == 0 {
                continue;
            }
            match pty.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => acc.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.raw_os_error() == Some(marspot_sys::EIO) => break,
                Err(_) => break,
            }
        }
        acc
    }

    /// A shell that is not this process's child and ignores the hangup
    /// still ends with its pane.
    #[test]
    fn a_shell_another_process_started_is_killed_when_it_ignores_the_hangup() {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", "(trap '' HUP; exec sleep 300) >/dev/null 2>&1 & echo $!"])
            .output()
            .unwrap();
        let pid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        assert_eq!(unsafe { marspot_sys::kill(pid, 0) }, 0, "the stand-in shell runs");
        let master = unsafe { marspot_sys::open(c"/dev/null".as_ptr(), marspot_sys::O_RDWR) };
        drop(Pty::from_raw_master(master, pid));
        let deadline = Instant::now() + Duration::from_secs(2);
        while unsafe { marspot_sys::kill(pid, 0) } == 0 {
            assert!(Instant::now() < deadline, "pid {pid} outlived its pane");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Reap a PTY's child process and close the master fd manually.  Used in
    /// tests until the real Drop impl is in place; afterwards this becomes a
    /// no-op safety net.
    fn force_cleanup(pty: &mut Pty) {
        if pty.child > 0 {
            unsafe {
                marspot_sys::kill(pty.child, marspot_sys::SIGKILL);
                let mut status: c_int = 0;
                marspot_sys::waitpid(pty.child, &mut status, 0);
            }
            pty.child = 0;
        }
        if pty.master >= 0 {
            unsafe {
                marspot_sys::close(pty.master);
            }
            pty.master = -1;
        }
    }

    /// Read from PTY until EOF or until `timeout` elapses, polling so the
    /// test never hangs.  Returns whatever bytes arrived.
    fn drain_until_eof_or_timeout(pty: &mut Pty, timeout: Duration) -> Vec<u8> {
        let mut output = Vec::new();
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 4096];
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining_ms = (deadline - now).as_millis().min(i32::MAX as u128) as i32;
            let mut pfd = marspot_sys::pollfd {
                fd: pty.raw_master(),
                events: marspot_sys::POLLIN,
                revents: 0,
            };
            let r = unsafe { marspot_sys::poll(&mut pfd, 1, remaining_ms.max(1)) };
            if r < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if r == 0 {
                continue; // timed out on this poll, loop will check deadline
            }
            match pty.read(&mut buf) {
                Ok(0) => break, // EOF
                Ok(n) => output.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // EIO is what macOS gives when the slave side is fully closed;
                // treat it as EOF.
                Err(e) if e.raw_os_error() == Some(marspot_sys::EIO) => break,
                Err(_) => break,
            }
        }
        output
    }

    #[test]
    fn spawn_echo_outputs_message() {
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/echo".into(),
            args: vec!["hello marspot".into()],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /bin/echo");

        let output = drain_until_eof_or_timeout(&mut pty, Duration::from_secs(2));
        let s = String::from_utf8_lossy(&output);
        assert!(
            s.contains("hello marspot"),
            "expected 'hello marspot' in output, got: {:?}",
            s
        );
    }

    /// The shell gets its terminal and nothing else this process has
    /// open. A descriptor without `FD_CLOEXEC` -- the frame region L2
    /// hands L3, for one -- used to reach the shell and every program
    /// it ran.
    #[test]
    fn the_shell_inherits_no_descriptor_but_its_terminal() {
        use std::os::fd::AsRawFd;
        let leaked = std::fs::File::open("/dev/null").unwrap();
        let fd = leaked.as_raw_fd();
        unsafe {
            let flags = marspot_sys::fcntl(fd, marspot_sys::F_GETFD);
            marspot_sys::fcntl(fd, marspot_sys::F_SETFD, flags & !marspot_sys::FD_CLOEXEC);
        }
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("[ -e /dev/fd/{fd} ] && echo LEAKED{fd}; echo DONE")],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /bin/sh");
        let out = String::from_utf8_lossy(&drain_until_eof_or_timeout(&mut pty, Duration::from_secs(2))).into_owned();
        assert!(out.contains("DONE"), "{out:?}");
        assert!(!out.contains("LEAKED"), "{out:?}");
    }

    /// What marspot mints for a pane reaches it, and the launcher's
    /// copy of the same name does not.
    ///
    /// The two have to be read together. `SESSION_ENV_PREFIXES`
    /// removes every `MARSPOT_` name on the way into a pane, for two
    /// incidents' worth of reason, so a variable marspot wants to
    /// *give* a pane has to be applied after that sweep or it is
    /// swept with everything else. The inherited value losing to the
    /// fresh one is the same rule from the other side: a pane gets
    /// this spawn's value, never the launcher's.
    #[test]
    fn a_var_set_for_this_pane_outlives_the_filter_that_removes_its_family() {
        let mut env = crate::test_env::EnvGuard::new();
        env.set("MARSPOT_TEST_GIVEN", "the launcher's");
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                r#"echo "G=${MARSPOT_TEST_GIVEN:-UNSET} S=${MARSPOT_TEST_SWEPT:-UNSET}""#.into(),
            ],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            env_remove_prefixes: vec!["MARSPOT_TEST_".into()],
            env_set: vec![("MARSPOT_TEST_GIVEN".into(), "this pane's".into())],
        })
        .expect("spawn /bin/sh");
        let output = drain_until_eof_or_timeout(&mut pty, Duration::from_secs(2));
        let s = String::from_utf8_lossy(&output);
        assert!(
            s.contains("G=this pane's"),
            "the value minted for this pane has to survive the sweep \
             that removes its whole family -- if the sweep ran last it \
             would read UNSET. got: {s:?}"
        );
        assert!(
            !s.contains("the launcher's"),
            "and the inherited one must not be there beside it: {s:?}"
        );
        assert!(
            s.contains("S=UNSET"),
            "a name nobody set for this pane is still swept: {s:?}"
        );
    }

    /// env_remove_prefixes strips matching vars from the child while
    /// keeping everything else (the child still needs PATH, HOME, …).
    /// Guards the 2026-07-03 class of bug: MARSPOT_SESSION_ID leaking
    /// into a pane's shell made descendant `cargo test` runs bind to —
    /// and overwrite — the session's real on-disk scrollback.
    #[test]
    fn spawn_env_remove_prefixes_strips_child_env() {
        // The vars only need to exist in THIS process for the child to
        // inherit them.
        let mut env = crate::test_env::EnvGuard::new();
        env.set("MARSPOT_TEST_LEAK_PROBE", "leaked")
            .set("MARSPOT_KEEP_PROBE", "kept");
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                r#"echo "L=${MARSPOT_TEST_LEAK_PROBE:-UNSET} K=${MARSPOT_KEEP_PROBE:-UNSET} P=${PATH:+SET}""#.into(),
            ],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            env_remove_prefixes: vec!["MARSPOT_TEST_".into()],
            env_set: Vec::new(),
        })
        .expect("spawn /bin/sh");
        let output = drain_until_eof_or_timeout(&mut pty, Duration::from_secs(2));
        let s = String::from_utf8_lossy(&output);
        assert!(
            s.contains("L=UNSET"),
            "prefixed var must be stripped, got: {s:?}"
        );
        assert!(
            s.contains("K=kept"),
            "non-matching var must survive, got: {s:?}"
        );
        assert!(
            s.contains("P=SET"),
            "PATH must survive the filter, got: {s:?}"
        );
        // Parent env is untouched — only the child snapshot is filtered.
        assert_eq!(
            std::env::var("MARSPOT_TEST_LEAK_PROBE").as_deref(),
            Ok("leaked")
        );
    }

    #[test]
    fn spawn_returns_live_child_pid() {
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /bin/sleep");

        let pid = pty.child_pid();
        assert!(pid > 0, "expected positive pid, got {}", pid);

        // kill -0 probes existence without signaling.  Returning 0 means the
        // process exists and we have permission to signal it.
        let probe = unsafe { marspot_sys::kill(pid, 0) };
        assert_eq!(
            probe,
            0,
            "expected child {} to be alive, kill -0 returned {} (errno {:?})",
            pid,
            probe,
            io::Error::last_os_error()
        );

        force_cleanup(&mut pty);
    }

    /// Read back the kernel's idea of the pty's winsize via the master fd —
    /// works on either side of the pty pair since they share the struct.
    fn read_winsize(fd: RawFd) -> marspot_sys::winsize {
        let mut ws: marspot_sys::winsize = unsafe { std::mem::zeroed() };
        let r = unsafe { marspot_sys::ioctl(fd, marspot_sys::TIOCGWINSZ, &mut ws) };
        assert_eq!(r, 0, "TIOCGWINSZ failed: {}", io::Error::last_os_error());
        ws
    }

    #[test]
    fn resize_propagates_winsize() {
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            size: TerminalSize {
                cols: 80,
                rows: 24,
                pixel_width: 0,
                pixel_height: 0,
            },
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /bin/sleep");

        let initial = read_winsize(pty.raw_master());
        assert_eq!(
            (initial.ws_col, initial.ws_row),
            (80, 24),
            "initial winsize wrong"
        );

        pty.resize(TerminalSize {
            cols: 132,
            rows: 50,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("resize");

        let after = read_winsize(pty.raw_master());
        assert_eq!(
            (after.ws_col, after.ws_row),
            (132, 50),
            "resize did not propagate"
        );

        force_cleanup(&mut pty);
    }

    #[test]
    fn write_to_child_round_trips() {
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/cat".into(),
            args: vec![],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /bin/cat");

        let n = pty.write(b"ping\n").expect("write");
        assert_eq!(n, 5);

        let acc = read_until(&mut pty, b"ping", Duration::from_secs(2));
        let s = String::from_utf8_lossy(&acc);
        assert!(
            s.contains("ping"),
            "expected 'ping' to round-trip via /bin/cat, got: {:?}",
            s
        );

        force_cleanup(&mut pty);
    }

    // ----- soak tests -----
    //
    // These run 1000+ spawn/drop cycles to verify Pty doesn't leak fds, child
    // processes, or memory.  They are #[ignore]'d so `cargo test` stays fast;
    // run them explicitly via `bin/soak.sh` or:
    //   cargo test pty::tests::soak_ -- --ignored --test-threads=1

    use crate::platform::testing::{count_open_fds as count_fds, current_rss_bytes};

    /// Number of file descriptors currently open by this process.  The
    /// readdir itself uses one fd briefly, but that offset cancels when
    /// we diff before and after.
    ///
    /// Panics rather than returning 0 when the fd table cannot be read:
    /// a leak test whose counter silently reads zero passes forever.
    fn count_open_fds() -> usize {
        count_fds().expect("the fd table has to be readable for a leak test to mean anything")
    }

    fn quick_spawn() -> Pty {
        Pty::spawn(PtyConfig {
            program: "/usr/bin/true".into(),
            args: vec![],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /usr/bin/true")
    }

    const SOAK_ITERATIONS: usize = 1000;

    #[test]
    #[ignore = "soak; run via bin/soak.sh"]
    fn soak_no_fd_leak_over_1000_spawns() {
        // Warm up so any one-time allocator/library opens are absorbed into
        // the baseline rather than counted as growth.
        for _ in 0..20 {
            drop(quick_spawn());
        }
        let baseline = count_open_fds();
        for _ in 0..SOAK_ITERATIONS {
            drop(quick_spawn());
        }
        let after = count_open_fds();
        let delta = after.saturating_sub(baseline);
        assert!(
            delta <= 1,
            "fd leak: baseline {} -> after {} ({} delta) over {} iters",
            baseline,
            after,
            delta,
            SOAK_ITERATIONS
        );
    }

    #[test]
    #[ignore = "soak; run via bin/soak.sh"]
    fn soak_no_unreaped_children_over_1000_spawns() {
        for _ in 0..SOAK_ITERATIONS {
            drop(quick_spawn());
        }
        // After Drop, every child must already be reaped.  waitpid(-1, WNOHANG)
        // returning -1 (with errno=ECHILD) means "no children" — the success
        // case.  Any positive return is an unreaped zombie.
        let mut status: c_int = 0;
        let r = unsafe { marspot_sys::waitpid(-1, &mut status, marspot_sys::WNOHANG) };
        if r > 0 {
            panic!(
                "found unreaped child pid={} after {} spawns",
                r, SOAK_ITERATIONS
            );
        }
    }

    #[test]
    #[ignore = "soak; run via bin/soak.sh"]
    fn soak_no_memory_growth_over_1000_spawns() {
        // Warm up the allocator's arena pool — first few spawns trigger
        // one-time mappings we don't want to count as a leak.
        for _ in 0..50 {
            drop(quick_spawn());
        }
        let baseline = current_rss_bytes();
        for _ in 0..SOAK_ITERATIONS {
            drop(quick_spawn());
        }
        let after = current_rss_bytes();

        // 5 MB tolerance: macOS allocator keeps some arenas mapped post-free.
        // A real per-iter leak of even 5 KB would surface as 5 MB across 1000.
        const TOLERANCE_BYTES: u64 = 5 * 1024 * 1024;
        let growth = after.saturating_sub(baseline);
        assert!(
            growth <= TOLERANCE_BYTES,
            "RSS grew {} bytes (baseline {} -> after {}) over {} iters; tolerance {} bytes",
            growth,
            baseline,
            after,
            SOAK_ITERATIONS,
            TOLERANCE_BYTES
        );
    }

    // ----- end soak tests -----

    /// A pane with a `^Z`-suspended job in it must still tear down.
    ///
    /// It did not: with the master closed last, the child sat in the
    /// kernel's `E` (exiting) state — its controlling terminal could
    /// not be torn down while an unread master fd was still open — and
    /// the `waitpid` after `SIGKILL` never returned.  A test hung for
    /// 13 minutes before the runner killed it; on the real thing this
    /// is a pane close, i.e. a wedged app.
    ///
    /// The assertion is a time bound, because "eventually" was never
    /// the problem.
    #[test]
    fn drop_does_not_hang_when_the_pane_holds_a_suspended_job() {
        use std::time::{Duration, Instant};
        // This one is about zsh's job control specifically -- ^Z
        // through the line discipline, and the tty's foreground group
        // moving. Without zsh the spawn still succeeds (the fork does;
        // the exec is what fails) and the only symptom is this test
        // timing out ten seconds later saying the shell never
        // settled, which is what the Linux CI leg reported on its
        // first run.
        //
        // Saying so and skipping, rather than weakening the test or
        // the gate: a test that needs something the host does not have
        // reports that, and a test that needs it and stays silent is a
        // bug in the test.
        if !std::path::Path::new("/bin/zsh").exists() {
            eprintln!("skipping: no /bin/zsh, and this test is about zsh's job control");
            return;
        }
        let mut pty = Pty::spawn(PtyConfig {
            program: "/bin/zsh".into(),
            args: vec!["-f".into()],
            size: TerminalSize::default(),
            argv0: None,
            cwd: Some("/".into()),
            ..Default::default()
        })
        .expect("spawn zsh");
        let shell = pty.child_pid();
        let master = pty.raw_master();
        unsafe {
            let fl = marspot_sys::fcntl(master, marspot_sys::F_GETFL);
            marspot_sys::fcntl(master, marspot_sys::F_SETFL, fl | marspot_sys::O_NONBLOCK);
        }
        // Wait for a state change on the tty's foreground group, so the
        // job is really running before it is suspended (and really
        // suspended before the drop).
        let settle = |want_job: bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut buf = [0u8; 4096];
            loop {
                while unsafe {
                    marspot_sys::read(master, buf.as_mut_ptr() as *mut marspot_sys::c_void, buf.len())
                } > 0
                {}
                if crate::platform::testing::has_foreground_job(shell)
                    == Some(want_job)
                {
                    return;
                }
                assert!(Instant::now() < deadline, "shell never settled");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        settle(false);
        pty.write(b"sleep 300\n").expect("write");
        settle(true);
        pty.write(&[0x1a]).expect("^Z"); // line discipline → SIGTSTP
        settle(false);

        let t = Instant::now();
        drop(pty);
        let took = t.elapsed();
        assert!(
            took < Duration::from_secs(3),
            "drop took {took:?} with a suspended job in the pane"
        );
        // The shell is gone; the orphaned job is not this test's to
        // keep alive either.
        std::thread::sleep(Duration::from_millis(100));
        assert_ne!(unsafe { marspot_sys::kill(shell, 0) }, 0, "shell should be gone");
        unsafe { marspot_sys::kill(-shell, marspot_sys::SIGKILL) };
    }

    #[test]
    fn drop_kills_child_and_closes_fd() {
        let pid;
        let master_fd;
        {
            let pty = Pty::spawn(PtyConfig {
                program: "/bin/sleep".into(),
                args: vec!["60".into()],
                size: TerminalSize::default(),
                argv0: None,
                cwd: None,
                ..Default::default()
            })
            .expect("spawn /bin/sleep");

            pid = pty.child_pid();
            master_fd = pty.raw_master();

            // Pre-condition: child is alive and fd is valid.
            assert_eq!(
                unsafe { marspot_sys::kill(pid, 0) },
                0,
                "child {} should be alive",
                pid
            );
            assert_ne!(
                unsafe { marspot_sys::fcntl(master_fd, marspot_sys::F_GETFD) },
                -1,
                "fd should be open"
            );
        } // Drop runs here

        // Give the kernel a beat to finish reaping.  100ms is generous; SIGHUP
        // on /bin/sleep terminates immediately so we expect well under that.
        std::thread::sleep(std::time::Duration::from_millis(50));

        // Child must be gone.
        let probe = unsafe { marspot_sys::kill(pid, 0) };
        let err = io::Error::last_os_error();
        assert_eq!(probe, -1, "child {} should be reaped", pid);
        assert_eq!(
            err.raw_os_error(),
            Some(marspot_sys::ESRCH),
            "expected ESRCH after Drop, got {:?}",
            err
        );

        // Master fd must be closed.
        let r = unsafe { marspot_sys::fcntl(master_fd, marspot_sys::F_GETFD) };
        let fd_err = io::Error::last_os_error();
        assert_eq!(r, -1, "master fd should be closed");
        assert_eq!(
            fd_err.raw_os_error(),
            Some(marspot_sys::EBADF),
            "expected EBADF on closed fd, got {:?}",
            fd_err
        );
    }

    #[test]
    fn into_raw_parts_skips_drop_then_from_raw_master_reassumes_ownership() {
        // Models the shelld execv handoff: pre-exec image takes the (fd, pid)
        // out without firing Drop; post-exec image rebuilds a Pty around them
        // and Drop still kills the child + closes the fd at shutdown.
        let pty = Pty::spawn(PtyConfig {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /bin/sleep");

        let (master_fd, child_pid) = pty.into_raw_parts();

        // Skipping Drop must leave both the child and the fd live — this is
        // the load-bearing invariant for execv handoff.
        assert!(child_pid > 0);
        assert_eq!(
            unsafe { marspot_sys::kill(child_pid, 0) },
            0,
            "child {} should still be alive after into_raw_parts",
            child_pid
        );
        assert_ne!(
            unsafe { marspot_sys::fcntl(master_fd, marspot_sys::F_GETFD) },
            -1,
            "master fd should still be open after into_raw_parts"
        );

        // Re-wrap: from_raw_master must take ownership cleanly. We don't
        // exercise reborn.drop() here because `drop_kills_child_and_closes_fd`
        // already covers it; running both tests in parallel under
        // `cargo test --lib` would race on fd-slot reuse and flake the
        // sibling test's F_GETFD assertion. The load-bearing claim of *this*
        // test is the round-trip preserves child + fd, not Drop semantics.
        let mut reborn = Pty::from_raw_master(master_fd, child_pid);
        assert_eq!(reborn.raw_master(), master_fd);
        assert_eq!(reborn.child_pid(), child_pid);
        force_cleanup(&mut reborn);
    }

    #[test]
    fn read_after_child_exits_returns_eof() {
        let mut pty = Pty::spawn(PtyConfig {
            program: "/usr/bin/true".into(),
            args: vec![],
            size: TerminalSize::default(),
            argv0: None,
            cwd: None,
            ..Default::default()
        })
        .expect("spawn /usr/bin/true");

        // /usr/bin/true exits immediately; drain must reach EOF/EIO well before
        // the timeout — this is the real assertion (no infinite blocking).
        let start = Instant::now();
        let _ = drain_until_eof_or_timeout(&mut pty, Duration::from_secs(3));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "expected EOF within 2s of /usr/bin/true exit, took {:?}",
            start.elapsed()
        );

        // After EOF, subsequent reads must report end-of-stream cleanly,
        // not block.  macOS reports EIO once the slave side is fully closed.
        let mut buf = [0u8; 16];
        match pty.read(&mut buf) {
            Ok(0) => {}
            Err(e) if e.raw_os_error() == Some(marspot_sys::EIO) => {}
            other => panic!("expected EOF/EIO after child exit, got {:?}", other),
        }
    }
}
