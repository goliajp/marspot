//! Where a refused pane goes when no account carries it for
//! `MUST_LAST_H`: an account the feed gives no reading of for it, and
//! when its own account is shut for longer than that, the account it
//! lasts longest on.

use super::super::fable_need::FABLE;
use super::super::quota::Room;
use super::View;
use crate::plugins::allocation::choose::MUST_LAST_H;
use crate::plugins::allocation::replay::Inputs;
use crate::plugins::allocation::waste;
use crate::plugins::allocation::{Class, EPS, Quant};
use marspot_agent::sched::level2::value::DWELL_H;

impl View {
    /// Where a pane goes that no account carries for `MUST_LAST_H` while
    /// its own account `from` turns it away for longer than that: among the
    /// accounts that take it now and whose readings do not show them
    /// spent for it (an account at its last feed percent would turn it
    /// away again within minutes), fresh readings first, the one it lasts
    /// longest on with the panes there and sent there this pass, until
    /// `from` takes it again (by `from`'s readings: the pane's refusal or
    /// the main thread's overlay says that it is shut, not until when); of
    /// two lasting that long, the one with more room for it.  A
    /// restricted pane goes only where its window is left:
    /// it resumes on its own model, which an account with the window spent
    /// refuses at its first request.  `None` while `from` takes it again
    /// within `MUST_LAST_H`, or no account serves it at all.
    pub(super) fn outlasting(&self, i: &Inputs, from: u8) -> Option<u8> {
        let m = i.mover;
        let shut = Some(self.accounts.iter().find(|q| q.id == from)?.back_in_h(m.class, i.kappa)).filter(|h| *h > MUST_LAST_H)?;
        let room = |q: &Quant| if m.class == Class::Restricted { q.phi() } else { q.r };
        i.accounts
            .iter()
            .zip(&i.loads)
            .filter(|(q, _)| q.id != from && q.accepts(m.class) && !q.at_last(m.class, i.kappa))
            .map(|(q, l)| (q, waste::forecast(q, l, Some((m, shut)), i.kappa, shut).out(m.class).map_or(shut, |h| h.min(shut))))
            .filter(|(_, h)| *h > EPS)
            .min_by(|(a, ha), (b, hb)| a.stale.cmp(&b.stale).then(hb.total_cmp(ha)).then(room(b).total_cmp(&room(a))).then(a.id.cmp(&b.id)))
            .map(|(q, _)| q.id)
    }

    /// Pane `sid` changed account less than `DWELL_H` before `now`: by
    /// the view's record of its last change (read back from the events,
    /// written when a scan finds it bound elsewhere), or at `moved_at`, a
    /// move this run made.  The spread does not move it again meanwhile.
    pub(in crate::plugins::claudecode) fn dwelling(&self, sid: u64, moved_at: Option<i64>, now: i64) -> bool {
        self.left.get(&sid).map(|l| l.1).into_iter().chain(moved_at).max().is_some_and(|at| ((now - at) as f64) < DWELL_H * 3600.0)
    }
}

/// An account the feed covers but gives no reading of what bounds a
/// pane of `class` (its week, or for a Fable pane its Fable cap), and
/// that has not refused it: the core cannot weigh it, so it ranks after
/// every account it can, ahead of staying on one that is out.
pub(super) fn unread_last(rooms: &[(u8, Room)], from: u8, class: Class) -> Option<u8> {
    let model = (class == Class::Restricted).then_some(FABLE);
    let unread: Vec<(u8, Room)> = rooms.iter().filter(|(p, r)| *p != from && *r != Room::Unknown && !r.known_for(model) && !r.refused_for(model)).cloned().collect();
    super::super::quota::best_profile(&unread, from, model)
}

#[cfg(test)]
#[path = "allocation_view_strand_tests.rs"]
mod tests;
