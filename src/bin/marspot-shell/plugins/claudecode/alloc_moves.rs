//! The allocation core's choices, acted on by the main thread: the view
//! each sweep chooses by, the resting moves the core decided, and a
//! `moved` line in `alloc_events` for every move made by its choice.
//!
//! A resting move the core decides is one of three: following the plan
//! while supply exceeds demand, leaving what only the restricted panes
//! can use, or saving a restricted window that would lapse.  These
//! follow `claudecode.rebalance`: `dryrun` logs each with every input
//! that chose it and moves nothing, `live` moves, `off` does neither.
//! Leaving an account that runs short is `leave_early`'s, live in every
//! mode, and not taken from here.

use marspot_term::id_hash::IdMap;
use super::allocation_adapter::class_word;
use super::alloc_gate::Answer;
use super::allocation_events::Event;
use super::allocation_inputs::snapshot;
use super::allocation_view::View;
use super::rebalance::Veto;
use super::rebalance_boundary::{Outcome, Target};
use super::*;
use crate::plugins::allocation::Class;
use crate::plugins::allocation::replay::{Inputs, Rule, Why};
use crate::agentsvc::sched;
use marspot::agent::AgentKind;
use marspot::settings::Rebalance;

/// The `why=` of a `moved` fact that corrects one before it: the switch
/// failed and the pane went back where it came from.
pub(super) const RELAUNCH: &str = "relaunch";

/// One pane's resting move, as the sweep hands it over.
pub(super) struct Resting<'a> {
    pub sid: u64,
    pub meta: &'a BindMeta,
    /// What the pane is judged as: a pane refused Fable as Fable.
    pub model: Option<&'a str>,
    pub choice: &'a CliChoice,
    pub in_flight: bool,
    pub mode: Rebalance,
    pub already_moved_one: bool,
    /// A move onto lapsing week that ends the pane's work may go: no
    /// pane at a turn boundary moved this pass.
    pub may_interrupt: bool,
}

/// What became of a pane's resting move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Followed {
    Moved,
    Stayed,
    /// A move onto lapsing week that would go but ends the pane's
    /// background work or, `working`, its turn: it waits for the pass's
    /// moves at turn boundaries (`Resting::may_interrupt`).
    Interrupts { working: bool },
}

impl ClaudecodePlugin {
    /// This sweep's view: the worker's, or, before the worker has sent
    /// one, the same view with every pane at the default speed.  Kept
    /// for a badge click between scans.
    pub(super) fn view_for(&mut self, result: &ScanResult) -> View {
        let view = match &result.alloc {
            Some(v) => v.clone(),
            None => {
                let marks: IdMap<u64, i64> = self.fable_need.since_by_pane().collect();
                View::of_defaults(&snapshot(result, &HashMap::new(), &marks, rooms::unix_now()))
            }
        };
        view.publish();
        self.alloc_view = Some(view.clone());
        view
    }

    /// A `moved` fact: from where to where, why, and what chose it; and
    /// an `interrupted` fact when the pane ran background tasks.
    ///
    /// `why` may carry words after the reason, such as the accounts a
    /// pane leaving early was ranked among; those accounts are `among`.
    #[allow(clippy::too_many_arguments)] // one fact, each field a separate piece
    pub(super) fn record_moved(&mut self, host: &dyn PluginHost, sid: u64, from: u8, to: u8, class: Class, why: &str, inputs: Option<&Inputs>, among: Option<&[u8]>) {
        let in_force = self.alloc_view.as_ref().map_or(Rule::Bands, |v| v.rule);
        let rule = in_force.words();
        let reason = why.split(' ').next().unwrap_or_default();
        if marspot_agent::sched::drive::clock::counts_today(reason) {
            self.day_left.spend();
        }
        if let Some(i) = inputs {
            let made = sched::Made { agent: AgentKind::Claude.as_str(), sid: Some(sid), inputs: i, rule: in_force, did: Some((to, reason)) };
            if reason == "badge" {
                sched::overridden(&made);
            } else {
                sched::once(&made, among);
            }
        }
        let detail = match inputs {
            Some(i) => format!("from=P{from} why={why} {}{rule}", i.encode()),
            None => format!("from=P{from} why={why}"),
        };
        let at = rooms::unix_now();
        let ev = Event { at, sid, kind: "moved".into(), profile: Some(to), class: class_word(class).into(), detail };
        match self.alloc_moved.log().append(&ev) {
            Ok(true) => {}
            // an interrupted fact is read next to its move: none without one
            Ok(false) => return,
            Err(e) => {
                host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
                return;
            }
        }
        let Some(detail) = super::alloc_interrupted::detail(super::allocation_exec::open_at(sid, at), reason) else { return };
        let ev = Event { kind: super::alloc_interrupted::KIND.into(), profile: Some(from), detail, ..ev };
        if let Err(e) = self.alloc_moved.log().append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
    }

