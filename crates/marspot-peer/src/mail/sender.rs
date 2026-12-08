//! Which pane a message's sender is in, decided as the message goes
//! into the record.  A sender in a pane is re-addressed to come from it
//! (`post::from_pane`); a sender in none keeps its own address.  The
//! readable tables decide when one of them has the sender.  When none
//! does and a table file cannot be read, or the session record a row is
//! checked against cannot be, neither is known: a sender re-addressed
//! to its session's own inbox loses its answer once that session
//! restarts, so the files are read again for a while, and the message
//! is turned down if they still cannot be.
//!
//! A file unreadable and unchanged for [`STALE_AFTER`] is left behind
//! (a writer that died mid-write, a format this build does not read),
//! not one being written: it is passed over, and the sender taken to
//! be in no pane, so it cannot turn messages down for good.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use crate::frame::{self, Inbound};
use crate::panes::{self, Pane};
use crate::registry;

/// How long an unreadable table or record is read again.  Every writer
/// replaces these files in one step, so what cannot be read for this
/// long is not a write in progress.
const UNKNOWN_FOR: Duration = Duration::from_secs(2);
const AGAIN_AFTER: Duration = Duration::from_millis(50);
/// An unreadable file not written for this long is passed over.
const STALE_AFTER: Duration = Duration::from_secs(30);

/// [`UNKNOWN_FOR`], or `MARSPOT_TEST_SENDER_UNKNOWN_MS` in tests: a
/// table restored within the window is then tested on any host.
fn unknown_for() -> Duration {
    std::env::var("MARSPOT_TEST_SENDER_UNKNOWN_MS").ok().and_then(|v| v.parse().ok()).map_or(UNKNOWN_FOR, Duration::from_millis)
}

enum Sender {
    /// The frame re-addressed to come from the sender's pane.
    Pane(String),
    Outside,
    /// Why it is not known.
    Unknown(String),
}

/// Message frame `line` re-addressed to come from its sender's pane,
/// None for a sender in no pane, or why that cannot be told; the files
/// are read again no later than `deadline`.
pub(super) fn from_pane(line: &str, deadline: Option<Instant>) -> Result<Option<String>, String> {
    let Ok(Inbound::User(f)) = frame::parse_line(line.trim_end()) else { return Ok(None) };
    let Some(from) = f.from else { return Ok(None) };
    let window = Instant::now() + unknown_for();
    let until = deadline.map_or(window, |d| d.min(window));
    loop {
        match sender(line, &from) {
            Sender::Pane(l) => return Ok(Some(l)),
            Sender::Outside => return Ok(None),
            Sender::Unknown(why) => {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(format!("which pane the sender is in cannot be told: {why}. Send it again later"));
                }
                std::thread::sleep(AGAIN_AFTER.min(left));
            }
        }
    }
}

fn sender(line: &str, from: &str) -> Sender {
    let Some(path) = from.strip_prefix("uds:") else { return Sender::Outside };
    let (tables, unread) = panes::tables();
    let rows: Vec<&Pane> = tables.iter().flat_map(|t| &t.panes).filter(|p| p.has_inbox() && p.socket == path).collect();
    if rows.is_empty() {
        return match fresh(&unread) {
            Some(f) => Sender::Unknown(format!("marspot's pane table {} cannot be read", f.display())),
            None => passed_over(&unread, "pane table"),
        };
    }
    let entries = crate::peers::live_entries();
    let live: Vec<Pane> = rows.iter().filter(|p| panes::row_live(p, &entries)).map(|p| (*p).clone()).collect();
    if live.is_empty() {
        let records: Vec<PathBuf> = rows.iter().flat_map(|p| unreadable_records(p.pid)).collect();
        return match fresh(&records) {
            Some(r) => Sender::Unknown(format!("the session record {} cannot be read", r.display())),
            None => passed_over(&records, "session record"),
        };
    }
    super::post::from_pane(line, from, &live).map_or(Sender::Outside, Sender::Pane)
}

/// The first of `files` written within [`STALE_AFTER`]; one whose time
/// cannot be read counts as written now, and is read again.  A time
/// ahead of the clock counts as now, so the file is passed over once
/// the clock is [`STALE_AFTER`] past it.
fn fresh(files: &[PathBuf]) -> Option<&PathBuf> {
    let age = |f: &Path| std::fs::metadata(f).and_then(|m| m.modified()).ok().map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
    files.iter().find(|f| age(f).is_none_or(|a| a < STALE_AFTER))
}

/// Paths already said to be passed over: a file left for good is logged
/// once per process, not once per message.  Bounded by the files in the
/// registry directories.
static SAID: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn passed_over(stale: &[PathBuf], what: &str) -> Sender {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    for f in stale.iter().filter(|f| said.insert((*f).clone())) {
        eprintln!("marspot-mail: {what} {} cannot be read and has not changed for {}s; the sender is taken to be in no pane", f.display(), STALE_AFTER.as_secs());
    }
    Sender::Outside
}

/// The session records for `pid` that are there and do not read.
fn unreadable_records(pid: i32) -> Vec<PathBuf> {
    registry::default_dirs().iter().filter(|d| registry::record_path(d, pid).exists() && registry::read(d, pid).is_none()).map(|d| registry::record_path(d, pid)).collect()
}
