//! What a test needs to change the process environment, own a scratch
//! directory and spawn children without leaving any of it behind.
//!
//! Compiled into every build so the tests of the crates above this one
//! can use it; nothing outside a test calls it.
//!
//! The environment is one table per process.  Under `cargo test` the
//! tests of a binary run on threads of that process, so two tests that
//! each set `MARSPOT_STATE_DIR` race, and one that removes it on the way
//! out sends the other's writes to the user's real state root.  Every
//! test that changes a variable holds [`EnvGuard`], which takes the one
//! process-wide lock and puts back what it changed when it is dropped,
//! panics included.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

std::thread_local! {
    static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Exclusive use of the process environment for one test.
///
/// Every variable it sets or removes is recorded the first time it is
/// touched and restored on drop.  [`EnvGuard::preserve`] records one
/// without changing it, for code under test that sets it itself.
pub struct EnvGuard {
    saved: Vec<(OsString, Option<OsString>)>,
    _lock: MutexGuard<'static, ()>,
}

impl EnvGuard {
    /// Take the lock.  A test that panicked while holding it does not
    /// poison it for the rest: its guard has already restored what it
    /// changed by the time the next one gets in.
    ///
    /// Panics when this thread already holds one, which would otherwise
    /// deadlock.
    pub fn new() -> Self {
        assert!(
            !HELD.with(|h| h.replace(true)),
            "this thread already holds an EnvGuard; take one per test"
        );
        let lock = ENV.lock().unwrap_or_else(|p| p.into_inner());
        Self {
            saved: Vec::new(),
            _lock: lock,
        }
    }

    pub fn set(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.preserve(key.as_ref());
        // SAFETY: every writer of the environment in a test holds ENV.
        unsafe { std::env::set_var(key, value) };
        self
    }

    pub fn remove(&mut self, key: impl AsRef<OsStr>) -> &mut Self {
        self.preserve(key.as_ref());
        // SAFETY: as in `set`.
        unsafe { std::env::remove_var(key) };
        self
    }

    pub fn preserve(&mut self, key: impl AsRef<OsStr>) -> &mut Self {
        let key = key.as_ref();
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_owned(), std::env::var_os(key)));
        }
        self
    }
}

impl Default for EnvGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..).rev() {
            // SAFETY: the lock is still held; it is released after this.
            match value {
                Some(v) => unsafe { std::env::set_var(&key, v) },
                None => unsafe { std::env::remove_var(&key) },
            }
        }
        HELD.with(|h| h.set(false));
    }
}

/// A fresh directory under the system temp dir, removed on drop.
///
/// The name carries the pid, a per-process counter and the clock, so two
/// runs, two worktrees or two tests of one binary never share one.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(tag: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "marspot-test-{tag}-{}-{}-{nanos}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("create the test's temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn join(&self, p: impl AsRef<Path>) -> PathBuf {
        self.path.join(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The binary `name` as built beside this test: the nearest directory
/// above the test's executable that holds a file of that name, which
/// is the profile directory, `target/<profile>/`.
///
/// For a binary of another package.  Cargo names those to a test in no
/// variable -- `CARGO_BIN_EXE_<name>` covers the test's own package,
/// and only its integration tests -- and how far below the profile
/// directory a test executable sits is cargo's to change: one level
/// through 1.99, four from 1.100.
pub fn built_binary(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("the test's own executable");
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(name))
        .find(|bin| bin.is_file())
        .unwrap_or_else(|| panic!("no {name} above {}: build it first", exe.display()))
}

/// `MARSPOT_STATE_DIR` pointed at a directory of this test's own.
///
/// `env` is declared first so it is dropped first: the variable goes
/// back before the directory it named is removed.
pub struct StateSandbox {
    pub env: EnvGuard,
    pub dir: TempDir,
}

impl StateSandbox {
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// One struct rather than a `(guard, dir)` pair: `let (_g, _) = …` would
/// drop the directory on the spot and leave the variable naming nothing.
pub fn sandbox_state_dir() -> StateSandbox {
    let dir = TempDir::new("state");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.path());
    StateSandbox { env, dir }
}

