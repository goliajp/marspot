//! The message process, `marspot-mail`: the one writer of the
//! record of messages between panes.  The shell starts it and owns it:
//! it ends with the shell.  A silent update exec's the shell and keeps
//! the process running; the new image says hello to it over its control
//! socket and takes it over when it runs this build's binary and
//! protocol, or has it stop and hand its relays to the one it starts
//! when not.  An image that says no hello (an older build) has it stop
//! by itself, relays and all.  The inboxes of the agent sessions hang
//! under it (`mail_client`), so they outlive the shell's image.
//!
//! When it cannot be started, or ends, it is started again after a wait
//! that doubles from [`RETRY_FIRST`] to [`RETRY_CAP`]; the wait is
//! written to `<dir>/mail.restart` for the process monitor.  After an
//! update from a release before marspot-mail there is no such binary
//! until the updater has fetched it: that is said once, and the binary
//! looked for when the updater says it came (`agents::changes`), on no
//! clock.

use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use marspot_peer::json;
use marspot_peer::mail::run::{PROTO, exe_id};
use marspot_term::{lx_info, lx_warn};

use super::mail_client::{self, ANSWER};
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_CAP: Duration = Duration::from_secs(600);
/// What `mail.err` keeps of earlier runs.
const ERR_KEEP: u64 = 64 << 10;

pub(super) struct MailProc {
    pid: i32,
    dir: PathBuf,
    started: Instant,
    /// Waited for: its pid may be another process's now.
    gone: bool,
}

/// The message process, or the wait before it is started again.
pub(super) struct Keeper {
    dir: PathBuf,
    proc: Option<MailProc>,
    /// Starts in a row that failed or soon ended.
    failures: u32,
    /// When to start it again; None while one runs.
    retry_at: Option<Instant>,
    /// There was no binary at the last look; the count of noted changes
    /// (`agents::changes`) then, another count being another look.
    missing: Option<u64>,
}

/// `<state>/peerbus/mail`: its record, control socket and pid file.
pub(crate) fn dir() -> PathBuf {
    marspot_term::paths::state_root().join("peerbus").join("mail")
}

/// What starts the message process and the relays a shell runs itself.
pub(super) struct MailBin {
    pub(super) path: PathBuf,
    /// `marspot-peer` of an earlier release, which runs relays as its
    /// `relay` mode; no release's runs the message process.
    pub(super) peer: bool,
}

/// The `marspot-mail` to start: in the binaries tree an update runs
/// from, where the updater's staged one is moved first, else beside
/// this binary, in the app bundle, or beside `marspot-peer`.  Failing
/// those, `marspot-peer`, for the relays alone.
pub(super) fn bin() -> Option<MailBin> {
    if let Err(e) = marspot_term::updater::promote_pending_mail() {
        lx_warn!("peerbus.mail.promote_failed", &format!("{e}"));
    }
    let tree = marspot_term::paths::binaries_root().join("current");
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let bundle = std::env::var_os("MARSPOT_BUNDLE_DIR").map(PathBuf::from);
    let peer = super::inbox::peer_bin();
    let peer_dir = peer.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    let mail = [Some(tree), beside, bundle, peer_dir].into_iter().flatten().map(|d| d.join("marspot-mail")).find(|p| p.is_file());
    match mail {
        Some(path) => Some(MailBin { path, peer: false }),
        None => peer.map(|path| MailBin { path, peer: true }),
    }
}

pub(super) fn restart_path(dir: &Path) -> PathBuf {
    dir.join("mail.restart")
}

fn backoff(failures: u32) -> Duration {
    RETRY_FIRST.saturating_mul(1 << failures.saturating_sub(1).min(16)).min(RETRY_CAP)
}

impl Keeper {
    pub(super) fn start(dir: PathBuf, bin: impl FnOnce() -> Option<MailBin>) -> Keeper {
        let mut k = Keeper { dir, proc: None, failures: 0, retry_at: None, missing: None };
        // read before the look: a binary that comes after it is a change
        k.try_start(super::super::agents::changes::count(), bin);
        k
    }

