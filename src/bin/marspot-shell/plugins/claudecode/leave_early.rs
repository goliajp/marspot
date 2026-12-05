//! Leaving an account that cannot last two hours at the speed it is
//! used, as `drive::leave` decides it, carried out here.
//!
//! This is a move a pane cannot do without, so it is not held by the
//! half hour between ordinary moves, by their one per pass, nor by the
//! switch that turns ordinary moves off or to a dry run.

use marspot_term::id_hash::{IdMap, IdSet};
use super::burn::SHORT_H;
use super::*;
pub(super) use super::leave_plan::{plan, Part, Plan, Taking, RECOVERED_H, TARGET_H};
use marspot::cc_usage::CcUsage;

/// What persists of this between passes.
#[derive(Default)]
pub(super) struct State {
    /// Accounts last logged as short, with the pane staying on each.
    said: IdMap<u8, Option<u64>>,
    /// The last line logged for each pane moved off the wrong kind of room.
    pub(super) spread_said: IdMap<u64, String>,
    /// The one such move noticed and not yet made: pane, target, when
    /// told, whether its inbox took the notice.
    pub(super) spread_told: Option<(u64, u8, Instant, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// The last such move made: pane, target, when.
    pub(super) spread_moved: Option<(u64, u8, Instant)>,
    /// The last `leave_plan` line of each account.
    recorded: marspot_agent::sched::drive::leave_record::Recorder,
}

fn hours(h: Option<f64>) -> String {
    match h {
        Some(h) if h.is_finite() => format!("{h:.1}h"),
        Some(_) => "no end".into(),
        None => "one step from out, speed not yet known".into(),
    }
}

/// The shorter of two panes' outlooks on one account, `None` (one step
/// from out, speed unknown) the shortest, so the answer does not hang
/// on the order the panes are met in.
fn shorter(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => None,
    }
}

/// A pane a person placed on a short account does not leave it: it is
/// the load that stays there, and every other pane on that account
/// leaves, the slowest too.
pub(super) fn hold_picked(plan: &mut Plan, picked: impl Fn(u64) -> bool) {
    let held: IdSet<u8> = plan.parts.iter().filter(|(sid, p)| p.short && picked(**sid)).map(|(_, p)| p.profile).collect();
    for (sid, part) in plan.parts.iter_mut().filter(|(_, p)| held.contains(&p.profile)) {
        part.stays = picked(*sid);
    }
}