/// A script that starts `shell` without reading any startup file, for
/// a test that needs a real interactive shell but not the user's one.
///
/// The user's rc files make a test slow, and make what it sees depend
/// on whose machine it runs on.  A script rather than the shell itself
/// because `$SHELL` is one path with no arguments, and because a pane
/// starts its shell with a `-` in argv[0], which makes zsh and bash read
/// the login files: the kernel hands a script's interpreter its own
/// argv[0], so that dash never reaches the shell.
pub fn shell_without_rc_files(dir: &Path, shell: &str) -> PathBuf {
    let flags = match Path::new(shell).file_name().and_then(|n| n.to_str()) {
        Some("zsh") => "-f",
        Some("bash") => "--norc --noprofile",
        _ => "",
    };
    let name = Path::new(shell)
        .file_name()
        .map_or_else(|| "shell".into(), |n| n.to_string_lossy().into_owned());
    let script = dir.join(format!("{name}-without-rc"));
    std::fs::write(&script, format!("#!/bin/sh\nexec {shell} {flags}\n"))
        .expect("write the shell script");
    std::fs::set_permissions(
        &script,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
    )
    .expect("make the shell script executable");
    script
}

/// A child that is killed and reaped when the test is done with it,
/// however the test ends.
///
/// [`ChildGuard::group`] is for a child spawned with
/// `process_group(0)`: a shell script's children are not the script, and
/// killing only the script leaves them running.  The group is killed
/// while its leader is still unreaped, so the id cannot have been
/// reused by then.
pub struct ChildGuard {
    child: Child,
    group: bool,
}

impl ChildGuard {
    pub fn new(child: Child) -> Self {
        Self {
            child,
            group: false,
        }
    }

    pub fn group(child: Child) -> Self {
        Self { child, group: true }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }
}

