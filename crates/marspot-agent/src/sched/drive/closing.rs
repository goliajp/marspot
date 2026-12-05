//! An account whose five-hour window fills within minutes at the speed
//! it is used.
//!
//! Every pane on it is refused when the window fills and is moved then,
//! working or not, its turn cut off by the refusal; the window stays shut
//! for the hours left of it while the week still has room.  Moving those
//! panes in the last minutes before that costs nothing the refusal would
//! not: the same restart, a few minutes earlier, and no refused turn.  So
//! a leave from such an account is not held by the pane working, its
//! background work, its own timer or its helpers, and nobody stays to use
//! the rest: what the five hours leave comes back when they renew.  The
//! person in the pane and a move already on its way still hold it.
//!
//! This is the five-hour window only: a week that fills is gone until it
//! renews, days off, and whether a turn could still finish there is the
//! week's own question.

use super::burn::Outlook;
use super::gate::{Pane, Veto};
use crate::quota::room::{FIVE_HOUR_SPENT, Room};

/// The five hours fill within this many hours at their speed: the
/// readings come every five minutes in whole percent, so the forecast
/// has a reading or two to go on before the window is shut.
pub const CLOSING_H: f64 = 0.25;

/// Hours until the account's five-hour window fills at its own speed,
/// `None` while it has none, its speed is not known, or it renews first.
pub fn five_hours_left(o: &Outlook) -> Option<f64> {
    let Room::Known { util_5h: Some(u), .. } = o.room else { return None };
    let speed = o.speeds.per_hour(&o.account.email, "5h")?;
    if speed <= 0.0 {
        return None;
    }
    let h = (FIVE_HOUR_SPENT - u).max(0.0) / speed;
    let renews_first = o.account.reset_5h.is_some_and(|r| r > o.now && ((r - o.now) as f64 / 3600.0) < h);
    (!renews_first).then_some(h)
}

/// The account's five hours fill within `CLOSING_H`.
pub fn closing(o: &Outlook) -> bool {
    five_hours_left(o).is_some_and(|h| h < CLOSING_H)
}

/// What holds a leave from a closing account: only a move already on
/// its way, and the person in the pane, who may be typing.
pub fn not_now(p: &Pane) -> Option<Veto> {
    [(p.move_in_flight, Veto::MoveOnItsWay), (p.user_here, Veto::UserHere)].into_iter().find_map(|(on, v)| on.then_some(v))
}

#[cfg(test)]
#[path = "closing_tests.rs"]
mod tests;
