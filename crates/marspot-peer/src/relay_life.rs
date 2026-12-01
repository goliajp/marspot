//! How long a relay the message process started lives: until the agent
//! it stands for exits, and no longer than [`ORPHAN_WAIT`] after the
//! message process that owns it has gone with no other taking it over.
//!
//! A message process that takes over the relays (after a hand-over, or
//! started again after a crash) claims each one on its send socket
//! (`{"owner":<pid>}`); the relay then watches that process instead.
//! A relay nobody claims in time ends: its inbox has nobody to pass
//! messages to, and it would otherwise stay until its agent exits.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use crate::mail::daemon::Parent;

/// Longer than the longest wait before the shell starts a message
/// process again (ten minutes).
pub const ORPHAN_WAIT: Duration = Duration::from_secs(11 * 60);

pub enum Ev {
    Agent(Parent),
    Owner(i32, Parent),
    Claim(i32),
}

pub fn channel() -> (SyncSender<Ev>, Receiver<Ev>) {
    sync_channel(16)
}

/// [`ORPHAN_WAIT`], or the tests' shorter one.
pub fn orphan_wait() -> Duration {
    std::env::var("MARSPOT_TEST_RELAY_ORPHAN_MS").ok().and_then(|v| v.parse().ok()).map_or(ORPHAN_WAIT, Duration::from_millis)
}

/// Until `agent` exits, or `owner` (and each process that claims the
/// relay after it) has been gone for `orphan_wait` unclaimed.
#[cfg(target_os = "macos")]
pub fn wait(agent: i32, owner: Option<i32>, tx: SyncSender<Ev>, rx: Receiver<Ev>, orphan_wait: Duration) {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;
    if crate::mail::watch::start(agent, tx.clone(), Ev::Agent).is_err() {
        return;
    }
    let mut owner = owner;
    let mut orphan_until = None;
    if let Some(o) = owner
        && watch(o, &tx).is_err()
    {
        orphan_until = Some(Instant::now() + orphan_wait);
    }
    loop {
        let ev = match orphan_until {
            Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                Ok(ev) => ev,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(ev) => ev,
                Err(_) => return,
            },
        };
        match ev {
            Ev::Agent(Parent::Exit) => return,
            Ev::Owner(pid, Parent::Exit) if owner == Some(pid) => orphan_until = Some(Instant::now() + orphan_wait),
            Ev::Claim(pid) if watch(pid, &tx).is_ok() => {
                owner = Some(pid);
                orphan_until = None;
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "macos")]
fn watch(pid: i32, tx: &SyncSender<Ev>) -> std::io::Result<()> {
    crate::mail::watch::start(pid, tx.clone(), move |p| Ev::Owner(pid, p))
}

/// A claim request read on the send socket: the claiming pid, when the
/// line is one.
pub fn parse_claim(v: &crate::json::Value) -> Option<i32> {
    v.get("owner").and_then(crate::json::Value::i64).and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1)
}

/// Claim the relay whose send socket is `send` for this process.
pub fn claim(send: &std::path::Path) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    let mut s = marspot_term::uds_path::connect(send).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    s.write_all(format!("{{\"owner\":{}}}\n", std::process::id()).as_bytes()).map_err(|e| e.to_string())?;
    let mut answer = String::new();
    BufReader::new(&s).read_line(&mut answer).map_err(|e| e.to_string())?;
    match answer.trim_end() {
        "ok" => Ok(()),
        other => Err(other.to_string()),
    }
}
