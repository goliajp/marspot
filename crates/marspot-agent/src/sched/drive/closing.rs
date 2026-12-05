//! An account whose five-hour window fills before the next reading can
//! say so, at the speed it is used.
//!
//! Every pane on it is refused when the window fills, its turn cut off
//! by the refusal; it then waits out the hours the window stays shut or
//! moves, whichever the refusal path finds cheaper (`v5::waits`).  A
//! pane moved before that pays the same move without the refused turn's
//! stall.  So a pane leaves early only where staying costs more than the
//! move: the stall and the shut hours at its speed against the rewrite
//! of its context and the notice's minute (`worth`).  A window that
//! renews a minute after it fills keeps its panes; one that stays shut
//! for hours sends them all.
//!
//! Such a leave is not held by the pane working, its background work,
//! its own timer, its helpers, its settling minute or the half hour
//! between ordinary moves: the refusal would move it regardless of all
//! of them.  The person in the pane, a move already on its way, the
//! machine's load and another such move this pass still hold it.
//!
//! This is the five-hour window only: a week that fills is gone until it
//! renews, days off, and whether a turn could still finish there is the
//! week's own question.

use super::burn::{MIN_SPAN_S, Outlook};
use super::gate::{LANDING, Pane, Veto};
use crate::quota::room::{FIVE_HOUR_SPENT, Room};
use crate::sched::level2::objective::REFUSAL_STALL_S;
use crate::sched::level2::v5;

/// The usage feed reads every account this often, seconds.
pub const READ_EVERY_S: i64 = 300;
/// Readings are whole percent.
const STEP: f64 = 0.01;
/// A five-hour window never runs longer.
const FIVE_S: i64 = 5 * 3600;

/// When an account's five hours fill and how long they stay shut then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shut {
    /// Hours from the last reading until they fill, at their speed.
    pub fills_in_h: f64,
    /// Hours from then until they renew; `None` when no renewal is read.
    pub shut_h: Option<f64>,
    /// Their speed, share of the window an hour.
    pub speed: f64,
}

/// The account's five hours filling before they renew, `None` while it
/// has none, their speed is not known, or they renew first.
pub fn shut(o: &Outlook) -> Option<Shut> {
    let Room::Known { util_5h: Some(u), .. } = o.room else { return None };
    let speed = o.speeds.per_hour(&o.account.email, "5h")?;
    if speed <= 0.0 {
        return None;
    }
    let fills_in_h = (FIVE_HOUR_SPENT - u).max(0.0) / speed;
    // a window never runs longer than five hours: a later end read is wrong
    let renews_h = o.account.reset_5h.filter(|r| *r > o.now).map(|r| (r.min(o.now + FIVE_S) - o.now) as f64 / 3600.0);
    if renews_h.is_some_and(|r| r < fills_in_h) {
        return None;
    }
    Some(Shut { fills_in_h, shut_h: renews_h.map(|r| r - fills_in_h), speed })
}

/// How soon a fill has to be acted on now, hours, for five hours used at
/// `speed` with `left` of them left.  The next reading may be a feed pass
/// away and a move takes `LANDING` to land; the fill itself is uncertain
/// by a whole-percent step of the last reading, and by a step at each end
/// of the shortest span a speed is measured over.  At 0.32 an hour with
/// 0.04 left: 300 s + 120 s + 112 s + 56 s, about ten minutes.
pub fn lead_h(speed: f64, left: f64) -> f64 {
    let wait = (READ_EVERY_S as f64 + LANDING.as_secs_f64()) / 3600.0;
    let speed_err = 2.0 * STEP * 3600.0 / MIN_SPAN_S as f64;
    wait + STEP / speed + left.max(0.0) * speed_err / (speed * speed)
}

/// The account's five hours fill within `lead_h` and before they renew.
pub fn closing(o: &Outlook) -> Option<Shut> {
    shut(o).filter(|s| s.fills_in_h < lead_h(s.speed, s.fills_in_h * s.speed))
}

/// Whether a pane working at `rate` (weeks an hour) leaves before the
/// window shuts for `shut_h` rather than meet the refusal, its move
/// rewriting `rewrite` weeks: staying costs the refused turn's stall and
/// then the shut hours or the same move, whichever is less; leaving
/// costs the move.  With no renewal read the window is taken to stay
/// shut long enough to move.
pub fn worth(shut_h: Option<f64>, rate: f64, rewrite: f64) -> bool {
    let Some(h) = shut_h else { return true };
    rate * (h + REFUSAL_STALL_S / 3600.0) > v5::switch(rewrite, rate)
}

/// What holds a leave from a closing account: a move already on its way,
/// the person in the pane, who may be typing, the machine above `busy`
/// (several restarts at once on a saturated machine stall), and another
/// such move this pass, so an account's panes go one a pass.
pub fn not_now(p: &Pane, busy: f64, another_moved: bool) -> Option<Veto> {
    [
        (p.move_in_flight, Veto::MoveOnItsWay),
        (p.user_here, Veto::UserHere),
        (p.host_load.is_some_and(|l| l > busy), Veto::Overloaded),
        (another_moved, Veto::AnotherMoved),
    ]
    .into_iter()
    .find_map(|(on, v)| on.then_some(v))
}

#[cfg(test)]
#[path = "closing_tests.rs"]
mod tests;
