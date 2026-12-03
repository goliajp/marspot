//! Moving a pane off the wrong kind of room, carried out: the pane plan
//! values each move (`level2::value`), and this makes the best one worth
//! making that nothing holds back, one at a time.
//!
//! What holds a move back: the pane is not resting (`rebalance::not_now`),
//! it changed account within `DWELL_H`, the day's switches are used up,
//! or the target refused it since the feed was written.  A move that
//! passes is told to the session `NOTICE_S` ahead and made then, unless
//! it is no longer worth making, the target refused it, or another move
//! is already on its way; called off, the session is told to carry on.
//! `claudecode.rebalance` and `sched.value_moves` decide whether moves
//! are made or only logged: both must say `live` for a move to be made,
//! and `sched.value_moves` is `dryrun` unless the file says otherwise.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::super::allocation_exec::say;
use super::super::allocation_inputs::first_of;
use super::super::allocation_view::{View, class_of_judged};
use super::super::*;
use marspot::settings::{AgentAllocation, Rebalance};
use marspot_agent::sched::drive::gate::order_veto;
use marspot_agent::sched::level2::exec::NOTICE_S;
use marspot_agent::sched::level2::value::{DWELL_H, Valued};

use super::super::countdown_glue::Gate;

/// The countdown's seconds, on the notice's clock.
const COUNT_S: u64 = super::super::countdown::SECS as u64;

/// A pane the sweep left where it is, with what moving it needs.
pub(in super::super) struct Candidate {
    pub sid: u64,
    pub meta: BindMeta,
    /// What it is judged as: a pane refused Fable as Fable.
    pub model: Option<String>,
    pub choice: CliChoice,
}

impl ClaudecodePlugin {
    /// One pass: the noticed move made or called off, or, with none
    /// noticed and none landing, the best one noticed.
    pub(in super::super) fn spread_rooms(&mut self, host: &dyn PluginHost, result: &ScanResult, plan: &mut leave_early::Plan, view: &mut View, mode: Rebalance, cands: Vec<Candidate>) {
        let mode = gated(mode, marspot::settings::get().sched.value_moves);
        self.leave.spread_said.retain(|sid, _| result.sessions_seen.contains(sid));
        if self.leave.spread_told.as_ref().is_some_and(|t| !result.sessions_seen.contains(&t.0)) {
            self.leave.spread_told = None;
        }
        if mode != Rebalance::Live {
            self.spread_call_off(host, "switching is not live");
        }
        if mode == Rebalance::Off {
            return;
        }
        if self.leave.spread_told.is_some() {
            self.spread_noticed(host, result, plan, view, &cands);
            return;
        }
        let landing = self.leave.spread_moved.as_ref().is_some_and(|(sid, to, at)| at.elapsed() < rebalance::LANDING && result.new_meta.get(sid).is_some_and(|m| m.profile_num != *to));
        if !landing {
            self.spread_pick(host, result, plan, view, mode, &cands);
        }
    }

    /// The first move worth making that nothing holds back is told to
    /// its session, or under `dryrun` only logged.
    fn spread_pick(&mut self, host: &dyn PluginHost, result: &ScanResult, plan: &leave_early::Plan, view: &View, mode: Rebalance, cands: &[Candidate]) {
        let now = rooms::unix_now();
        for v in view.spread.iter().filter(|v| v.value > 0.0) {
            // the value names the account as the planner does: the first number logged in to it
            let Some(c) = cands.iter().find(|c| c.sid == v.sid && first_of(&result.profiles, c.meta.profile_num) == v.from) else { continue };
            // what the pane is told and the log name the number it is on
            let v = &Valued { from: c.meta.profile_num, ..*v };
            if self.countdown_blocked(host, c.sid, marspot_agent::switch::rules::Row::A7) {
                continue;
            }
            let status = host.pane_status(c.sid).ok().flatten();
            let since = self.rebalanced.get(&c.sid).map(|(at, _)| at.elapsed());
            let pane = self.resting(status.as_ref(), c.sid, &c.meta, result, false, since);
            // the view's change is read back from the events, this run's moves from memory
            let changed_at = view.left.get(&c.sid).map(|l| l.1).into_iter().chain(since.map(|d| now - d.as_secs() as i64)).max();
            let refused = plan.rooms().iter().find(|(n, _)| *n == v.to).is_none_or(|(_, r)| r.refused_for(c.model.as_deref()));
            let held = [
                (refused, rebalance::Veto::RefusedThere),
                (changed_at.is_some_and(|at| ((now - at) as f64) < DWELL_H * 3600.0), rebalance::Veto::Dwell),
                (self.day_left.fleet == 0, rebalance::Veto::DayFull),
            ]
            .into_iter()
            .find_map(|(on, veto)| on.then_some(veto))
            .or(rebalance::not_now(&pane));
            if let Some(veto) = held {
                let line = format!("{} waits: {}", v.line(), veto.phrase());
                self.say_spread(host, v.sid, format!("{}|{}", v.to, veto.key()), "quota.spread_waits", line);
                continue;
            }
            if mode == Rebalance::DryRun {
                self.say_spread(host, v.sid, format!("{}|dry", v.to), "quota.spread_would_move", v.line());
                return;
            }
            let delivered = Arc::new(AtomicBool::new(false));
            say::notice(v.sid, c.meta.claude.pid, v.from, v.to, Arc::clone(&delivered));
            host.log(LogLevel::Info, "quota.spread_told", &v.line());
            self.leave.spread_said.insert(v.sid, format!("{}|told", v.to));
            self.leave.spread_told = Some((v.sid, v.to, Instant::now(), delivered));
            return;
        }
    }