    /// The correction of a `moved` fact whose switch to `to` failed and
    /// put pane `sid` back on `from`: a `moved` fact of its own, `why=`
    /// [`RELAUNCH`], which no limit counts and no rule replays.  The
    /// first fact stays as it was written.
    pub(super) fn record_moved_back(&mut self, host: &dyn PluginHost, sid: u64, to: u8, from: u8, class: Class) {
        let detail = format!("from=P{to} why={RELAUNCH}");
        let ev = Event { at: rooms::unix_now(), sid, kind: "moved".into(), profile: Some(from), class: class_word(class).into(), detail };
        if let Err(e) = self.alloc_moved.log().append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
    }

    /// Act on the resting move the core decided for a pane whose account
    /// is not out, as `claudecode.rebalance` says.
    ///
    /// At most one per pass: several panes restarting at once all land
    /// on the same account, and the next pass sees where they went.  None
    /// once the switches the day leaves the pass are used up, but for a
    /// move that fills a rationed stock (`allocation::fill`).  A move onto
    /// lapsing week is tagged by the point of the turn the pane is at and
    /// may end its background work or its turn when that pays
    /// (`gate::lapse_held`); such a move goes only when nothing at a turn
    /// boundary moved this pass.
    pub(super) fn follow_core(&mut self, host: &dyn PluginHost, view: &mut View, plan: &mut leave_early::Plan, result: &ScanResult, p: Resting) -> Followed {
        let sid = p.sid;
        let from = p.meta.profile_num;
        // once the planner's executor acts, it alone moves panes to save lapsing quota
        let waste = super::alloc_order::waste_is_today_s(result.plan_live, p.mode);
        let decided = view.rest.get(&sid).filter(|(_, why, _)| matches!(why, Why::Plan | Why::UOut | Why::Rescue) || (why.by_waste() && waste)).cloned();
        let transcript_rests = matches!(result.new_activity.get(&sid), Some(CcActivity::AwaitingUser));
        let status = host.pane_status(sid).ok().flatten();
        let rest = status.as_ref().filter(|v| matches!(v.status, marspot_agent::state::PaneStatus::AwaitingUser)).map(|v| v.held);
        match &decided {
            Some((to, why, _)) => self.boundaries.stand(sid, Target { from, to: *to, word: why.word() }),
            None if transcript_rests => self.boundaries.drop_target(sid),
            None => {}
        }
        let Some((target, why, inputs)) = decided else {
            self.rebalance_said.remove(&sid);
            self.record_gate(host, sid, from, super::allocation_view::class_of_judged(p.model), None);
            let veto = if transcript_rests { Veto::CoreStays } else { Veto::TranscriptBusy };
            self.boundary(host, sid, from, rest, Outcome::Held(veto));
            return Followed::Stayed;
        };
        // an account that refused a pane since the feed was written is no target
        if plan.rooms().iter().find(|(n, _)| *n == target).is_none_or(|(_, r)| r.refused_for(p.model)) {
            self.boundary(host, sid, from, rest, Outcome::Held(Veto::RefusedThere));
            self.record_gate(host, sid, from, inputs.mover.class, Some(Answer { to: target, why: why.word(), veto: Some(Veto::RefusedThere), pane: None }));
            return Followed::Stayed;
        }
        let pane = self.resting(status.as_ref(), sid, p.meta, result, p.in_flight, self.rebalanced.get(&sid).map(|(at, _)| at.elapsed()));
        let dry = p.mode == Rebalance::DryRun;
        // the account speeds the feed's readings show can see a target
        // running short that the panes' own speeds do not.  A u_out move
        // is a planned wait: the core sends the pane where it waits for
        // a renewal knowing that account will not last, so this check
        // would hold every one of them
        let short_there = why != Why::UOut && plan.lasts(target, p.model, plan.speed_of(sid)) < leave_early::TARGET_H;
        // a rationed stock still being filled takes its panes past the
        // day's and the hour's caps, one at a time: a pane on its way
        // there is not yet in the loads the scan read, and the next waits
        // until it is, whichever cap it passes
        let fills = why.by_waste() && crate::plugins::allocation::fill::fills(&inputs.accounts, &inputs.loads, target);
        let landing = (!dry && fills && self.landing_on(target)).then_some(Veto::Landing);
        let day_full = (!dry && !self.day_left.rest_ok() && !fills).then_some(Veto::DayFull);
        let back = view.left.get(&sid).is_some_and(|(was, at)| *was == target && ((rooms::unix_now() - at) as f64) < marspot_agent::sched::level2::value::DWELL_H * 3600.0);
        let another = p.already_moved_one && !dry;
        let (why, held) = if why.lapse() {
            let pays = |working: bool| crate::plugins::allocation::lapse::pays(&inputs, target, working);
            let (tag, v) = marspot_agent::sched::drive::gate::lapse_held(&pane, marspot::host_load::BUSY, rest.is_some(), why, pays);
            (tag, v.or(short_there.then_some(Veto::ShortThere)).or(another.then_some(Veto::AnotherMoved)))
        } else {
            (why, marspot_agent::sched::drive::gate::core_held(&pane, marspot::host_load::BUSY, rest.is_some(), short_there, another))
        };
        let held = held.or(back.then_some(Veto::Dwell)).or(landing).or(day_full);
        let interrupts = matches!(why, Why::LapseInflight | Why::LapseWorking);
        if interrupts && held.is_none() && !dry && !p.may_interrupt {
            return Followed::Interrupts { working: why == Why::LapseWorking };
        }
        let word = why.word();
        self.record_gate(host, sid, from, inputs.mover.class, Some(Answer { to: target, why: word, veto: held, pane: Some((&pane, rest.is_some())) }));
        let line = match held {
            Some(v) => format!("sid={sid} P{from} → P{target} ({word}) waits: {}", v.phrase()),
            None if dry => format!("sid={sid} P{from} → P{target} ({word}) {}{}", inputs.encode(), view.rule.words()),
            None => format!("sid={sid} P{from} → P{target}: {word}"),
        };
        match (held, dry) {
            (Some(v), _) => self.boundary(host, sid, from, rest, Outcome::Held(v)),
            (None, true) => self.boundary(host, sid, from, rest, Outcome::WouldMove),
            (None, false) => {}
        }
        // one line when a pane starts waiting for a target, one each time
        // the reason it waits changes, and one when it moves
        let key = format!("{target}|{}", held.map_or("go", Veto::key));
        let new_answer = self.rebalance_said.get(&sid) != Some(&key);
        if new_answer {
            self.rebalance_said.insert(sid, key);
        }
        let event = match (held, dry) {
            (Some(_), _) => "rebalance.waiting",
            (None, true) => "rebalance.would_move",
            (None, false) => "rebalance.moving",
        };
        if new_answer || (held.is_none() && !dry) {
            host.log(LogLevel::Info, event, &line);
        }
        if held.is_some() || dry {
            return Followed::Stayed;
        }
        let super::countdown_glue::Gate::Go(permit) = self.counted_down(host, sid, marspot_agent::switch::rules::Row::A6, (from, target), true) else {
            return Followed::Stayed;
        };
        let warned = self.heads_up.get(&sid).is_some_and(|h| h.landed_on(from));
        // A resting pane had nothing interrupted, unless it was told its
        // account was nearly out: it may have stopped for that, and is
        // told to go on, not to stay idle, whatever the move is for.  A
        // move that ends background work or a turn says so, as a move
        // off an account that refused the pane does.
        let said = match (interrupts, warned) {
            (true, true) => Some(heads_up::after_warned_move(true)),
            (true, false) => Some(heads_up::after_ended_work(&resume_word())),
            (false, _) => warned.then(|| heads_up::after_warned_move(false)),
        };
        let leave = marspot_agent::switch::rules::Leave::Unasked(permit);
        if !self.start_profile_cycle_to(host, sid, p.meta.clone(), target, said, p.choice.clone(), leave) {
            return Followed::Stayed;
        }
        if interrupts {
            let open = super::allocation_exec::open_at(sid, rooms::unix_now()).unwrap_or_default();
            let line = format!("sid={sid} P{from} → P{target} ({word}) ended tasks={}{}", open.tasks, super::allocation_more::task_words(&open));
            host.log(LogLevel::Info, "rebalance.lapse_ended", &line);
        }
        self.boundary(host, sid, from, rest, Outcome::Moved);
        self.rebalanced.insert(sid, (Instant::now(), target));
        plan.place(target, p.model, plan.speed_of(sid));
        view.placed(sid, target);
        self.record_moved(host, sid, from, target, inputs.mover.class, word, Some(&inputs), None);
        Followed::Moved
    }

    /// A move to `to` is still on its way: the pane is not bound there yet.
    fn landing_on(&self, to: u8) -> bool {
        self.rebalanced.iter().any(|(sid, (at, t))| *t == to && at.elapsed() < rebalance::LANDING && self.last_meta.get(sid).is_none_or(|m| m.profile_num != to))
    }

    /// One look at a pane for `rebalance.boundary`.
    fn boundary(&mut self, host: &dyn PluginHost, sid: u64, from: u8, rest: Option<Duration>, o: Outcome) {
        let target = self.boundaries.standing(sid, from);
        for line in self.boundaries.look(sid, Instant::now(), rest, target, o) {
            host.log(LogLevel::Info, "rebalance.boundary", &line);
        }
    }

    /// Forget the boundaries of panes that are gone.
    pub(super) fn retain_boundaries(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        for line in self.boundaries.retain(|sid| result.sessions_seen.contains(&sid)) {
            host.log(LogLevel::Info, "rebalance.boundary", &line);
        }
    }
}
