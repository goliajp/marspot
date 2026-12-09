//! The executor's notices as the plan has to know them: until when a
//! told switch's window may not be called missed, and what becomes of
//! a notice read back after a start once the plan is worked out again.

use crate::sched::level2::exec::{NOTICE_S, TYPED_MAX_S, Watched};

use super::planner::Planner;
use super::watch::Watch;

/// A switch told at `at` comes once the notice's minute and the typing
/// grace are over: its window is not missed before then.
pub fn until(at: i64) -> i64 {
    at + NOTICE_S + TYPED_MAX_S
}

/// `(sid, to, until)`: the panes told of a switch (`told`, each with its
/// `until`), and each watched switch whose window opens after `now`: a
/// switch is made a fixed time after its notice, which a window shorter
/// than that would call missed first.  An executor that only rehearses
/// is held the same as one that acts, so what it rehearses is what
/// acting would do.
pub fn holds(told: impl IntoIterator<Item = (u64, u8, i64)>, watch: &[Watch], now: i64) -> Vec<(u64, u8, i64)> {
    let soon = watch.iter().filter(|w| w.w.open_at > now).map(|w| (w.sid, w.to, until(w.w.open_at)));
    told.into_iter().chain(soon).collect()
}

impl Planner {
    /// The standing plan does not call a held switch's window missed
    /// before its moment.
    pub fn hold(&mut self, holds: &[(u64, u8, i64)]) {
        for &(sid, to, until) in holds {
            self.standing.hold_until(sid, to, until);
        }
    }
}

/// What this pass's plan makes of a notice read back after a start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kept {
    /// The plan holds nothing for its pane: the notice keeps its switch,
    /// watched until the notice runs out.
    Alone(Watch),
    /// An open window to the same account carries it.
    Carried,
    /// The plan holds something else for its pane: the switch is off.
    Off,
}

/// The notice of pane `sid`'s switch `from` → `to`, told at `at`, by
/// what `watches` hold for the pane at `now`.
pub fn kept(sid: u64, from: u8, to: u8, at: i64, watches: &[Watch], now: i64) -> Kept {
    let mut planned = watches.iter().filter(|w| w.sid == sid).peekable();
    if planned.peek().is_none() {
        let w = Watched { open_at: at, dead_at: until(at), exempt: false, clean_per_h: 0.0, long_background: false, lost_work: 0.0, gain: 0.0, noticed_at: None };
        Kept::Alone(Watch { sid, from, to, w })
    } else if planned.any(|w| w.to == to && w.w.open_at <= now) {
        Kept::Carried
    } else {
        Kept::Off
    }
}
