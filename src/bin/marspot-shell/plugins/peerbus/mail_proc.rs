//! The message process, `marspot-peer mail`: the one writer of the
//! record of messages between panes.  The shell starts it and owns it:
//! it ends with the shell.  A silent update exec's the shell and keeps
//! the process running; the new image says hello to it over its control
//! socket and takes it over, and an image that does not (an older
//! build) has it stop by itself.  It is handed no messages yet.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use marspot_peer::json;
use marspot_term::{lx_info, lx_warn};

/// How long a hello or a stop gets for its answer.
const ANSWER: Duration = Duration::from_secs(2);
/// A process that ended is started again at most this often.
const RESTART_EVERY: Duration = Duration::from_secs(30);

pub(super) struct MailProc {
    pid: i32,
    dir: PathBuf,
    started: Instant,
    /// Waited for: its pid may be another process's now.
    gone: bool,
}

/// `<state>/peerbus/mail`: its record, control socket and pid file.
pub(super) fn dir() -> PathBuf {
    marspot_term::paths::state_root().join("peerbus").join("mail")
}

/// Take over the process an earlier image of this shell started, or
/// start one.  None when neither works; the shell runs on without it.
pub(super) fn start(dir: &Path, bin: Option<PathBuf>) -> Option<MailProc> {
    let me = std::process::id() as i32;
    if let Some(pid) = hello(dir, me) {
        // a child of this pid; this image waits for it now, not the
        // pass that reaps what an earlier image left
        crate::inherited::disown(pid);
        lx_info!("peerbus.mail.adopted", "the message process an earlier image started answered hello", pid = pid);
        return Some(MailProc { pid, dir: dir.to_path_buf(), started: Instant::now(), gone: false });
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
    // what it says when it ends; one run's worth, never growing
    let err = std::fs::File::create(dir.join("mail.err"))?;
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

/// The pid of the message process serving `dir` for this shell, once it
/// has taken the hello.
fn hello(dir: &Path, me: i32) -> Option<i32> {
    let v = ask(dir, &format!(r#"{{"op":"hello","pid":{me}}}"#))?;
    if v.get("ok").and_then(json::Value::bool) != Some(true) {
        lx_warn!("peerbus.mail.hello_refused", v.str_at("error").unwrap_or("?"));
        return None;
    }
    v.get("pid").and_then(json::Value::i64).map(|p| p as i32)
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

    /// Started again if it ended, at most every [`RESTART_EVERY`].
    pub(super) fn keep(mut self, bin: impl FnOnce() -> Option<PathBuf>) -> Option<MailProc> {
        if !self.ended() {
            return Some(self);
        }
        if self.started.elapsed() < RESTART_EVERY {
            return Some(self);
        }
        lx_warn!("peerbus.mail.ended", "the message process ended; starting it again", pid = self.pid);
        start(&self.dir, bin())
    }

    /// Ask it to stop and wait for it, as the shell quits.
    pub(super) fn stop(mut self) {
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
