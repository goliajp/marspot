//! One shadow-affecting change at a time: a new pane, or a pane taken
//! out of its window into the shadows.  Each is checked against the
//! shadow tree and the count limits, asked of the core and answered;
//! two of them checked side by side could each pass and together make
//! two panes each other's parent, or go past a limit.  Nothing else
//! (input, reads, waits) passes through here.
//!
//! The checks read the observer's view, which can be up to two seconds
//! older than a change just made.  So every change that went through
//! the gate is kept here for a while and laid over any view taken
//! before it.  A new pane the core did not answer for is kept too,
//! under a session id no session can have, so the counts stay on the
//! safe side until it expires.  A pane closed is kept too, outside
//! the gate (a close cannot raise a count), and laid over every view,
//! so it stops counting the moment the core answers.  It stays kept,
//! with no time limit, until 64 newer closes push it out: a session id
//! is never handed out again, so a closed one cannot be live in any
//! later view, and marking it not live there is never wrong.
//!
//! One window is left open: a move answered `unknown` after 5 s is
//! kept, but a core stuck longer than that can still carry the move
//! out later, after a newer view has made the kept change count for
//! nothing; the moved pane then sits in the shadows unchecked.  A new
//! pane the core creates only after its answer timed out is likewise
//! left uncounted once a newer view replaces the placeholder.

use marspot_term::id_hash::IdMap;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use marspot_peer::control::{ErrorCode, Reject};

use crate::observe::Observation;

/// How long a request waits for the one ahead of it; the holder's own
/// wait for the core is bounded (10 s for a new pane, 5 s for a move).
pub(super) const GATE_WITHIN: Duration = Duration::from_secs(12);
/// A change kept this long is in every view in use: a view is at most
/// two seconds old when a request starts, and the request waits at
/// most `GATE_WITHIN` here.
const KEEP_FOR: Duration = Duration::from_secs(30);
/// Full of changes still in use, the gate lets nothing through until
/// the oldest expires: dropping it could undercount a view in use.
const KEEP_CAP: usize = 64;
/// Session ids from here up stand for new panes the core did not
/// answer for; real ids count up from 1.
const UNANSWERED_SIDS: u64 = 1 << 63;

#[derive(Clone, Copy)]
struct Change {
    at: Instant,
    sid: u64,
    /// The session's shadow parent after the change (0: in a window).
    parent: u64,
}

#[derive(Default)]
struct State {
    busy: bool,
    changes: VecDeque<Change>,
    unanswered: u64,
    /// The last `KEEP_CAP` panes the core closed.  Full, the oldest is
    /// dropped: a pane forgotten here only counts until a newer view.
    closed: VecDeque<u64>,
}

#[derive(Default)]
pub(super) struct Gate {
    state: Mutex<State>,
    freed: Condvar,
}

/// Held while one change is checked, asked for and recorded.
pub(super) struct Held<'g> {
    gate: &'g Gate,
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Wait up to `within` for the change ahead to finish.
    pub(super) fn enter(&self, within: Duration) -> Result<Held<'_>, Reject> {
        let g = self.lock();
        let (mut g, waited) = self.freed.wait_timeout_while(g, within, |s| s.busy).unwrap_or_else(|p| p.into_inner());
        if waited.timed_out() && g.busy {
            return Err(Reject::new(ErrorCode::LimitRate, "another new pane or move into the shadows is still being made; try again")
                .retry_after(1_000));
        }
        let now = Instant::now();
        while g.changes.front().is_some_and(|c| now.saturating_duration_since(c.at) > KEEP_FOR) {
            g.changes.pop_front();
        }
        if let Some(oldest) = g.changes.front().filter(|_| g.changes.len() >= KEEP_CAP) {
            let left = KEEP_FOR.saturating_sub(now.saturating_duration_since(oldest.at));
            drop(g);
            self.freed.notify_one();
            return Err(Reject::new(ErrorCode::LimitRate, "too many new panes and moves into the shadows lately; try again")
                .retry_after(left.as_millis().max(1) as u64));
        }
        g.busy = true;
        Ok(Held { gate: self })
    }

    /// The core closed pane `sid`: no view counts it from now on.
    pub(super) fn closed(&self, sid: u64) {
        let mut g = self.lock();
        if g.closed.len() >= KEEP_CAP {
            g.closed.pop_front();
        }
        g.closed.push_back(sid);
    }
}

impl Held<'_> {
    /// `obs` with every change made after it was taken laid over it.
    /// A change stamped with the view's own instant is laid over too:
    /// the clock is coarse enough that the two often read the same
    /// tick, and the view's registry read may then have missed it.
    pub(super) fn tree(&self, obs: &Observation) -> Tree {
        let mut panes: IdMap<u64, (u64, bool)> = obs.sessions.iter().map(|s| (s.entry.id, (s.entry.shadow_of, s.live))).collect();
        let g = self.gate.lock();
        for c in g.changes.iter().filter(|c| c.at >= obs.at) {
            panes.insert(c.sid, (c.parent, true));
        }
        // a closed session never comes back, so a view taken after the
        // close that still lists it (the session not yet gone) is wrong too
        for sid in &g.closed {
            if let Some(p) = panes.get_mut(sid) {
                p.1 = false;
            }
        }
        Tree { panes }
    }

    /// Session `sid` now has `parent` (0: a pane in a window), or may
    /// have: a request with no answer is counted as done.
    /// `enter` left room for this one.
    pub(super) fn record(&self, sid: u64, parent: u64) {
        self.gate.lock().changes.push_back(Change { at: Instant::now(), sid, parent });
    }

    /// A new pane under `parent` (0: in a window) the core did not
    /// answer for: it may exist.
    pub(super) fn record_unanswered(&self, parent: u64) {
        let mut g = self.gate.lock();
        let sid = UNANSWERED_SIDS | g.unanswered;
        g.unanswered = (g.unanswered + 1) % UNANSWERED_SIDS;
        g.changes.push_back(Change { at: Instant::now(), sid, parent });
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.gate.lock().busy = false;
        self.gate.freed.notify_one();
    }
}

/// The sessions as the checks see them: `sid → (shadow parent, live)`.
pub(super) struct Tree {
    panes: IdMap<u64, (u64, bool)>,
}

impl Tree {
    pub(super) fn parent_of(&self, sid: u64) -> u64 {
        self.panes.get(&sid).map_or(0, |p| p.0)
    }

    pub(super) fn live(&self) -> usize {
        self.panes.values().filter(|p| p.1).count()
    }

    /// A live pane names `sid` its parent.
    pub(super) fn has_children(&self, sid: u64) -> bool {
        self.panes.iter().any(|(s, p)| p.1 && p.0 == sid && *s != sid)
    }

    pub(super) fn shadows(&self) -> Vec<u64> {
        self.panes.iter().filter(|(_, p)| p.1 && p.0 != 0).map(|(sid, _)| *sid).collect()
    }
}

#[cfg(test)]
#[path = "shadow_gate_tests.rs"]
mod tests;