    fn try_start(&mut self, noted: u64, bin: impl FnOnce() -> Option<MailBin>) {
        let bin = bin().filter(|b| !b.peer);
        if bin.is_none() && hello(&self.dir, std::process::id() as i32).is_none() {
            if self.missing.replace(noted).is_none() {
                lx_warn!("peerbus.mail.no_binary", "marspot-mail is not installed; no message process until it is");
            }
            let _ = std::fs::remove_file(restart_path(&self.dir));
            self.retry_at = None;
            return;
        }
        self.missing = None;
        self.proc = start(&self.dir, bin);
        match self.proc {
            Some(_) => {
                mail_client::bump();
                self.retry_at = None;
                let _ = std::fs::remove_file(restart_path(&self.dir));
            }
            None => self.wait_to_retry(),
        }
    }

    fn wait_to_retry(&mut self) {
        self.failures += 1;
        let wait = backoff(self.failures);
        self.retry_at = Some(Instant::now() + wait);
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default() + wait;
        let _ = std::fs::write(restart_path(&self.dir), format!("{} {}\n", self.failures, at.as_secs()));
        lx_warn!("peerbus.mail.retry", "no message process; starting one again later", failures = self.failures, wait_s = wait.as_secs());
    }

    /// Started again once its wait is over; a process that ran longer
    /// than the longest wait starts again at once.  `noted` is the count of
    /// noted changes, read before this.
    pub(super) fn keep(&mut self, noted: u64, bin: impl FnOnce() -> Option<MailBin>) {
        if let Some(p) = self.proc.as_mut() {
            if !p.ended() {
                return;
            }
            let ran = p.started.elapsed();
            lx_warn!("peerbus.mail.ended", "the message process ended", pid = p.pid, ran_s = ran.as_secs());
            self.proc = None;
            if ran >= RETRY_CAP {
                self.failures = 0;
                self.retry_at = Some(Instant::now());
            } else {
                self.wait_to_retry();
            }
        }
        if self.missing.is_some_and(|seen| seen != noted) || self.retry_at.is_some_and(|t| Instant::now() >= t) {
            self.try_start(noted, bin);
        }
    }

    /// When the next start is due, while one is waited for.
    pub(super) fn retry_at(&self) -> Option<Instant> {
        self.retry_at
    }

    /// Stop it as the shell quits.
    pub(super) fn stop(self) {
        let _ = std::fs::remove_file(restart_path(&self.dir));
        if let Some(p) = self.proc {
            p.stop();
        }
    }
}

