//! Telling the message process what a reporter saw: the shell about its
//! Codex sessions, the hooks about their sessions' turns.  A report the
//! process does not answer (it is restarting, or busy past the wait) is
//! left in its outbox, which it reads when it starts, when the shell
//! says hello, and when asked; nothing a reporter saw is lost to a
//! restart.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use crate::json::{self, Value};

/// How long a report waits for its answer.
pub const WAIT: Duration = Duration::from_secs(2);
/// The most the outbox holds; past it a report is dropped, said on stderr.
pub const OUTBOX_MAX: u64 = 4 << 20;

/// Send `req` (one JSON line) to the message process in `dir`: its
/// answer, or None once the report waits in the outbox.
pub fn send(dir: &Path, req: &str) -> Option<Value> {
    send_or_leave(dir, req).ok().flatten()
}

/// [`send`], telling a report left in the outbox (`Ok(None)`) from one
/// that could not even be left there (`Err`).
pub fn send_or_leave(dir: &Path, req: &str) -> Result<Option<Value>, String> {
    match ask(dir, req) {
        Ok(v) => Ok(Some(v)),
        Err(_) => {
            leave(dir, req)?;
            // a process that is up but was slow reads it now
            let _ = ask(dir, r#"{"op":"outbox"}"#);
            Ok(None)
        }
    }
}

/// One request and its answer, without the outbox.
pub fn ask(dir: &Path, req: &str) -> Result<Value, String> {
    let mut s = marspot_term::uds_path::connect(super::run::ctl_path(dir)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(WAIT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(WAIT)).map_err(|e| e.to_string())?;
    s.write_all(req.as_bytes()).and_then(|()| s.write_all(b"\n")).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).map_err(|e| e.to_string())?;
    json::parse(&line)
}

/// Put `req` in the outbox of `dir`.
pub fn leave(dir: &Path, req: &str) -> Result<(), String> {
    let path = super::run::outbox_path(dir);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > OUTBOX_MAX) {
        eprintln!("marspot-peer: the message process's outbox is full; a report is lost");
        return Err("the message process's outbox is full".into());
    }
    let f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path);
    // one write per line: appends of whole lines do not interleave
    f.and_then(|mut f| f.write_all(format!("{}\n", req.trim_end()).as_bytes())).map_err(|e| {
        eprintln!("marspot-peer: a report could not be left for the message process: {e}");
        format!("the message process's outbox cannot be written: {e}")
    })
}
