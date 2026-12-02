//! Where a refused pane goes, or why it stays.
//!
//! When it waits and how often it moves are `hold_for`'s; the minute
//! between its notice and the move is `refused_timed`'s.
//! Where it goes is the allocation core's: rule (a) for a pane of its
//! own, rule (c) for a helper, with the helpers placed since the feed
//! was written counted where they went, so helpers refused one after
//! another do not all land on the same account.  A pane its account's
//! five-hour window alone shuts out may wait for the renewal instead
//! (`refused_five`).

use super::super::allocation_view::View;
use super::super::*;
use super::super::quota::helper_pick::{Pool, placed};
use crate::plugins::allocation::Class;
use crate::plugins::allocation::replay::Inputs;
use super::refused_timed;
use super::super::fable_need::Judged;

#[path = "refused_five.rs"]
mod refused_five;
pub(in crate::plugins::claudecode) use refused_five::WAITS as FIVE_WAITS;

/// What the sweep read about a refused pane, for the choice.
pub(in super::super) struct Refused<'a> {
    pub sid: u64,
    pub meta: &'a BindMeta,
    pub needs_model: Option<&'a str>,
    pub class: Class,
    pub helper: bool,
    pub result: &'a ScanResult,
}

impl ClaudecodePlugin {
    /// Each pane's Fable refusal noted, and each account's refusal or
    /// lost login logged once.
    pub(in crate::plugins::claudecode) fn note_refusals(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        for (sid, meta) in &result.new_meta {
            self.note_fable_refusal(host, *sid, meta, result);
            let Some(r) = meta.refused_at.as_ref() else { continue };
            if self.refused.note(meta.profile_num, r) {
                let what = if r.logged_out {
                    "could not log in".to_string()
                } else if r.model.is_empty() {
                    "refused every model".to_string()
                } else {
                    format!("refused {}", r.model)
                };
                let event = if r.logged_out { "quota.logged_out" } else { "quota.refused" };
                host.log(LogLevel::Info, event, &format!("P{} {what} at {}", meta.profile_num, r.at));
                quota::helper_pick::leases::refused(*sid, meta.profile_num, what, r.at);
            }
        }
    }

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
        if self.five_waits(&rooms, view, r) {
            return (quota::Move::Hold(refused_five::WAITS), None);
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

    /// Whether pane `r` waits on its account for that account's five-hour
    /// window to renew.  A helper never does: it only moves.
    fn five_waits(&self, rooms: &[(u8, quota::Room)], view: &View, r: &Refused) -> bool {
        if r.helper {
            return false;
        }
        let now = crate::plugins::claudecode::rooms::unix_now();
        let from = r.meta.profile_num;
        let email = |p: u8| r.result.profiles.iter().find(|(n, _)| *n == p).and_then(|(_, e)| e.clone());
        let accounts = r.result.usage.as_ref().map_or(&[][..], |u| &u.accounts[..]);
        let renews_at = seen::resets_for(&[from], accounts, email).first().map_or(0, |(_, x)| x.five_hour);
        let shut = refused_five::Shut { rooms, from, model: r.needs_model, pane: r.meta.refused_at.as_ref().map(|x| x.window), renews_at };
        refused_five::wait_h(&shut, &self.refused, now).is_some_and(|h| refused_five::waits(view, r.sid, r.class, h))
    }

    /// The `quota.moving` line of a refused pane's move from `from` to
    /// `target`, logged with what runs, and the word typed after it; true
    /// when that word answers the Fable it was refused.
    pub(super) fn refused_move_word(&mut self, host: &dyn PluginHost, sid: u64, from: u8, target: u8, result: &ScanResult, judged: &Judged) -> (String, bool) {
        // what runs is only logged, as the cost of the move a minute after its notice
        let tool_executing = matches!(result.new_activity.get(&sid), Some(CcActivity::ToolPending { executing: true }));
        // a process of its own under claude (unknown counts as one) ends with the move
        let work_running = result.new_vetoes.get(&sid).is_none_or(|v| v.0);
        let warned = self.heads_up.get(&sid).is_some_and(|h| h.landed_on(from));
        let fable_word = judged.for_fable.then(|| self.fable_need.word(sid, from, target)).flatten();
        let told_fable = fable_word.is_some();
        // told once per refusal: moved again with nothing new
        // refused, it goes for what the feed reads
        let because = match (judged.for_fable, told_fable) {
            (true, true) => ": it was refused Fable",
            (true, false) => ": the usage feed shows its Fable spent",
            (false, _) => "",
        };
        let turn = !matches!(result.new_activity.get(&sid), Some(CcActivity::AwaitingUser));
        let running = refused_timed::running_word(tool_executing, work_running, turn, result.helpers.has_helpers(sid), sid);
        host.log(LogLevel::Info, "quota.moving", &format!("sid={sid} P{from} → P{target}{because} {running}"));
        // the move ends what runs under claude; the session is
        // told, or it waits on background shells that are gone.
        // A pane moved for the Fable it was refused hears which
        // request to start again, whatever else it was told
        let word = match (fable_word, warned, work_running) {
            (Some(said), _, true) => heads_up::after_ended_work(&said),
            (Some(said), _, false) => said,
            (None, true, _) => heads_up::after_warned_move(work_running),
            (None, false, true) => heads_up::after_ended_work(&resume_word()),
            (None, false, false) => resume_word(),
        };
        (word, told_fable)
    }
}
