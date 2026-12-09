//! The tally of helpers placed on each account that what the choice
//! reads does not hold yet.

use super::leases::Foreign;
use crate::plugins::allocation::Class;

/// Helpers placed on each account that what the choice reads does not
/// hold yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::plugins) struct Placed {
    /// The stamp of the feed these counts are on top of.
    stamp: i64,
    /// That stamp, or when it was read where it was ahead of that.
    feed_at: i64,
    /// One entry per helper: its account, class, and when it was placed.
    entries: Vec<(u8, Class, i64)>,
    /// Whether a view of the panes has been settled against `entries`.
    viewed: bool,
    /// The helper panes the views settled so far showed: session, the
    /// account it was on, when a view last showed it.
    shown: Vec<(u64, u8, i64)>,
    /// What other processes hold on each account, by class: counted
    /// like the entries, never settled or expired here.
    foreign: Foreign,
    /// The batch commands placed and not known to have ended.  A run
    /// never becomes a pane, so no view settles it: it goes when it says
    /// it ended, else when its entry would expire.
    runs: Vec<Run>,
}

/// A batch command placed on an account.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::plugins) struct Run {
    pub id: u64,
    pub account: u8,
    pub class: Class,
    pub at: i64,
    /// How long it is expected to run, hours.
    pub hours: f64,
}

/// Helpers counted between two feeds at most; past it the oldest goes,
/// the one the next feed is likeliest to count already.
const PLACED_CAP: usize = 256;

/// Helper panes remembered as shown at most; past it the one shown
/// longest ago goes.
const SHOWN_CAP: usize = 256;

/// How long a helper's pane may take to show in a view after it was
/// placed: a container, the agent and its binding all come first.  A
/// pane no view has shown for this long is forgotten.
pub(super) const SHOWN_WITHIN_S: i64 = 15 * 60;

impl Placed {
    /// The feed being read at `now` was written at `at`.  A newer one
    /// already counts what was placed before it, so the tally starts
    /// again; an older one, read earlier and handed over late, says
    /// nothing new.  A stamp ahead of `now` counts as `now`, so the next
    /// feed is newer whatever the clock that wrote it said.  Where the
    /// clock was set back, the mark goes back to just before `now` and
    /// stays there: a feed is read some time after it is written.
    pub(in crate::plugins) fn feed(&mut self, at: i64, now: i64) {
        let written = at.min(now);
        self.feed_at = self.feed_at.min(now - 1);
        if at != self.stamp && written > self.feed_at {
            self.stamp = at;
            self.feed_at = written;
            self.entries.clear();
            self.runs.clear();
        }
    }

    /// A batch command `id` of `class` placed on `account` at `at`,
    /// expected to run `hours`.
    pub(in crate::plugins) fn note_run(&mut self, id: u64, account: u8, class: Class, at: i64, hours: f64) {
        if self.runs.len() >= PLACED_CAP {
            self.runs.remove(0);
        }
        self.runs.push(Run { id, account, class, at, hours });
    }

    /// Batch command `id` ended; whether it was still counted.
    pub(in crate::plugins) fn run_done(&mut self, id: u64) -> bool {
        let before = self.runs.len();
        self.runs.retain(|r| r.id != id);
        self.runs.len() != before
    }

    /// The batch commands still counted.
    pub(in crate::plugins) fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// What the shared directory gets as the app's leases: each entry,
    /// then each run with its length, as account, class, when placed,
    /// hours.
    pub(in crate::plugins) fn leased(&self) -> Vec<(u8, Class, i64, Option<f64>)> {
        let entries = self.entries.iter().map(|(n, c, at)| (*n, *c, *at, None));
        entries.chain(self.runs.iter().map(|r| (r.account, r.class, r.at, Some(r.hours)))).collect()
    }

    /// A helper of `class` placed on `account` at `at`.
    pub(in crate::plugins) fn note(&mut self, account: u8, class: Class, at: i64) {
        if self.entries.len() >= PLACED_CAP {
            self.entries.remove(0);
        }
        self.entries.push((account, class, at));
    }

