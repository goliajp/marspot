//! The observer's thread: when it walks, and what it tells the
//! supervisor.
//!
//! The supervisor no longer passes once a second while a pane is awake,
//! and its passes were what kept the observer to its interval.  So while
//! the supervisor is awake the observer keeps to it on its own, and
//! knocks the supervisor when a walk finds the panes changed in a way a
//! pass acts on: a pane opened or closed, its shell replaced, another
//! process group in front of its terminal or another program leading
//! it, or a kimi started or gone anywhere on the machine (the kimi
//! plugin keeps track of every kimi, in a pane or not).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use marspot_proc::ProcTable;

use super::{OBSERVER, Observation, Shared};

/// Walks that found the panes changed (`shape`).
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// How many walks have found the panes changed: a pass compares it with
/// the count it saw last.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

/// A walk found the panes changed: count it and knock the supervisor.
pub(crate) fn changed() {
    CHANGES.fetch_add(1, Ordering::Release);
    crate::pump::knock();
}

/// While on, the observer keeps to its interval whether or not anybody
/// reads; off, it goes back to waiting for a reader.  Does nothing before
/// the observer is started.
pub fn keep_walking(on: bool) {
    if let Some(o) = OBSERVER.get() {
        let mut g = o.shared.state();
        if g.awake != on {
            g.awake = on;
            drop(g);
            o.shared.changed.notify_all();
        }
    }
}

/// What a pass acts on in an observation, as one number.
pub(super) fn shape(obs: &Observation) -> u64 {
    let mut h = DefaultHasher::new();
    for s in &obs.sessions {
        (s.entry.id, s.live, s.shell.map(|id| (id.pid, id.start_us)), s.front_pgid).hash(&mut h);
        if let Some(p) = s.front() {
            (p.row.pid, p.row.start_us, p.name()).hash(&mut h);
        }
    }
    for row in obs.table.rows().iter().filter(|r| crate::plugins::kimi::looks_like_kimi(r)) {
        (row.pid, row.start_us).hash(&mut h);
    }
    h.finish()
}

pub(super) fn run(shared: &Shared, mut build: impl FnMut(&AtomicU64) -> Observation, interval: Duration) {
    let mut seen = shape(&shared.state().latest);
    // the first observation was built just before this thread started
    let mut lead = lead_for(shared.state().latest.at.elapsed(), interval);
    loop {
        {
            let mut g = shared.state();
            loop {
                if g.stop {
                    return;
                }
                if g.wanted {
                    break;
                }
                if !g.read && !g.awake {
                    g = shared.changed.wait(g).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                // start early by about a build, so a reader asking for one no
                // older than the interval finds it published instead of waiting
                let due = g.latest.at + interval.saturating_sub(lead);
                #[cfg(test)]
                if g.scheduled != Some((g.latest.at, due, lead)) {
                    g.scheduled = Some((g.latest.at, due, lead));
                    shared.changed.notify_all();
                }
                let now = Instant::now();
                if now >= due {
                    break;
                }
                g = shared.changed.wait_timeout(g, due - now).unwrap_or_else(PoisonError::into_inner).0;
            }
            g.wanted = false;
            g.read = false;
        }
        let obs = Arc::new(build(&shared.walks));
        lead = lead_for(obs.at.elapsed(), interval);
        let shaped = shape(&obs);
        let mut g = shared.state();
        if g.stop {
            return;
        }
        let old = std::mem::replace(&mut g.latest, obs);
        drop(g);
        shared.changed.notify_all();
        drop(old);
        if std::mem::replace(&mut seen, shaped) != shaped {
            changed();
        }
    }
}

impl super::Observer {
    /// Stop observing and drop the last observation and the caches
    /// behind it.  A reader afterwards gets an empty observation.
    pub(super) fn retire(&self) {
        let empty = Observation::from_parts(Instant::now(), ProcTable::from_rows(Vec::new()), Vec::new(), |_| None);
        let mut g = self.shared.state();
        g.stop = true;
        let old = std::mem::replace(&mut g.latest, Arc::new(empty));
        drop(g);
        self.shared.changed.notify_all();
        drop(old);
    }
}

/// How late the wait for the next build may end: the system coalesces
/// timers, and lets one seconds away fire up to 5 ms late at the default
/// quality of service and 20 ms at utility.
const TIMER_SLACK: Duration = Duration::from_millis(25);

/// How much earlier than its interval the next build starts: twice what
/// the last one took, so a slower one still lands in time, plus how late
/// the timer may wake, and never more than a quarter of the interval.
pub(super) fn lead_for(took: Duration, interval: Duration) -> Duration {
    (took * 2 + TIMER_SLACK).min(interval / 4)
}

/// Marks the observer dead when its thread ends, by return or by
/// unwinding, and wakes everyone waiting on it.
pub(super) struct Obituary<'a>(pub(super) &'a Shared);

impl Drop for Obituary<'_> {
    fn drop(&mut self) {
        let mut g = self.0.state();
        g.dead = true;
        if std::thread::panicking() && !g.stop {
            marspot::lx_error!(
                "shell.observe.died",
                "the observer thread panicked; consumers keep the last observation"
            );
        }
        drop(g);
        self.0.changed.notify_all();
    }
}
