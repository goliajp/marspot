//! Moving panes between accounts without being asked: off an account that
//! has stopped answering, and, when resting, onto the quota lapsing first.

use super::*;
use super::fable_need::Judged;
use super::countdown_glue::Gate;
use marspot_agent::sched::level2::exec::NOTICE_S;
use marspot_agent::switch::rules::{Leave, Row};

/// The countdown's seconds, on the notice's clock.
const COUNT_S: i64 = super::countdown::SECS as i64;

#[path = "refused_choice.rs"]
pub(super) mod refused_choice;
#[path = "refused_timed.rs"]
pub(super) mod refused_timed;
#[path = "switching_persist.rs"]
mod persist;
#[path = "room_spread.rs"]
mod room_spread;

impl ClaudecodePlugin {
    /// Every pane sitting on an account that cannot answer moves to
    /// one that can.
    ///
    /// Driven by what the accounts say about themselves, not by
    /// reading the screen or the transcript for the words a refusal
    /// happens to print.  Those words move, they arrive as an agent's
    /// failure as readily as a turn's, and the record carrying them is
    /// pushed out of any window worth reading — one session's sat
    /// 125 KiB deep in a 755 MB file while the CLI wrote menus after
    /// it.  The account's own status has none of those problems: it is
    /// one field, it is true for every pane on that account at once,
    /// and it is already on this machine.
    pub(super) fn sweep_unusable_profiles(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        // who started what is known before any move of this scan is judged
        self.note_hand_starts(host, result);
        self.take_model_picks(host);
        self.countdown_inbox(host);
        if result.new_meta.is_empty() {
            // the last claude gone still ends the logins said for it
            self.settle_logins(host, result);
            return;
        }
        if std::env::var_os("HOME").is_none() {
            return;
        }
        self.day_left = result.day_left;
        let Some(usage) = result.usage.as_ref() else {
            // no feed is no answer, not "all clear": nothing moves on it
            return;
        };
        // read by the worker, so this sweep touches no profile on disk
        let profiles: Vec<u8> = result.profiles.iter().map(|(n, _)| *n).collect();
        let email = |p: u8| result.profiles.iter().find(|(n, _)| *n == p).and_then(|(_, e)| e.clone());
        let mut rooms = quota::rooms_for(&profiles, &usage.accounts, email, rooms::unix_now());
        self.note_refusals(host, result);
        let resets = seen::resets_for(&profiles, &usage.accounts, email);
        self.refused.mark(&mut rooms, &resets, rooms::unix_now());
        self.persist_refused(host);
        // Whether a profile is out is a question about a pane, not
        // about a profile: a pane pinned to a model can be shut out of
        // an account whose week is fine, and a pane that has just been
        // refused knows something the feed has not collected yet.
        // A pane moved there or started there is judged by one rule:
        // what it is running against what its profile has left for that
        // model.  A pane a person placed by hand stays where it is until
        // its own model is refused or that account's week renews
        // (`left_where_picked`, `picks_by_week`); so does a claude a
        // person started in the pane (`switch_rules`).
        // A pane refused Fable is judged as a Fable pane.
        let judged = |sid: u64, marked: bool| {
            let model = result.new_models.get(&sid).map(String::as_str);
            if marked && !quota::needs_fable(model) { Some(fable_need::FABLE) } else { model }
        };
        // Judged as Fable, its background agents' refusal of Fable
        // under this claude is its own: the account may read Unknown,
        // and then only a refusal says it is out.
        let out_for = |sid: u64, meta: &BindMeta, model: Option<&str>| allocation_inputs::out_of(&rooms, meta, model, result.agent_refused.get(&sid));
        // Forget what was tried for a pane that is out of trouble —
        // but not for one that is merely between bindings.  A cycle
        // kills the CLI and the scan cannot bind the pane again until
        // the new process exists, so for a tick or two `new_meta` has
        // nothing to say about it.  Dropping the tally there loses the
        // fact that a move is already on its way, and the next pass
        // starts a second one on top of the first (seen on pane 442,
        // 2026-09-29: three cycles in 40 seconds).
        let now = rooms::unix_now();
        self.picks.pass(&result.sessions_seen, self.fable_need.since_by_pane().map(|(sid, _)| sid), now);
        let picks = &self.picks;
        self.fable_need.retain(|sid| !picks.closed(sid, now), now);
        let week_of = |p: u8| {
            let a = email(p).and_then(|mail| usage.accounts.iter().find(|a| a.email == mail))?;
            Some(manual_pick::Reading { ends: a.reset_7d, used: a.util_7d, at: a.seen_7d() })
        };
        self.picks_by_week(host, result, week_of, now);
        let marks = &self.fable_need;
        self.stranded.retain(|sid, t| {
            let Some(m) = result.new_meta.get(sid) else { return result.sessions_seen.contains(sid) };
            result.sessions_seen.contains(sid) && (out_for(*sid, m, judged(*sid, marks.marked(*sid))) || refused_timed::released(host, t, *sid, m))
        });
        let mut view = self.view_for(result);
        // a move told on an earlier pass holds room on its target from the
        // pass's first choice, not only from its own turn in the order
        for (sid, t) in &self.stranded {
            if let Some((to, _)) = t.told
                && !result.helpers.is_helper(*sid)
            {
                view.placed(*sid, to);
            }
        }
        let mut plan = self.plan_pass(result, &rooms, usage, &view.tokens, judged, out_for);
        self.say_short(host, &plan);
        result.publish_resting();
        self.forget_unseen(host, result);
        let (mode, mut rebalanced_this_pass) = (marspot::settings::get().cc_rebalance, false);
        // each move loads its target for the next: ordinary panes first, helpers fit around them
        let mut spread = Vec::new();
        // moves onto lapsing week that end a pane's work, held until the
        // panes at a turn boundary have had their pass
        let mut interrupting = Vec::new();
        let mut sids: Vec<(bool, u64)> = result.ordinary().map(|(&sid, _)| (result.helpers.is_helper(sid), sid)).collect();
        marspot_sort::all(&mut sids);
        for (_, sid) in sids {
            let Some(meta) = result.new_meta.get(&sid).cloned() else { continue };
            // Started with no config dir, it is on the CLI's default login,
            // no numbered profile's: nothing to compare, nowhere to resume it.
            if meta.config_dir.is_none() {
                continue;
            }
            // What the pane is running comes first. A pane whose model
            // and effort cannot both be confirmed takes no part: it is
            // not judged and not moved, and nothing about it is assumed.
            let model = result.new_models.get(&sid).cloned();
            let choice = result.choices.get(&sid).cloned().unwrap_or_default();
            if !self.takes_part(host, sid, &meta, model.as_deref(), &choice) {
                continue;
            }
            let mut person = self.person_of(host, sid, &meta, model.as_deref(), result);
            let in_flight = self.rebalance_in_flight(sid, meta.profile_num);
            let marked = self.fable_need.marked(sid);
            let as_judged = judged(sid, marked);
            // out only for want of the Fable it was refused: the move
            // answers that refusal, and the session hears about it
            let for_fable = as_judged != model.as_deref() && !out_for(sid, &meta, model.as_deref());
            if !out_for(sid, &meta, as_judged) {
                if self.held(host, sid, meta.profile_num, &[Row::A4, Row::A5, Row::A6, Row::A7], &person, false) {
                    continue;
                }
                let part = plan.part(sid);
                self.heads_up_if_due(host, sid, &rooms, &meta, result, as_judged, part);
                if self.follow_plan(host, &mut view, &mut plan, result, sid, &meta, as_judged, &choice, in_flight, mode) {
                    rebalanced_this_pass = true;
                    continue;
                }
                if part.short {
                    rebalanced_this_pass |= !part.stays && self.leave_short(host, sid, &meta, result, as_judged, &choice, in_flight, rebalanced_this_pass, &mut plan, &mut view);
                    continue;
                }
                if mode != marspot::settings::Rebalance::Off {
                    let p = alloc_moves::Resting { sid, meta: &meta, model: as_judged, choice: &choice, in_flight, mode, already_moved_one: rebalanced_this_pass, may_interrupt: false };
                    match self.follow_core(host, &mut view, &mut plan, result, p) {
                        alloc_moves::Followed::Moved => rebalanced_this_pass = true,
                        alloc_moves::Followed::Interrupts { working } => interrupting.push((working, sid, meta.clone(), as_judged.map(str::to_string), choice.clone(), in_flight)),
                        alloc_moves::Followed::Stayed if !in_flight && !result.helpers.is_helper(sid) => {
                            spread.push(room_spread::Candidate { sid, meta: meta.clone(), model: as_judged.map(str::to_string), choice: choice.clone() });
                        }
                        alloc_moves::Followed::Stayed => {}
                    }
                }
                continue;
            }
            if self.refused_held(host, sid, &meta, result, &mut person) {
                continue;
            }
            if in_flight {
                // a move of its own is on its way; it lands, or the
                // next pass after `LANDING` judges it again
                continue;
            }
            let first_time = !self.stranded.contains_key(&sid);
            self.stranded.entry(sid).or_default();
            // a pane out only of Fable gets its one line from the move
            if first_time && !for_fable {
                host.log(
                    LogLevel::Info,
                    "quota.stranded",
                    &format!("sid={sid} is on P{}, which is out", meta.profile_num),
                );
            }
            let model = as_judged.map(str::to_string);
            self.move_off_refused(host, sid, &mut plan, &mut view, meta, result, choice, Judged { model, for_fable });
        }
        // background work before a turn, each in the pass's order
        interrupting.sort_by_key(|x| x.0);
        for (_, sid, meta, model, choice, in_flight) in interrupting {
            if rebalanced_this_pass {
                break;
            }
            let p = alloc_moves::Resting { sid, meta: &meta, model: model.as_deref(), choice: &choice, in_flight, mode, already_moved_one: false, may_interrupt: true };
            rebalanced_this_pass = self.follow_core(host, &mut view, &mut plan, result, p) == alloc_moves::Followed::Moved;
        }
        self.spread_rooms(host, result, &mut plan, &mut view, mode, spread);
        self.close_unasked_gates(host);
        allocation_exec::refusing(self.stranded.iter().filter(|(_, t)| t.told.is_some()).map(|(sid, _)| *sid));
        self.countdown_pass_end(host, result);
        // a pane a cancel holds is left alone by the planner as a placed one is
        let now = rooms::unix_now();
        allocation_exec::picked(self.picks.sids().chain(self.rules.counts.held_sids(now)));
        self.persist_heads_up(host);
        self.persist_picks(host);
        self.persist_fable_need(host);
    }

