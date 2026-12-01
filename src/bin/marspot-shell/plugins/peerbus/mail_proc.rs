//! The message process, `marspot-peer mail`: the one writer of the
//! record of messages between panes.  The shell starts it and owns it:
//! it ends with the shell.  A silent update exec's the shell and keeps
//! the process running; the new image says hello to it over its control
//! socket and takes it over when it runs this build's binary and
//! protocol, or stops it and starts its own when not.  An image that
//! says no hello (an older build) has it stop by itself.  It is handed
//! no messages yet.
//!
//! When it cannot be started, or ends, it is started again after a wait
//! that doubles from [`RETRY_FIRST`] to [`RETRY_CAP`]; the wait is
//! written to `<dir>/mail.restart` for the process monitor.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use marspot_peer::json;
use marspot_peer::mail::run::{PROTO, exe_id};
use marspot_term::{lx_info, lx_warn};

/// How long a hello or a stop gets for its answer.
const ANSWER: Duration = Duration::from_secs(2);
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
}

/// `<state>/peerbus/mail`: its record, control socket and pid file.
pub(super) fn dir() -> PathBuf {
    marspot_term::paths::state_root().join("peerbus").join("mail")
}

pub(super) fn restart_path(dir: &Path) -> PathBuf {
    dir.join("mail.restart")
}

fn backoff(failures: u32) -> Duration {
    RETRY_FIRST.saturating_mul(1 << failures.saturating_sub(1).min(16)).min(RETRY_CAP)
}

impl Keeper {
    pub(super) fn start(dir: PathBuf, bin: Option<PathBuf>) -> Keeper {
        let mut k = Keeper { dir, proc: None, failures: 0, retry_at: None };
        k.try_start(bin);
        k
    }

    fn try_start(&mut self, bin: Option<PathBuf>) {
        self.proc = start(&self.dir, bin);
        match self.proc {
            Some(_) => {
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
    /// than the longest wait starts again at once.
    pub(super) fn keep(&mut self, bin: impl FnOnce() -> Option<PathBuf>) {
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
        if self.retry_at.is_some_and(|t| Instant::now() >= t) {
            self.try_start(bin());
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
pub(super) fn start(dir: &Path, bin: Option<PathBuf>) -> Option<MailProc> {
    let me = std::process::id() as i32;
    if let Some(h) = hello(dir, me) {
        // a child of this pid; this image waits for it now, not the
        // pass that reaps what an earlier image left
        let gone = crate::inherited::disown(h.pid);
        let old = MailProc { pid: h.pid, dir: dir.to_path_buf(), started: Instant::now(), gone };
        let current = bin.as_deref().and_then(exe_id);
        if h.proto == Some(PROTO) && (current.is_none() || current == h.exe) {
            lx_info!("peerbus.mail.adopted", "the message process an earlier image started answered hello", pid = h.pid);
            return Some(old);
        }
        lx_info!("peerbus.mail.replacing", "the message process runs another build; starting this one's", pid = h.pid, proto = h.proto.unwrap_or(0));
        old.stop();
    }
    let Some(bin) = bin else {
        lx_warn!("peerbus.mail.no_binary", "marspot-peer is not installed; no message process");
        return None;
    };
    match spawn(dir, &bin, me) {
        Ok(pid) => {
            lx_info!("peerbus.mail.started", "message process started", pid = pid, dir = dir.display().to_string());
            Some(MailProc { pid, dir: dir.to_path_buf(), started: Instant::now(), gone: false })
        }
        Err(e) => {
            lx_warn!("peerbus.mail.start_failed", &format!("{e}"), dir = dir.display().to_string());
            None
        }
    }
}

fn spawn(dir: &Path, bin: &Path, me: i32) -> std::io::Result<i32> {
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    let err = err_file(&dir.join("mail.err"))?;
    let child = Command::new(bin)
        .arg("mail")
        .arg(dir)
        .arg(me.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .spawn()?;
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

/// Ask on the control socket; the answer's line, parsed.
fn ask(dir: &Path, req: &str) -> Option<json::Value> {
    let mut s = marspot_term::uds_path::connect(marspot_peer::mail::run::ctl_path(dir)).ok()?;
    s.set_read_timeout(Some(ANSWER)).ok()?;
    s.set_write_timeout(Some(ANSWER)).ok()?;
    s.write_all(req.as_bytes()).and_then(|()| s.write_all(b"\n")).ok()?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).ok()?;
    json::parse(&line).ok()
}

struct Hello {
    pid: i32,
    proto: Option<i64>,
    exe: Option<String>,
}

/// The message process serving `dir` for this shell, once it has taken
/// the hello.
fn hello(dir: &Path, me: i32) -> Option<Hello> {
    let v = ask(dir, &format!(r#"{{"op":"hello","pid":{me}}}"#))?;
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

    /// Ask it to stop and wait for it.
    pub(super) fn stop(mut self) {
        if self.ended() {
            return;
        }
        let asked = ask(&self.dir, r#"{"op":"stop"}"#).is_some();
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