    /// The noticed move, a minute on: made, or called off when it is no
    /// longer worth making or its target refused the pane.
    fn spread_noticed(&mut self, host: &dyn PluginHost, result: &ScanResult, plan: &mut leave_early::Plan, view: &mut View, cands: &[Candidate]) {
        let Some((sid, to, at, _)) = self.leave.spread_told.clone() else { return };
        let Some(c) = cands.iter().find(|c| c.sid == sid) else {
            return self.spread_call_off(host, "another path took the pane");
        };
        let Some(v) = view.spread.iter().find(|v| v.sid == sid && v.to == to && v.value > 0.0).copied() else {
            return self.spread_call_off(host, "it is no longer worth making");
        };
        let v = Valued { from: c.meta.profile_num, ..v };
        let row = marspot_agent::switch::rules::Row::A7;
        let from = c.meta.profile_num;
        let elapsed = at.elapsed().as_secs();
        if elapsed < NOTICE_S as u64 {
            // the count over the pane starts in the notice's last seconds
            if elapsed + COUNT_S >= NOTICE_S as u64 && self.counted_down(host, sid, row, (from, to), false) == Gate::Off {
                self.spread_call_off(host, "cancelled");
            }
            return;
        }
        let status = host.pane_status(sid).ok().flatten();
        let pane = self.resting(status.as_ref(), sid, &c.meta, result, false, None);
        let refused = plan.rooms().iter().find(|(n, _)| *n == to).is_none_or(|(_, r)| r.refused_for(c.model.as_deref()));
        if let Some(veto) = order_veto(&pane, refused).or((self.day_left.fleet == 0).then_some(rebalance::Veto::DayFull)) {
            return self.spread_call_off(host, veto.phrase());
        }
        let permit = match self.counted_down(host, sid, row, (from, to), true) {
            Gate::Go(permit) => permit,
            Gate::Wait => return,
            Gate::Off => return self.spread_call_off(host, "cancelled"),
        };
        self.leave.spread_told = None;
        let word = say::after_switch(from, to);
        let leave = marspot_agent::switch::rules::Leave::Unasked(permit);
        if !self.start_profile_cycle_to(host, sid, c.meta.clone(), to, Some(word), c.choice.clone(), leave) {
            return;
        }
        host.log(LogLevel::Info, "quota.spreading", &v.line());
        self.spread_made(host, c, &v, plan, view);
    }

    fn spread_made(&mut self, host: &dyn PluginHost, c: &Candidate, v: &Valued, plan: &mut leave_early::Plan, view: &mut View) {
        self.leave.spread_said.insert(v.sid, format!("{}|moving", v.to));
        self.leave.spread_moved = Some((v.sid, v.to, Instant::now()));
        self.rebalanced.insert(v.sid, (Instant::now(), v.to));
        plan.place(v.to, c.model.as_deref(), plan.speed_of(v.sid));
        view.placed(v.sid, v.to);
        let why = format!("{} value={:.5} switch={:.5}", v.need.word(), v.value, v.switch);
        self.record_moved(host, v.sid, v.from, v.to, class_of_judged(c.model.as_deref()), &why, None, None);
    }

    /// The noticed move is not made: the session carries on.
    fn spread_call_off(&mut self, host: &dyn PluginHost, why: &str) {
        let Some((sid, to, _, delivered)) = self.leave.spread_told.take() else { return };
        host.log(LogLevel::Info, "quota.spread_called_off", &format!("sid={sid} → P{to}: {why}"));
        if delivered.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(m) = self.last_meta.get(&sid)
        {
            say::carry_on(sid, m.claude.pid, m.profile_num);
        }
    }

    /// One line when a pane's answer changes, not one a pass.
    fn say_spread(&mut self, host: &dyn PluginHost, sid: u64, key: String, event: &str, line: String) {
        if self.leave.spread_said.get(&sid) != Some(&key) {
            self.leave.spread_said.insert(sid, key);
            host.log(LogLevel::Info, event, &line);
        }
    }
}

/// The rebalance mode as `sched.value_moves` narrows it for these moves.
fn gated(mode: Rebalance, value_moves: AgentAllocation) -> Rebalance {
    match (mode, value_moves) {
        (Rebalance::Off, _) | (_, AgentAllocation::Off) => Rebalance::Off,
        (Rebalance::Live, AgentAllocation::Live) => Rebalance::Live,
        _ => Rebalance::DryRun,
    }
}