    /// Whether pane `sid` takes part in switching: only one whose model
    /// and effort are both confirmed is judged, and nothing about the
    /// rest is assumed.  Said when that changes.
    fn takes_part(&mut self, host: &dyn PluginHost, sid: u64, meta: &BindMeta, model: Option<&str>, choice: &CliChoice) -> bool {
        if let Err(why) = confirm_choice(model, choice) {
            if self.unjudged.insert(sid) {
                let line = format!("sid={sid} on P{} takes no part in switching: {why} (scan={model:?} hook={:?}/{:?})", meta.profile_num, choice.model, choice.effort);
                host.log(LogLevel::Info, "quota.unjudged", &line);
            }
            return false;
        }
        if self.unjudged.remove(&sid) {
            let line = format!("sid={sid} on P{} takes part in switching: {model:?} {:?}/{:?}", meta.profile_num, choice.model, choice.effort);
            host.log(LogLevel::Info, "quota.judged", &line);
        }
        true
    }

    /// Move one pane off an account that has stopped answering.
    fn move_off_refused(
        &mut self,
        host: &dyn PluginHost,
        sid: u64,
        plan: &mut leave_early::Plan,
        view: &mut allocation_view::View,
        meta: BindMeta,
        result: &ScanResult,
        // the model and effort the sweep confirmed for this pane
        choice: CliChoice,
        judged: Judged,
    ) {
        let needs_model = judged.room_model(plan.rooms(), meta.profile_num, result.new_models.get(&sid));
        let helper = result.helpers.is_helper(sid);
        let class = allocation_view::class_of_judged(needs_model.as_deref());
        let from = meta.profile_num;
        let r = refused_choice::Refused { sid, meta: &meta, needs_model: needs_model.as_deref(), class, helper, result };
        let (decision, inputs) = self.refused_choice(plan, view, &r);
        let gone = |to: u8| plan.rooms().iter().find(|(n, _)| *n == to).is_none_or(|(_, room)| room.refused_for(needs_model.as_deref()));
        // a helper in its shadow pane is moved without a countdown: nobody watches it
        let row = super::switch_rules::refused_row(sid, &meta, result);
        let counts = row != Row::A8;
        if counts && self.countdown_blocked(host, sid, row) {
            refused_timed::held(host, self.stranded.entry(sid).or_default(), sid, &meta, "cancelled");
            return;
        }
        let tally = self.stranded.entry(sid).or_default();
        let target = match refused_timed::steer(host, tally, sid, (from, super::allocation_inputs::first_of(&result.profiles, from)), meta.refused_at.as_ref().map(|x| x.at), decision, gone) {
            quota::Move::Hold(why) => {
                refused_timed::held(host, tally, sid, &meta, why);
                if tally.hold_said != Some(why) {
                    tally.hold_said = Some(why);
                    let (event, line) = judged.hold_line(sid, meta.profile_num, why);
                    host.log(LogLevel::Info, event, &line);
                }
                return;
            }
            quota::Move::To(target) => {
                // a wait said before is over: the pane will answer elsewhere
                tally.hold_said = None;
                target
            }
        };
        let went = refused_timed::go(host, tally, sid, from, target, meta.claude.pid);
        let told_at = tally.told.map(|t| t.1);
        // the count over the pane starts in the notice's last seconds
        let counting = told_at.is_some_and(|at| rooms::unix_now() + COUNT_S >= at + NOTICE_S);
        let gate = match went {
            refused_timed::Go::Not => return,
            refused_timed::Go::Told if counts && counting => self.counted_down(host, sid, row, (from, target), false),
            refused_timed::Go::Told => Gate::Wait,
            refused_timed::Go::Now if counts => self.counted_down(host, sid, row, (from, target), true),
            refused_timed::Go::Now => self.permit_now(host, sid, row, from).map_or(Gate::Off, Gate::Go),
        };
        let permit = match gate {
            Gate::Go(permit) => permit,
            Gate::Off => {
                refused_timed::held(host, self.stranded.entry(sid).or_default(), sid, &meta, "cancelled");
                return;
            }
            Gate::Wait => {
                // told and on its way: the choices after it count it there
                plan.place(target, needs_model.as_deref(), plan.speed_of(sid));
                if !helper { view.placed(sid, target) }
                return;
            }
        };
        let (word, told_fable) = self.refused_move_word(host, sid, from, target, result, &judged);
        if !self.start_profile_cycle_to(host, sid, meta.clone(), target, Some(word), choice, Leave::Unasked(permit)) {
            refused_timed::failed(host, self.stranded.entry(sid).or_default(), sid, &meta);
            return;
        }
        if told_fable {
            self.fable_need.told(sid);
        }
        self.moved_at.insert(sid, Instant::now());
        plan.place(target, needs_model.as_deref(), plan.speed_of(sid));
        // a helper is counted where it went by the helpers' tally
        if !helper {
            view.placed(sid, target);
        }
        self.record_moved(host, sid, from, target, class, if helper { "helper" } else { "out" }, inputs.as_ref(), None);
        let tally = self.stranded.entry(sid).or_default();
        tally.moves += 1;
        tally.last_target = Some(target);
        (tally.told, tally.switch_failed) = (None, 0);
        if helper {
            let at = rooms::unix_now();
            with_helpers::account_changed(with_helpers::AccountChanged { sid, agent: "claude", from, to: target, at });
        }
    }

    /// A resting-pane move aimed at a profile the pane is not bound to
    /// yet, and recent enough to still be on its way.
    fn rebalance_in_flight(&self, sid: u64, bound_to: u8) -> bool {
        self.rebalanced
            .get(&sid)
            .is_some_and(|(at, to)| *to != bound_to && at.elapsed() < rebalance::LANDING)
    }
}