/// Take over the process an earlier image of this shell started, if it
/// runs `bin` and this protocol; otherwise stop it and start one.
/// None when no process could be started.
pub(super) fn start(dir: &Path, bin: Option<MailBin>) -> Option<MailProc> {
    let me = std::process::id() as i32;
    if let Some(h) = hello(dir, me) {
        // a child of this pid; this image waits for it now, not the
        // pass that reaps what an earlier image left
        let gone = crate::inherited::disown(h.pid);
        let old = MailProc { pid: h.pid, dir: dir.to_path_buf(), started: Instant::now(), gone };
        let current = bin.as_ref().and_then(|b| exe_id(&b.path));
        if h.proto == Some(PROTO) && (current.is_none() || current == h.exe) {
            lx_info!("peerbus.mail.adopted", "the message process an earlier image started answered hello", pid = h.pid);
            return Some(old);
        }
        lx_info!("peerbus.mail.replacing", "the message process runs another build; starting this one's", pid = h.pid, proto = h.proto.unwrap_or(0));
        old.stop_with(r#"{"op":"stop","keep":true}"#);
    }
    match spawn(dir, &bin?, me) {
        Ok(pid) => {
            let mut p = MailProc { pid, dir: dir.to_path_buf(), started: Instant::now(), gone: false };
            // the inboxes about to be opened are asked of it
            let ready = p.wait_ready();
            lx_info!("peerbus.mail.started", "message process started", pid = pid, dir = dir.display().to_string(), ready = ready);
            Some(p)
        }
        Err(e) => {
            lx_warn!("peerbus.mail.start_failed", &format!("{e}"), dir = dir.display().to_string());
            None
        }
    }
}

fn spawn(dir: &Path, bin: &MailBin, me: i32) -> std::io::Result<i32> {
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    let err = err_file(&dir.join("mail.err"))?;
    let mut cmd = Command::new(&bin.path);
    cmd.arg(dir).arg(me.to_string());
    let fds = [(err.as_raw_fd(), 2)];
    let opts = marspot_term::launch::Opts { stdin: marspot_term::launch::Io::Null, stdout: marspot_term::launch::Io::Null, fds: &fds, ..Default::default() };
    let child = marspot_term::launch::spawn(&cmd, &opts)?;
    Ok(child.id() as i32)
}

/// What the process says, appended after the last [`ERR_KEEP`] bytes
/// of earlier runs.
fn err_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut f = std::fs::OpenOptions::new().create(true).read(true).append(true).open(path)?;
    let len = f.metadata()?.len();
    if len > ERR_KEEP {
        let mut tail = Vec::with_capacity(ERR_KEEP as usize);
        f.seek(SeekFrom::Start(len - ERR_KEEP))?;
        f.read_to_end(&mut tail)?;
        f.set_len(0)?;
        f.write_all(&tail)?;
    }
    Ok(f)
}

struct Hello {
    pid: i32,
    proto: Option<i64>,
    exe: Option<String>,
}

/// The message process serving `dir` for this shell, once it has taken
/// the hello.
fn hello(dir: &Path, me: i32) -> Option<Hello> {
    let v = mail_client::ask(dir, &format!(r#"{{"op":"hello","pid":{me}}}"#), ANSWER)?;
    if v.get("ok").and_then(json::Value::bool) != Some(true) {
        lx_warn!("peerbus.mail.hello_refused", v.str_at("error").unwrap_or("?"));
        return None;
    }
    let pid = v.get("pid").and_then(json::Value::i64)? as i32;
    Some(Hello { pid, proto: v.get("proto").and_then(json::Value::i64), exe: v.str_at("exe").map(str::to_string) })
}

impl MailProc {
    /// Whether it has ended; waited for if so.
    pub(super) fn ended(&mut self) -> bool {
        if !self.gone {
            let mut status = 0;
            // SAFETY: a plain non-blocking wait for one pid of ours.
            let r = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            self.gone = r == self.pid || (r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD));
        }
        self.gone
    }

    /// Until its control socket answers, for up to [`ANSWER`]; false
    /// when it never did or ended.
    fn wait_ready(&mut self) -> bool {
        let until = Instant::now() + ANSWER;
        while marspot_term::uds_path::connect(marspot_peer::mail::run::ctl_path(&self.dir)).is_err() {
            if self.ended() || Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// Ask it to stop, relays and all, and wait for it.
    pub(super) fn stop(self) {
        self.stop_with(r#"{"op":"stop"}"#)
    }

    fn stop_with(mut self, req: &str) {
        if self.ended() {
            return;
        }
        let asked = mail_client::ask(&self.dir, req, ANSWER).is_some();
        let until = Instant::now() + ANSWER;
        while !self.ended() {
            if Instant::now() > until {
                lx_warn!("peerbus.mail.stop_slow", "the message process did not stop in time; it ends with the shell", pid = self.pid, asked = asked);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        lx_info!("peerbus.mail.stopped", "message process stopped", pid = self.pid);
    }
}

#[cfg(test)]
#[path = "mail_proc_tests.rs"]
mod tests;
