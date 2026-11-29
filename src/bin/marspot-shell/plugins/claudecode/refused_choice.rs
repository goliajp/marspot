//! Where a refused pane goes, or why it stays.
//!
//! When it waits and how often it moves are `hold_for`'s; the minute
//! between its notice and the move is `refused_timed`'s.
//! Where it goes is the allocation core's: rule (a) for a pane of its
//! own, rule (c) for a helper, with the helpers placed since the feed
//! was written counted where they went, so helpers refused one after
//! another do not all land on the same account.

use super::super::allocation_view::View;
use super::super::*;
use super::super::quota::helper_pick::{Pool, placed};
use crate::plugins::allocation::Class;
use crate::plugins::allocation::replay::Inputs;

/// What the sweep read about a refused pane, for the choice.
pub(in super::super) struct Refused<'a> {
    pub sid: u64,
    pub meta: &'a BindMeta,
    pub needs_model: Option<&'a str>,
    pub class: Class,
    pub helper: bool,
}

impl ClaudecodePlugin {
    /// The move for a refused pane, with the core's inputs when the core
    /// chose it.
    pub(super) fn refused_choice(&self, plan: &leave_early::Plan, view: &View, r: &Refused) -> (quota::Move, Option<Inputs>) {
        let (sid, from) = (r.sid, r.meta.profile_num);
        let rooms = plan.rooms().to_vec();
        let tally = self.stranded.get(&sid);
        let situation = quota::Situation {
            rooms: &rooms,
            current: from,
            needs_model: r.needs_model,
            moves_this_episode: tally.map_or(0, |s| s.moves),
            last_target: tally.and_then(|s| s.last_target),
            since_last_move: self.moved_at.get(&sid).map(|at| at.elapsed()),
        };
        if let Some(h) = quota::hold_for(&situation) {
            return (h, None);
        }
        // the target the session was told of stays while it has room: a
        // choice made again within the minute would tell it twice, and a
        // helper's would count it twice in the helpers' tally
        let told = tally.and_then(|s| s.told).map(|(t, _)| t);
        if let Some(t) = told.filter(|t| rooms.iter().any(|(p, room)| p == t && !room.refused_for(r.needs_model))) {
            return (quota::Move::To(t), None);
        }
        if !r.helper {
            let today = view.must_move(&rooms, sid, from, r.class);
            let to = if let quota::Move::To(t) = today.0 { Some(t) } else { None };
            return match view.routed(&rooms, "refused", sid, from, r.class, r.needs_model, to) {
                Some(m) => (m, None),
                None => today,
            };
        }
        placed(Pool::Claude, |p| {
            let now = crate::plugins::claudecode::rooms::unix_now();
            p.settle(&view.helpers(), now);
            let chosen = view.helper_must_move(&rooms, sid, from, r.class, p);
            if let quota::Move::To(to) = chosen.0 {
                p.note(to, r.class, now);
            }
            chosen
        })
    }
}
