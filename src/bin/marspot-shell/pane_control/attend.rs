//! How much each pane was typed into and held the keyboard, per hour:
//! counts and seconds only, never a key or its text.
//!
//! The key path adds one to a counter and does nothing else.  When the
//! keys go to another pane, the count so far and the time the pane held
//! them go to that pane's row in a fixed table.  Once an hour has ended,
//! the scan worker takes the table ([`take_hour`]) and writes one fact a
//! pane; there is no timer.  What was typed after the hour ended and
//! before that scan counts in the hour that ended.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Panes counted in one hour; past it the rest share the last row,
/// whose pane is then written as 0.
const ROWS: usize = 64;

const HOUR: i64 = 3600;

/// Keys since the keys last went to another pane.
static KEYS: AtomicU64 = AtomicU64::new(0);

static TALLY: Mutex<Tally> = Mutex::new(Tally::new());

/// One pane's hour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Attended {
    pub sid: u64,
    pub keys: u64,
    pub focus_s: u64,
    /// The hour, as the unix second it began.
    pub hour: i64,
}

#[derive(Clone, Copy)]
struct Row {
    sid: u64,
    keys: u64,
    focus_ms: u64,
}

struct Tally {
    rows: [Row; ROWS],
    len: usize,
    /// The pane keys go to; 0 for none.
    focus: u64,
    since: Option<Instant>,
    /// The hour counted, once the first scan named it.
    hour: Option<i64>,
}

impl Tally {
    const fn new() -> Tally {
        Tally { rows: [Row { sid: 0, keys: 0, focus_ms: 0 }; ROWS], len: 0, focus: 0, since: None, hour: None }
    }

    /// The keys and focus time up to `now` onto the focused pane's row.
    fn settle(&mut self, now: Instant) {
        let keys = KEYS.swap(0, Ordering::Relaxed);
        let held = self.since.map_or(0, |s| now.saturating_duration_since(s).as_millis() as u64);
        self.since = Some(now);
        if self.focus == 0 || (keys == 0 && held == 0) {
            return;
        }
        let i = match self.rows[..self.len].iter().position(|r| r.sid == self.focus) {
            Some(i) => i,
            None if self.len < ROWS => {
                self.rows[self.len] = Row { sid: self.focus, keys: 0, focus_ms: 0 };
                self.len += 1;
                self.len - 1
            }
            None => {
                self.rows[ROWS - 1].sid = 0;
                ROWS - 1
            }
        };
        self.rows[i].keys += keys;
        self.rows[i].focus_ms += held;
    }
}

fn tally() -> std::sync::MutexGuard<'static, Tally> {
    TALLY.lock().unwrap_or_else(|p| p.into_inner())
}

/// A key went to the core.  One relaxed add: the key path pays nothing
/// else.
pub(crate) fn key_pressed() {
    KEYS.fetch_add(1, Ordering::Relaxed);
}

/// The keys now go to `sid` (0: to no pane).
pub(crate) fn focus_moved(sid: u64) {
    focus_moved_at(sid, Instant::now());
}

fn focus_moved_at(sid: u64, at: Instant) {
    let mut t = tally();
    t.settle(at);
    t.focus = sid;
}

/// Each pane's counts of the hour that ended, once `now` (unix seconds)
/// is past it; empty otherwise.  The first call only names the hour.
pub(crate) fn take_hour(now: i64) -> Vec<Attended> {
    take_hour_at(now, Instant::now())
}

fn take_hour_at(now: i64, at: Instant) -> Vec<Attended> {
    let hour = now - now.rem_euclid(HOUR);
    let mut t = tally();
    let Some(was) = t.hour.filter(|h| *h < hour) else {
        t.hour.get_or_insert(hour);
        return Vec::new();
    };
    t.settle(at);
    let out = t.rows[..t.len].iter().map(|r| Attended { sid: r.sid, keys: r.keys, focus_s: r.focus_ms / 1000, hour: was }).collect();
    t.len = 0;
    t.hour = Some(hour);
    out
}

/// Carries the hour's counts so far across the shell's own exec:
/// `<hour>;<sid>:<keys>:<focus_ms>,…`.  A reader takes the first three
/// fields of a row and skips any after them; an image handed nothing,
/// or a value it cannot read, starts from zero.  Where the keys go is
/// not carried: the new core says so again.
pub(crate) const HANDOFF_ENV: &str = "MARSPOT_ATTEND";

/// The counts so far, settled at `at`, as the hand-over value.
fn hand_over_at(at: Instant, now: i64) -> String {
    let mut t = tally();
    t.settle(at);
    let mut s = format!("{};", t.hour.unwrap_or(now - now.rem_euclid(HOUR)));
    for (i, r) in t.rows[..t.len].iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{}:{}:{}", r.sid, r.keys, r.focus_ms));
    }
    s
}

fn parse(v: &str) -> Option<(i64, Vec<Row>)> {
    let (hour, rows) = v.split_once(';')?;
    let hour = hour.parse::<i64>().ok()?;
    let mut out = Vec::new();
    for r in rows.split(',').filter(|r| !r.is_empty()).take(ROWS) {
        let mut f = r.split(':').map(|x| x.parse::<u64>().ok());
        out.push(Row { sid: f.next()??, keys: f.next()??, focus_ms: f.next()?? });
    }
    Some((hour, out))
}

/// The counts the image before handed over, as this one's.
fn load(v: &str) {
    let Some((hour, rows)) = parse(v) else { return };
    let mut t = tally();
    t.rows[..rows.len()].copy_from_slice(&rows);
    t.len = rows.len();
    t.hour = Some(hour);
}

fn carry(cmd: &mut std::process::Command) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    cmd.env(HANDOFF_ENV, hand_over_at(Instant::now(), now));
}

/// Take the counts the image before handed over, and have every exec of
/// this image hand them on.
///
/// # Safety
/// Changes the environment: no other thread may exist yet.
pub(crate) unsafe fn adopt() {
    if let Ok(v) = std::env::var(HANDOFF_ENV) {
        // SAFETY: the caller's; children must not carry it
        unsafe { std::env::remove_var(HANDOFF_ENV) };
        load(&v);
    }
    crate::platform::exec_hooks::register(crate::platform::exec_hooks::ExecHook { name: "attend", before: || {}, failed: None, carry: Some(carry) });
}

#[cfg(test)]
#[path = "attend_tests.rs"]
mod tests;