    /// Helpers and runs placed on `account`, of either class.
    pub(in crate::plugins) fn count(&self, account: u8) -> u32 {
        let foreign: u32 = self.foreign.all.iter().filter(|(n, _, _)| *n == account).map(|f| f.2).sum();
        let runs = self.runs.iter().filter(|r| r.account == account).count() as u32;
        self.entries.iter().filter(|(n, _, _)| *n == account).count() as u32 + runs + foreign
    }

    /// Other processes now hold `foreign`.
    pub(in crate::plugins) fn set_foreign(&mut self, foreign: Foreign) {
        self.foreign = foreign;
    }

    /// What other processes' work of a known length uses in all, weeks,
    /// per account and class.
    pub(in crate::plugins) fn foreign_held(&self) -> &[(u8, Class, f64)] {
        &self.foreign.held
    }

    /// A view of the panes at `now` holds the helper panes `shown`
    /// (session, account, class).  Each one it shows that no view showed
    /// before, or on another account than before, is a helper placed
    /// since: it takes the oldest entry of its account and class, else
    /// of its account, out of the count, since its load is in the view
    /// now.  A pane a view leaves out (its binding is being redone) is
    /// remembered as it was until it has gone unseen too long.
    ///
    /// The first view settled only learns the helper panes it holds:
    /// nothing says which of them the entries made before it are.  Those
    /// entries stay counted until they expire, for at most
    /// `SHOWN_WITHIN_S` on top of their pane's load, which keeps the
    /// next helpers off a full account rather than on it.
    pub(in crate::plugins) fn settle(&mut self, shown: &[(u64, u8, Class)], now: i64) {
        let first = !self.viewed;
        self.viewed = true;
        let mut fresh: Vec<&(u64, u8, Class)> = Vec::new();
        for h in shown {
            match self.shown.iter_mut().find(|e| e.0 == h.0) {
                Some(e) => {
                    if e.1 != h.1 {
                        fresh.push(h);
                        e.1 = h.1;
                    }
                    e.2 = now;
                }
                None => {
                    if !first {
                        fresh.push(h);
                    }
                    self.shown.push((h.0, h.1, now));
                }
            }
        }
        marspot_sort::by_key(&mut fresh, |h| h.0);
        for (_, n, c) in fresh {
            let k = self.entries.iter().position(|e| e.0 == *n && e.1 == *c).or_else(|| self.entries.iter().position(|e| e.0 == *n));
            if let Some(k) = k {
                self.entries.remove(k);
            }
        }
        self.shown.retain(|e| now - e.2 <= SHOWN_WITHIN_S);
        if self.shown.len() > SHOWN_CAP {
            marspot_sort::by_key(&mut self.shown, |e| std::cmp::Reverse(e.2));
            self.shown.truncate(SHOWN_CAP);
        }
        self.expire(now);
    }

    /// Drop the entries no pane has taken this long after they were
    /// placed: helpers that did not start.
    pub(in crate::plugins) fn expire(&mut self, now: i64) {
        self.entries.retain(|e| now - e.2 < SHOWN_WITHIN_S);
        self.runs.retain(|r| now - r.at < SHOWN_WITHIN_S);
    }

    /// The helpers and runs placed, per account and class, the other
    /// processes' leases after the app's own.
    pub(in crate::plugins) fn counts(&self) -> Vec<(u8, Class, u32)> {
        let runs = self.runs.iter().map(|r| (&r.account, &r.class, 1));
        Self::tally(self.entries.iter().map(|(n, c, _)| (n, c, 1)).chain(runs), &self.foreign.all)
    }

    /// [`Placed::counts`] without the runs, the app's or other
    /// processes': what is weighed as panes.
    pub(in crate::plugins) fn helper_counts(&self) -> Vec<(u8, Class, u32)> {
        Self::tally(self.entries.iter().map(|(n, c, _)| (n, c, 1)), &self.foreign.sessions)
    }

    fn tally<'a>(own: impl Iterator<Item = (&'a u8, &'a Class, u32)>, foreign: &'a [(u8, Class, u32)]) -> Vec<(u8, Class, u32)> {
        let mut out: Vec<(u8, Class, u32)> = Vec::new();
        for (n, c, k) in own.chain(foreign.iter().map(|(n, c, k)| (n, c, *k))) {
            match out.iter_mut().find(|(m, d, _)| m == n && d == c) {
                Some((_, _, j)) => *j += k,
                None => out.push((*n, *c, k)),
            }
        }
        out
    }
}
