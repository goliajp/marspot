//! The countdown before an automatic move, and the retries after the
//! person cancels one: what is kept, apart from the passes that act on
//! it (`countdown_glue`).
//!
//! A move the rules let go ahead after a countdown (`Permit::countdown`)
//! waits `SECS` seconds with a card over the pane.  Typing in the pane
//! starts the count over, never putting the move off by more than
//! `PUSH_MAX_MS` in all.  A cancel holds that row for that pane until
//! its retry is due, 3, 10 and 30 minutes after the first, second and
//! third cancel; the path then judges the move again from the readings
//! of that pass, and counts down again only if it still wants it.  A
//! fourth cancel stops the row for the pane until the person moves it,
//! its claude exits or the cause goes away.  A retry no path asks about
//! for `DROP_AFTER_S` after it came due is no longer needed.
//!
//! One count per pane, one retry per pane and row, at most `RETRY_CAP`.

use std::collections::HashMap;

use marspot_agent::switch::rules::Row;
use marspot::shell_proto::PaneCountdown;

pub(super) const SECS: u8 = 5;
pub(super) const PUSH_MAX_MS: u64 = 60_000;
pub(super) const RETRY_AFTER_S: [i64; 3] = [180, 600, 1800];
pub(super) const DROP_AFTER_S: i64 = 300;
pub(super) const RETRY_CAP: usize = 128;
/// How long the core has to say it drew a count.
pub(super) const UNSEEN_MS: u64 = 1000;

