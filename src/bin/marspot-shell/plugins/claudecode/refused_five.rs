//! A refused pane its account's five-hour window alone shuts out: it
//! waits there for the renewal when the work it would not do meanwhile
//! is worth less than a switch, by v5's rule for one pane
//! (`v5::waits`), and moves otherwise.  A helper never waits: it only
//! moves, at once, as it does off any refusal (`refused_choice`).  The
//! pane that started it waits on its answer, and an hour of the window
//! held there is an hour that pane waits as well, which the one-pane
//! rule does not weigh.

use marspot_agent::sched::level2::v5;
use marspot_agent::sched::switch_cost;

use super::super::allocation_view::View;
use super::super::quota::{FIVE_HOUR_SPENT, Room, Window};
use super::super::seen::Seen;
use crate::plugins::allocation::Class;
use crate::plugins::allocation::waste::SWITCH_TOKENS;

/// Why such a pane stays.
pub(in crate::plugins::claudecode) const WAITS: &str = "its five-hour window renews first";

const FIVE_S: i64 = 5 * 3600;
/// A week refusal newer than this may still stand.
const WEEK_S: i64 = 7 * 86_400;

/// What may keep a refused pane out of account `from`.
pub(super) struct Shut<'a> {
    pub rooms: &'a [(u8, Room)],
    pub from: u8,
    pub model: Option<&'a str>,
    /// The pane's own last refusal.
    pub pane: Option<Window>,
    /// When the feed says the window renews, unix seconds; 0 when it
    /// gives no end.
    pub renews_at: i64,
}

/// Hours until the window of `s.from` renews, when that window alone
/// keeps the pane out: with the five hours left aside the account
/// would take it, the five hours are the reason, and no refusal of the
/// account's week since a week ago is on record.
pub(super) fn wait_h(s: &Shut, seen: &Seen, now: i64) -> Option<f64> {
    let (_, room) = s.rooms.iter().find(|(p, _)| *p == s.from)?;
    let Room::Known { util_5h, .. } = room else { return None };
    let account = seen.out.get(&(s.from, String::new()));
    if account.is_some_and(|o| o.window == Window::Week && !o.renewed && o.at > now - WEEK_S) {
        return None;
    }
    let full = util_5h.is_some_and(|u| u >= FIVE_HOUR_SPENT);
    // the account with its five hours left aside; a full window explains
    // the feed's `rejected` as well
    let mut rest = room.clone();
    if let Room::Known { util_5h, status, .. } = &mut rest {
        *util_5h = None;
        if full && status == "rejected" {
            *status = "allowed".into();
        }
    }
    if rest.refused_for(s.model) {
        return None;
    }
    let refused_5h = account.filter(|o| o.window == Window::FiveHour && !o.renewed);
    let why = full || refused_5h.is_some() || s.pane == Some(Window::FiveHour);
    if !why {
        return None;
    }
    let ends = if s.renews_at > now { s.renews_at } else { refused_5h.map(|o| o.at + FIVE_S)? };
    // a window never runs longer than five hours: a later end read is wrong
    let ends = ends.min(now + FIVE_S);
    (ends > now).then(|| (ends - now) as f64 / 3600.0)
}

/// Whether pane `sid` of `class` waits `wait_h` hours rather than
/// moving: its rate as the view reads it, the switch at the typical
/// rewrite for the context its last reply read.  The view gives every
/// pane it plans a rate (its class's default when none was measured);
/// a pane it does not hold has no rate to weigh the wait by and moves,
/// as every refused pane did before the wait existed.
pub(super) fn waits(view: &View, sid: u64, class: Class, wait_h: f64) -> bool {
    let Some(rate) = view.panes.iter().find(|p| p.0 == sid).map(|p| p.3) else { return false };
    let ctx = view.tokens.get(&sid).copied().unwrap_or(SWITCH_TOKENS as u64);
    v5::waits(rate, wait_h, v5::switch(switch_cost::weeks(None, class, ctx), rate))
}

#[cfg(test)]
#[path = "refused_five_tests.rs"]
mod tests;