impl std::ops::Deref for ChildGuard {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl std::ops::DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let pid = self.child.id() as marspot_sys::pid_t;
        if self.group && unreaped(pid) {
            unsafe { marspot_sys::killpg(pid, marspot_sys::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// True while `pid` is our child and has not been reaped: alive, or a
/// zombie whose id the kernel still holds.
fn unreaped(pid: marspot_sys::pid_t) -> bool {
    let mut info: marspot_sys::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        marspot_sys::waitid(
            marspot_sys::P_PID,
            pid as marspot_sys::id_t,
            &mut info,
            marspot_sys::WEXITED | marspot_sys::WNOWAIT | marspot_sys::WNOHANG,
        )
    };
    r == 0
}

/// Leave in `session_dir` what a session binary from before history
/// segments left there: a v4 scrollback pair holding `lines`, one line
/// of plain text each, and `log` as the live file of the rotating byte
/// log.  For a test of a pane whose session binary is replaced.
pub fn write_history_before_segments(session_dir: &Path, lines: &[String], log: &[u8]) {
    std::fs::create_dir_all(session_dir).expect("the session directory");
    let mut bin: Vec<u8> = Vec::new();
    bin.extend_from_slice(&0x5350_5301u32.to_le_bytes());
    bin.extend_from_slice(&4u32.to_le_bytes());
    bin.extend_from_slice(&(crate::grid::CELL_MEM_BYTES as u32).to_le_bytes());
    bin.extend_from_slice(&[0u8; 12]);
    bin.extend_from_slice(&1u64.to_le_bytes());
    let mut idx: Vec<u8> = Vec::new();
    for line in lines {
        idx.extend_from_slice(&(bin.len() as u64).to_le_bytes());
        let cells: Vec<crate::grid::Cell> = line.chars().map(|ch| crate::grid::Cell { ch, ..Default::default() }).collect();
        let body = crate::grid::Cell::slice_as_bytes(&cells);
        bin.extend_from_slice(&((3 + body.len()) as u32).to_le_bytes());
        bin.push(0);
        bin.extend_from_slice(&(cells.len() as u16).to_le_bytes());
        bin.extend_from_slice(body);
    }
    std::fs::write(session_dir.join("scrollback.bin"), bin).expect("the old records");
    std::fs::write(session_dir.join("scrollback.idx"), idx).expect("the old index");
    std::fs::write(session_dir.join("bytelog"), log).expect("the old log");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_until(mut done: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// The guard's whole contract, through the worst way out of a test:
    /// a panic while it is held, which also poisons the lock.
    #[test]
    fn a_guard_puts_back_what_it_changed_when_its_test_panics() {
        const NEW: &str = "MARSPOT_TEST_ENV_NEVER_SET";
        let home = std::env::var_os("HOME");
        let path = std::env::var_os("PATH");
        assert!(std::env::var_os(NEW).is_none());
        let r = std::panic::catch_unwind(|| {
            let mut env = EnvGuard::new();
            env.set("HOME", "/nowhere")
                .remove("PATH")
                .set(NEW, "1")
                .set("HOME", "/twice");
            panic!("the test failed while holding the guard");
        });
        assert!(r.is_err());
        let _again = EnvGuard::new();
        assert_eq!(std::env::var_os("HOME"), home, "a changed variable is put back");
        assert_eq!(std::env::var_os("PATH"), path, "a removed variable is put back");
        assert_eq!(std::env::var_os(NEW), None, "a variable that was not there is removed again");
    }

    /// Killing a shell script leaves its children running; the group
    /// guard is for exactly that.
    #[test]
    fn a_group_guard_takes_the_scripts_children_with_it() {
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        let mut child = ChildGuard::group(
            std::process::Command::new("/bin/sh")
                .args(["-c", "sleep 60 & echo $!; wait"])
                .process_group(0)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grandchild: marspot_sys::pid_t = line.trim().parse().unwrap();
        drop(child);
        let gone = wait_until(|| unsafe { marspot_sys::kill(grandchild, 0) } != 0);
        if !gone {
            unsafe { marspot_sys::kill(grandchild, marspot_sys::SIGKILL) };
        }
        assert!(gone, "the script's child {grandchild} outlived the guard");
    }

    /// What `shell_without_rc_files` is for, against the same shell
    /// started the ordinary interactive way: without that control the
    /// marker could be missing for any reason at all.
    #[test]
    fn the_scripted_shell_reads_no_startup_file() {
        use crate::pty::{Pty, PtyConfig};
        let home = TempDir::new("norc-home");
        let mut env = EnvGuard::new();
        env.set("HOME", home.path()).remove("ZDOTDIR");
        // The control reads the user's rc file and not the system's:
        // Ubuntu's /etc/zsh/zshrc runs compinit, which stops to ask
        // about group-writable completion directories and takes the
        // first letter of `exit` as its answer.
        for (shell, control, rc) in [("/bin/zsh", "-d", ".zshrc"), ("/bin/bash", "", ".bashrc")] {
            // a shell that cannot start reads nothing, and would pass
            // the second half for that reason alone
            assert!(std::path::Path::new(shell).is_file(), "{shell} is not installed, and this test runs it");
            let marker = home.join("rc-was-read");
            std::fs::write(home.join(rc), format!(": > {}\n", marker.display())).unwrap();
            let run = |program: String, args: Vec<String>| {
                let mut pty = Pty::spawn(PtyConfig {
                    program,
                    args,
                    size: crate::pty::TerminalSize {
                        cols: 80,
                        rows: 24,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .expect("spawn the shell");
                unsafe {
                    let fd = pty.raw_master();
                    marspot_sys::fcntl(fd, marspot_sys::F_SETFL, marspot_sys::fcntl(fd, marspot_sys::F_GETFL) | marspot_sys::O_NONBLOCK);
                }
                pty.write(b"exit\r").unwrap();
                let pid = pty.child_pid();
                let mut buf = [0u8; 4096];
                // the shell's output is read, so it never blocks writing
                // its prompt; the tail is kept to say what it was doing
                let mut tail: Vec<u8> = Vec::new();
                let exited = wait_until(|| {
                    while let Ok(n @ 1..) = pty.read(&mut buf) {
                        tail.extend_from_slice(&buf[..n]);
                        let excess = tail.len().saturating_sub(2048);
                        tail.drain(..excess);
                    }
                    let mut st = 0;
                    let reaped = unsafe { marspot_sys::waitpid(pid, &mut st, marspot_sys::WNOHANG) };
                    reaped != 0
                });
                assert!(exited, "{shell} did not exit; it last showed:\n{}", String::from_utf8_lossy(&tail).escape_debug());
            };
            let args = [control, "-i"].iter().filter(|a| !a.is_empty()).map(|a| a.to_string()).collect();
            run(shell.into(), args);
            assert!(marker.exists(), "the control: {shell} {control} -i reads {rc}");
            std::fs::remove_file(&marker).unwrap();
            run(
                shell_without_rc_files(home.path(), shell)
                    .to_string_lossy()
                    .into_owned(),
                Vec::new(),
            );
            assert!(!marker.exists(), "the scripted {shell} read {rc}");
        }
    }
}
