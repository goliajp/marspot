//! What the executor does with one committed switch: a timed restart.
//!
//! Once the switch's window is open the session is told that it moves
//! in `NOTICE_S`; that long after the notice it is switched, whatever
//! runs in it: a turn, background tasks, helpers.  What they lose is the
//! accepted cost, and the executor logs it.  One thing holds the switch:
//! a person typing in the pane at the deadline.  It then waits until
//! `TYPED_QUIET_S` after the last keystroke, at most `TYPED_MAX_S` past
//! the deadline.  The plan's kinds (clean, short, notice, drain) are
//! the planner's own model of timing and are not read here.  Nothing
//! here executes anything: below step C the answer is written as a
//! `would_notify` or `would_switch` fact.

/// The notice says the switch comes in this many seconds.
pub const NOTICE_S: i64 = 60;
/// A keystroke this recent at the deadline holds the switch, seconds.
pub const TYPED_QUIET_S: i64 = 5;
/// Typing holds the switch at most this long past the deadline, seconds.
pub const TYPED_MAX_S: i64 = 60;

/// One committed switch as the executor watches it.  Only the window
/// and the notice decide; the rest is what the plan said of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Watched {
    pub open_at: i64,
    pub dead_at: i64,
    /// It averts a refusal soon.
    pub exempt: bool,
    pub clean_per_h: f64,
    pub long_background: bool,
    /// The turn in flight a switch now would throw away beyond its
    /// rewrite, and what it gains, weeks.
    pub lost_work: f64,
    pub gain: f64,
    /// When a notice for it went out.
    pub noticed_at: Option<i64>,
}

/// The moment the executor looks: now, and the pane's last keystroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct At {
    pub at: i64,
    pub typed_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Would {
    Wait,
    Notify,
    Switch,
}

impl Would {
    pub fn word(self) -> &'static str {
        match self {
            Would::Wait => "wait",
            Would::Notify => "notify",
            Would::Switch => "switch",
        }
    }

    pub fn of(word: &str) -> Option<Would> {
        [Would::Wait, Would::Notify, Would::Switch].into_iter().find(|w| w.word() == word)
    }
}

pub fn decide(w: &Watched, b: &At) -> Would {
    if b.at < w.open_at {
        return Would::Wait;
    }
    let Some(noticed) = w.noticed_at else { return Would::Notify };
    let due = noticed + NOTICE_S;
    let typing = b.typed_at.is_some_and(|t| b.at - t < TYPED_QUIET_S);
    if b.at < due || typing && b.at < due + TYPED_MAX_S { Would::Wait } else { Would::Switch }
}

#[cfg(test)]
#[path = "exec_boundary.rs"]
pub mod boundary;

/// Deadlines held at most.
pub const DEADLINES_CAP: usize = 128;

/// Each committed switch's deadline as the executor holds it: the
/// earliest any pass gave it since its window opened.  Every pass works
/// the windows out again, and a switch that only saves reserve has its
/// deadline where its remaining gain falls under its cost, which moves
/// on with the clock while the gain holds: a notice timed against it
/// would never go.  A switch no pass hands over any more is forgotten,
/// and so is everything when a pass hands over no plan at all.  A held
/// deadline past by more than the profile's wait while the plan still
/// hands the switch over is stale: the plan's value starts again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deadlines {
    held: Vec<(u64, u8, u8, i64)>,
    next: Vec<(u64, u8, u8, i64)>,
}

impl Deadlines {
    /// `w` for pane `sid`'s switch from `from` to `to`, with its deadline
    /// held, and the held deadline dropped as stale if one was.
    pub fn hold(&mut self, sid: u64, from: u8, to: u8, mut w: Watched, now: i64, wait_s: i64) -> (Watched, Option<i64>) {
        if w.open_at > now {
            return (w, None);
        }
        let mut stale = None;
        if let Some(d) = self.held.iter().find(|h| h.0 == sid && h.1 == from && h.2 == to).map(|h| h.3) {
            if d < now - wait_s && d < w.dead_at {
                stale = Some(d);
            } else {
                w.dead_at = w.dead_at.min(d);
            }
        }
        if self.next.len() < DEADLINES_CAP {
            self.next.push((sid, from, to, w.dead_at));
        }
        (w, stale)
    }

    /// The deadlines held now.
    pub fn held(&self) -> impl Iterator<Item = i64> + '_ {
        self.held.iter().map(|h| h.3)
    }

    /// The pass is over: what it did not hand over is forgotten.
    pub fn passed(&mut self) {
        std::mem::swap(&mut self.held, &mut self.next);
        self.next.clear();
    }
}

#[path = "exec_record.rs"]
mod record;
pub use record::{parse, record, replay, words};

#[cfg(test)]
#[path = "exec_tests.rs"]
mod tests;