#[cfg(test)]
thread_local! {
    /// Tests of the paths around a move run without the count, as
    /// before it; the tests of the count turn it on.
    static COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether moves count down: always, but in a test that did not ask.
#[cfg(not(test))]
pub(super) fn counting() -> bool {
    true
}

#[cfg(test)]
pub(super) fn counting() -> bool {
    COUNTING.get()
}

/// Moves on this thread count down from now on.
#[cfg(test)]
pub(super) fn count_in_this_test() {
    COUNTING.set(true);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Running {
    pub(super) row: Row,
    pub(super) from: u8,
    pub(super) to: u8,
    /// When the first count of this move started, wall clock ms.
    pub(super) first_ms: u64,
    pub(super) started_ms: u64,
    shown: bool,
    unseen_said: bool,
    asked: bool,
}

impl Running {
    pub(super) fn card(&self) -> PaneCountdown {
        let latest_ms = self.first_ms + PUSH_MAX_MS + SECS as u64 * 1000;
        let from = format!("P{}", self.from);
        PaneCountdown { started_ms: self.started_ms, secs: SECS, latest_ms, row: self.row.id().into(), from, to: format!("P{}", self.to) }
    }

    fn ends_ms(&self) -> u64 {
        self.started_ms + SECS as u64 * 1000
    }

    pub(super) fn pushed_s(&self) -> u64 {
        (self.started_ms - self.first_ms) / 1000
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Retry {
    pub(super) from: u8,
    pub(super) to: u8,
    /// How many times it was cancelled.
    pub(super) n: u8,
    pub(super) cancelled_at: i64,
    /// When it is judged again; none once stopped.
    pub(super) due: Option<i64>,
    /// The claude that ran when it was cancelled; another ends the retry.
    pub(super) pid: i32,
    judged: bool,
    last_asked: i64,
}

/// What a path's ask comes to on this pass.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// A count starts, or starts over; the card is to be said.
    Count { restarted: bool },
    /// The count runs on.
    Wait,
    /// The count ran out: the move goes ahead.
    Done(Running),
    /// A cancel holds the row.
    Blocked,
}

#[derive(Debug, Default)]
pub(super) struct Counts {
    pub(super) running: HashMap<u64, Running>,
    pub(super) retry: HashMap<(u64, Row), Retry>,
    /// The retry table changed since it was last written.
    pub(super) dirty: bool,
    pub(super) late: super::countdown_late::Late,
}

impl Counts {
    /// Whether a cancel holds `row` of pane `sid` at `now` (unix s).
    /// A due retry is judged now: `Some(n)` the first time it is.
    pub(super) fn blocked(&mut self, sid: u64, row: Row, now: i64) -> (bool, Option<u8>) {
        let Some(r) = self.retry.get_mut(&(sid, row)) else { return (false, None) };
        r.last_asked = now;
        match r.due {
            Some(due) if now >= due => {
                let first = !r.judged;
                r.judged = true;
                (false, first.then_some(r.n))
            }
            _ => (true, None),
        }
    }

    /// A path wants to move pane `sid` by `row` from `from` to `to`.
    /// `typed_ms`: the pane's last key (unix ms).  With `may_end` false
    /// a count that ran out waits for the ask that may end it.
    pub(super) fn ask(&mut self, sid: u64, row: Row, (from, to): (u8, u8), now_ms: u64, typed_ms: Option<u64>, may_end: bool) -> Step {
        if self.blocked(sid, row, (now_ms / 1000) as i64).0 {
            return Step::Blocked;
        }
        match self.running.get_mut(&sid) {
            Some(r) if r.row == row && r.to == to => {
                r.asked = true;
                if now_ms < r.ends_ms() || !may_end {
                    return Step::Wait;
                }
                let typed = typed_ms.is_some_and(|t| t >= r.started_ms);
                if typed && now_ms < r.first_ms + PUSH_MAX_MS {
                    r.started_ms = now_ms;
                    r.shown = false;
                    r.unseen_said = false;
                    return Step::Count { restarted: true };
                }
                let r = self.running.remove(&sid).expect("just read");
                self.late.ran_out(sid, row, now_ms);
                self.dirty |= self.retry.remove(&(sid, row)).is_some();
                Step::Done(r)
            }
            _ => {
                let r = Running { row, from, to, first_ms: now_ms, started_ms: now_ms, shown: false, unseen_said: false, asked: true };
                self.running.insert(sid, r);
                Step::Count { restarted: false }
            }
        }
    }

    /// The person cancelled the count over `sid` at `now` (unix s), its
    /// claude `pid`: the retry it leaves, if a count ran.
    pub(super) fn cancel(&mut self, sid: u64, now: i64, pid: i32) -> Option<(Running, Retry)> {
        let r = self.running.remove(&sid)?;
        let n = self.retry.get(&(sid, r.row)).map_or(0, |x| x.n) + 1;
        let due = RETRY_AFTER_S.get(n as usize - 1).map(|s| now + s);
        if !self.retry.contains_key(&(sid, r.row)) && self.retry.len() >= RETRY_CAP {
            let oldest = self.retry.iter().min_by_key(|(_, x)| x.cancelled_at).map(|(k, _)| *k);
            oldest.map(|k| self.retry.remove(&k));
        }
        let entry = Retry { from: r.from, to: r.to, n, cancelled_at: now, due, pid, judged: false, last_asked: now };
        self.retry.insert((sid, r.row), entry.clone());
        self.dirty = true;
        Some((r, entry))
    }

    pub(super) fn withdraw(&mut self, sid: u64) -> Option<Running> {
        self.running.remove(&sid)
    }

    /// The core drew the count over `sid` that started at `started_ms`.
    pub(super) fn shown(&mut self, sid: u64, started_ms: u64) {
        if let Some(r) = self.running.get_mut(&sid).filter(|r| r.started_ms == started_ms) {
            r.shown = true;
        }
    }

    /// Counts the core has not said it drew `UNSEEN_MS` after they
    /// started, each once.
    pub(super) fn unseen(&mut self, now_ms: u64) -> Vec<(u64, Row)> {
        let mut out = Vec::new();
        for (sid, r) in self.running.iter_mut() {
            if !r.shown && !r.unseen_said && now_ms >= r.started_ms + UNSEEN_MS {
                r.unseen_said = true;
                out.push((*sid, r.row));
            }
        }
        out
    }

    /// The end of a pass at `now` (unix s): the counts no path asked
    /// for, taken back, and the retries no longer needed, dropped.
    pub(super) fn end_pass(&mut self, now: i64) -> (Vec<(u64, Running)>, Vec<(u64, Row, Retry)>) {
        let unasked: Vec<u64> = self.running.iter().filter(|(_, r)| !r.asked).map(|(s, _)| *s).collect();
        let withdrawn = unasked.into_iter().filter_map(|s| self.running.remove(&s).map(|r| (s, r))).collect();
        self.running.values_mut().for_each(|r| r.asked = false);
        let stale: Vec<(u64, Row)> = self
            .retry
            .iter()
            .filter(|(_, r)| r.due.is_some_and(|due| now - r.last_asked.max(due) >= DROP_AFTER_S))
            .map(|(k, _)| *k)
            .collect();
        let dropped: Vec<(u64, Row, Retry)> = stale.into_iter().filter_map(|k| self.retry.remove(&k).map(|r| (k.0, k.1, r))).collect();
        self.dirty |= !dropped.is_empty();
        (withdrawn, dropped)
    }

    /// Every retry of pane `sid`, and its count, forgotten: the person
    /// moved it, or its claude is another.
    pub(super) fn forget_pane(&mut self, sid: u64) -> Vec<Row> {
        let rows: Vec<Row> = self.retry.keys().filter(|k| k.0 == sid).map(|k| k.1).collect();
        rows.iter().for_each(|row| {
            self.retry.remove(&(sid, *row));
        });
        self.dirty |= !rows.is_empty();
        rows
    }

    /// The retries of rows whose cause went away, among `rows`, for `sid`.
    pub(super) fn forget_rows(&mut self, sid: u64, rows: &[Row]) -> Vec<Row> {
        let gone: Vec<Row> = rows.iter().copied().filter(|r| self.retry.remove(&(sid, *r)).is_some()).collect();
        self.dirty |= !gone.is_empty();
        gone
    }

    /// Panes whose claude is no longer the one a retry was left for.
    pub(super) fn exited(&self, pid_of: impl Fn(u64) -> Option<i32>) -> Vec<u64> {
        let mut out: Vec<u64> = self.retry.iter().filter(|((sid, _), r)| pid_of(*sid).is_some_and(|p| p != r.pid)).map(|((s, _), _)| *s).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether automatic moves of pane `sid` stopped after a fourth cancel.
    pub(super) fn stopped(&self, sid: u64) -> bool {
        self.retry.iter().any(|((s, _), r)| *s == sid && r.due.is_none())
    }

    /// Panes a cancel holds now, for the planner to leave alone.
    pub(super) fn held_sids(&self, now: i64) -> impl Iterator<Item = u64> + '_ {
        self.retry.iter().filter(move |(_, r)| r.due.is_none_or(|d| now < d)).map(|((s, _), _)| *s)
    }

    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.running.retain(|sid, _| live(*sid));
        self.late.retain(&live);
        let before = self.retry.len();
        self.retry.retain(|(sid, _), _| live(*sid));
        self.dirty |= self.retry.len() != before;
    }

    /// The retry table, one row per line:
    /// `sid row from to n cancelled_at due|- pid`.
    pub(super) fn encode(&self) -> String {
        let mut rows: Vec<_> = self.retry.iter().collect();
        rows.sort_by_key(|((sid, row), _)| (*sid, row.id()));
        let mut out = String::new();
        for ((sid, row), r) in rows {
            let due = r.due.map_or("-".to_string(), |d| d.to_string());
            out.push_str(&format!("{sid}\t{}\t{}\t{}\t{}\t{}\t{due}\t{}\n", row.id(), r.from, r.to, r.n, r.cancelled_at, r.pid));
        }
        out
    }

    /// What [`Self::encode`] wrote; a line that does not read is skipped.
    pub(super) fn decode(text: &str) -> Self {
        let mut c = Counts::default();
        for line in text.lines().take(RETRY_CAP) {
            let f: Vec<&str> = line.split('\t').collect();
            let Some(row) = f.get(1).and_then(|id| Row::ALL.into_iter().find(|r| r.id() == *id)) else { continue };
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok());
            let (Some(sid), Some(from), Some(to), Some(n), Some(at), Some(pid)) = (f[0].parse::<u64>().ok(), num(2), num(3), num(4), num(5), num(7)) else { continue };
            let due = f.get(6).and_then(|v| v.parse::<i64>().ok());
            let r = Retry { from: from as u8, to: to as u8, n: n as u8, cancelled_at: at, due, pid: pid as i32, judged: false, last_asked: at };
            c.retry.insert((sid, row), r);
        }
        c
    }
}

#[cfg(test)]
#[path = "countdown_tests.rs"]
mod tests;