impl ClaudecodePlugin {
    /// This pass's plan: every pane that is judged, not out, and on a
    /// numbered profile takes part; `ctx`, each pane's context.
    #[allow(clippy::too_many_arguments)] // one call site, each argument a separate fact
    pub(super) fn plan_pass<'a>(
        &self,
        result: &'a ScanResult,
        rooms: &[(u8, quota::Room)],
        usage: &CcUsage,
        ctx: &IdMap<u64, u64>,
        judged: impl Fn(u64, bool) -> Option<&'a str>,
        out_for: impl Fn(u64, &BindMeta, Option<&str>) -> bool,
    ) -> Plan<'a> {
        let taking: Vec<Taking> = result
            .new_meta
            .iter()
            .filter(|(sid, m)| {
                let choice = result.choices.get(*sid).cloned().unwrap_or_default();
                m.config_dir.is_some() && confirm_choice(result.new_models.get(*sid).map(String::as_str), &choice).is_ok()
            })
            .map(|(sid, m)| (*sid, m.profile_num, judged(*sid, self.fable_need.marked(*sid))))
            .filter(|(sid, _, model)| !out_for(*sid, &result.new_meta[sid], *model))
            .collect();
        let now = rooms::unix_now();
        let feed: Vec<super::burn::Usage> = usage.accounts.iter().map(super::burn::usage_of).collect();
        let mut plan = plan(&result.speeds, rooms, &feed, &result.profiles, &taking, &result.pane_tokens, ctx, now);
        hold_picked(&mut plan, |sid| self.picks.at(sid).is_some());
        plan
    }

    /// One line when an account starts running short, and when the pane
    /// staying on it changes; one when a pane on it is seen to last
    /// `RECOVERED_H` again, so a speed read either side of the line
    /// does not flap.  Then the plan's `leave_plan` lines.
    pub(super) fn say_short(&mut self, host: &dyn PluginHost, plan: &Plan) {
        let mut now: IdMap<u8, (Option<u64>, Option<f64>, usize)> = IdMap::default();
        let mut recovered: IdSet<u8> = IdSet::default();
        for (sid, part) in &plan.parts {
            if !part.short {
                if part.hours.is_none_or(|h| h >= RECOVERED_H) {
                    recovered.insert(part.profile);
                }
                continue;
            }
            let e = now.entry(part.profile).or_insert((None, part.hours, 0));
            e.1 = shorter(e.1, part.hours);
            e.2 += 1;
            if part.stays {
                e.0 = Some(*sid);
            }
        }
        let mut profiles: Vec<u8> = now.keys().copied().collect();
        marspot_sort::all(&mut profiles);
        for profile in profiles {
            let (stays, h, n) = now[&profile];
            if self.leave.said.get(&profile) != Some(&stays) {
                let who = stays.map_or("none".into(), |s| format!("sid={s}"));
                let line = format!("P{profile} lasts {} at its speed, under {SHORT_H}h; {n} panes on it, {who} stays to use the rest", hours(h));
                host.log(LogLevel::Info, "quota.short", &line);
                self.leave.said.insert(profile, stays);
            }
        }
        let mut over: Vec<u8> = self.leave.said.keys().copied().filter(|p| !now.contains_key(p) && recovered.contains(p)).collect();
        marspot_sort::all(&mut over);
        for p in over {
            self.leave.said.remove(&p);
            host.log(LogLevel::Info, "quota.short_over", &format!("P{p} lasts {RECOVERED_H}h or more again"));
        }
        self.record_plan(host, plan);
    }

    /// A `leave_plan` line for each account whose plan changed enough
    /// since the last one written, so a replay reads the hours and speeds
    /// this pass decided by.
    fn record_plan(&mut self, host: &dyn PluginHost, plan: &Plan) {
        let now = rooms::unix_now();
        for a in self.leave.recorded.due(plan.record(), now) {
            let kind = marspot_agent::sched::drive::leave_record::KIND;
            let ev = super::allocation_events::Event { at: now, sid: 0, kind: kind.into(), profile: Some(a.profile), class: "-".into(), detail: a.detail() };
            if let Err(e) = self.alloc_moved.log().append(&ev) {
                host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
            }
        }
    }

    /// Move a resting pane off an account that is running short.
    /// True when a move was started.
    #[allow(clippy::too_many_arguments)] // one call site, each argument a separate fact
    pub(super) fn leave_short(
        &mut self,
        host: &dyn PluginHost,
        sid: u64,
        meta: &BindMeta,
        result: &ScanResult,
        model: Option<&str>,
        choice: &CliChoice,
        move_in_flight: bool,
        moved_one: bool,
        plan: &mut Plan,
        view: &mut super::allocation_view::View,
    ) -> bool {
        if move_in_flight {
            return false;
        }
        let part = plan.part(sid);
        let from = meta.profile_num;
        // the order is the allocation's rule (a), among the accounts lasting with it
        let class = super::allocation_view::class_of_judged(model);
        let chosen = std::cell::RefCell::new(None);
        let rank = |ids: &[u8]| {
            let (to, inputs) = view.rank_among(plan.rooms(), sid, from, class, ids)?;
            *chosen.borrow_mut() = Some((ids.to_vec(), inputs));
            Some(to)
        };
        let Some((to, lasts)) = plan.target(from, model, part.speed, rank) else {
            self.say_once(host, sid, "leave|none", "quota.leave_nowhere", format!("sid={sid} on P{from}: no account lasts {TARGET_H}h with it"));
            return false;
        };
        let status = host.pane_status(sid).ok().flatten();
        let pane = self.resting(status.as_ref(), sid, meta, result, move_in_flight, None);
        // the five hours shut before the next reading: the refusal would move it anyway
        let veto = if part.closing { marspot_agent::sched::drive::closing::not_now(&pane, marspot::host_load::BUSY, moved_one) } else { rebalance::not_now(&pane) };
        let resting = status.as_ref().is_some_and(|v| matches!(v.status, marspot_agent::state::PaneStatus::AwaitingUser));
        self.record_gate(host, sid, from, class, Some(super::alloc_gate::Answer { to, why: "leave_early", veto, pane: Some((&pane, resting)) }));
        let held = veto.map(rebalance::Veto::phrase);
        let why = format!("P{from} lasts {}, P{to} {} with it", hours(part.hours), hours(Some(lasts)));
        if let Some(reason) = held {
            let line = format!("sid={sid} P{from} → P{to} ({why}) waits: {reason}");
            self.say_once(host, sid, &format!("leave|{to}|held"), "quota.leave_waits", line);
            return false;
        }
        let super::countdown_glue::Gate::Go(permit) = self.counted_down(host, sid, marspot_agent::switch::rules::Row::A4, (from, to), true) else {
            return false;
        };
        host.log(LogLevel::Info, "quota.leaving", &format!("sid={sid} P{from} → P{to}: {why}{}", if part.closing { ", its five hours shut before the next reading" } else { "" }));
        self.rebalance_said.insert(sid, format!("leave|{to}|moving"));
        let warned = self.heads_up.get(&sid).is_some_and(|h| h.landed_on(from));
        let cut_off = part.closing && !pane.awaiting_user;
        let word = (warned || cut_off).then(|| heads_up::after_warned_move(cut_off));
        if self.start_profile_cycle_to(host, sid, meta.clone(), to, word, choice.clone(), marspot_agent::switch::rules::Leave::Unasked(permit)) {
            self.rebalanced.insert(sid, (Instant::now(), to));
            plan.place(to, model, part.speed);
            view.placed(sid, to);
            // the inputs and the accounts it was ranked among: rule (a)
            // over those inputs, kept to these accounts, chose `to`
            let (among, inputs) = chosen.into_inner().map_or((Vec::new(), None), |(ids, i)| (ids, Some(i)));
            let words: Vec<String> = among.iter().map(|p| format!("P{p}")).collect();
            self.record_moved(host, sid, from, to, class, &format!("leave_early among={}", words.join(";")), inputs.as_ref(), Some(&among));
            return true;
        }
        false
    }

    fn say_once(&mut self, host: &dyn PluginHost, sid: u64, key: &str, event: &str, line: String) {
        if self.rebalance_said.get(&sid).map(String::as_str) != Some(key) {
            self.rebalance_said.insert(sid, key.to_string());
            host.log(LogLevel::Info, event, &line);
        }
    }

    /// What is known about a pane that a move away from rest checks;
    /// `view` is its state machine as the caller read it.
    pub(super) fn resting(
        &self,
        view: Option<&crate::plugins::PaneStatusView>,
        sid: u64,
        meta: &BindMeta,
        result: &ScanResult,
        move_in_flight: bool,
        since_last: Option<Duration>,
    ) -> rebalance::Pane {
        let (work_in_flight, own_timer) = result.new_vetoes.get(&sid).copied().unwrap_or((true, true));
        rebalance::Pane {
            awaiting_user: view.is_some_and(|v| v.quiescent && matches!(v.status, marspot_agent::state::PaneStatus::AwaitingUser)),
            user_here: self.focused_sid == Some(sid),
            work_in_flight,
            own_timer,
            idle_for: SystemTime::now().duration_since(meta.transcript_at).unwrap_or_default(),
            since_last,
            move_in_flight,
            host_load: (self.host_load)(),
            helper_bound: result.helpers.sits_out(sid),
        }
    }
}

/// What a pane on a short account is told while it works.
pub(super) fn heads_up_body(profile: u8, part: Part) -> String {
    let what = match part.hours {
        Some(h) if h.is_finite() && h < SHORT_H => format!("按现在的用量撑不到 {SHORT_H} 小时（约 {h:.1} 小时）"),
        _ => "额度只剩不到 1%".to_string(),
    };
    heads_up::body_for(profile, &what, true)
}
