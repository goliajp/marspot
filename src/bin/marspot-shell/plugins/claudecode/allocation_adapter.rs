//! The shared allocation over Claude's panes, once per scan; it moves nothing.
//!
//! Each scan it brings the per-pane facts up to date, writes a line to
//! `alloc_events` for each that changed, and works out the plan and
//! where each pane would go (`alloc.plan` when that changes).  At start
//! what it knew of each pane is read back from every kept day of
//! events, and the speeds from the last fifteen hours of them.
//!
//! A pane's use is written as the tokens each model used, never as
//! weeks: a token's price is derived again on every read.

use marspot_term::id_hash::IdMap;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super::allocation_events::{DAY, Event, EventLog, KEEP_DAYS, Tail, bind_words};
use super::allocation_inputs::{PaneIn, Snapshot, at_of};
use super::allocation_prices::{Tokens, class_of, weeks};
use super::allocation_usage::Readers;
use marspot_agent::sched::switch_cost::Sample;
use crate::plugins::allocation::Class;
use crate::plugins::allocation::notice::Told;
#[path = "allocation_logins.rs"]
mod logins;
use crate::plugins::allocation::speed::{PaneUse, Slope, WINDOW_S};

/// A pane's use is written at most this often, summed per model and cell.
pub(super) const USED_EVERY_S: i64 = 300;

/// (model, cell) sums remembered per pane between two writes.
const MODELS_CAP: usize = 16;

/// A `used` line sums the replies whose own times fall in one cell this
/// long: it says when the tokens were spent, not when they were read.
const CELL_S: i64 = 300;

/// What was last written for one pane.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Last {
    pub profile: Option<u8>,
    pub bound_at: Option<i64>,
    /// The account it was on before, and when it left it.
    pub left: Option<(u8, i64)>,
    pub resting: Option<bool>,
    pub refused_at: Option<i64>,
    pub marked_at: Option<i64>,
    pub would: Option<u8>,
    /// The accounts a would-move of this stretch on `profile` went to.
    pub would_seen: marspot_agent::quota::Ids,
    /// When its resting would-moves were written in the last week,
    /// oldest first; no more than the weekly limit are needed.
    pub rest_moves: VecDeque<i64>,
    /// The session the last `bound` or `session` line named.
    pub session: Option<String>,
    /// Busy since this moment, with no turn end in between.
    pub busy_since: Option<i64>,
    /// Its last move onto lapsing week went to an account that renews
    /// at this moment (`Why::lapse`).
    pub lapse_until: Option<i64>,
    /// The account that move went to.
    pub lapse_to: Option<u8>,
}

/// The span the resting-move limit counts over.
pub(super) const WEEK_S: i64 = marspot_agent::sched::drive::clock::WEEK_S;

/// Use read, not yet written: since when, and tokens per model and reply-time cell.
type Pending = (i64, Vec<(String, i64, Tokens)>);

pub(super) struct Allocation {
    pub(super) events: EventLog,
    pub(super) last: IdMap<u64, Last>,
    pub(super) used: IdMap<u64, PaneUse>,
    pending: IdMap<u64, Pending>,
    readers: Readers,
    /// By profile, ordered: the Fable slope sums them, and a hash order changes its last bits.
    pub(super) slopes: BTreeMap<u8, (Slope, Slope)>,
    pub(super) told: Told,
    /// Plan-following moves of the last hour, counted as `allocation_caps` says.
    pub(super) band_moves: VecDeque<i64>,
    /// Resting moves of the last day, which the daily budget counts.
    pub(super) day_moves: VecDeque<i64>,
    /// Live: switches handed to the main thread that no `moved` line has
    /// answered and it has not yet acted on; the daily budget counts them.
    pub(super) day_pending: super::allocation_handover::Handover,
    pub(super) said: HashMap<&'static str, String>,
    rebuilt: bool,
    /// `claudecode.rebalance` is `live`: moves made count, not would-moves.
    pub(super) live: bool,
    tail: Tail,
    /// The last scan's view, for the main thread to choose by.
    pub(super) view: Option<super::allocation_view::View>,
    pub(super) sched: crate::agentsvc::sched::Shadow,
    pub(super) more: super::allocation_more::More,
    pub(super) switch: switch_cost::SwitchCosts,
    /// Who is logged in at each number (`allocation_logins`).
    pub(super) who: IdMap<u8, logins::Login>,
}

/// Events in `dir` under the claudecode plugin's state directory.
pub(super) fn events_dir(state_root: &Path) -> PathBuf {
    state_root.join("plugins").join("claudecode").join("alloc_events")
}

pub(super) fn class_word(c: Class) -> &'static str {
    match c {
        Class::Plain => "plain",
        Class::Restricted => "fable",
    }
}

impl Allocation {
    pub(super) fn new(dir: PathBuf) -> Self {
        let dir_hours = dir.with_file_name("alloc_hours");
        Allocation {
            events: EventLog::new(dir),
            last: IdMap::default(),
            used: IdMap::default(),
            pending: IdMap::default(),
            readers: Readers::default(),
            slopes: BTreeMap::new(),
            told: Told::default(),
            band_moves: VecDeque::new(),
            day_moves: VecDeque::new(),
            day_pending: Default::default(),
            said: HashMap::new(),
            rebuilt: false,
            live: false,
            tail: Tail::default(),
            view: None,
            sched: Default::default(),
            more: super::allocation_more::More::new(super::allocation_hours::Hours::new(dir_hours)),
            switch: Default::default(),
            who: IdMap::default(),
        }
    }

    /// One scan: facts first, then the plan.  Log lines out, `(tag, line)`.
    pub(super) fn observe(&mut self, snap: &Snapshot) -> Vec<(&'static str, String)> {
        let mut log = Vec::new();
        if !self.rebuilt {
            self.rebuild(snap.now);
        }
        self.forget_gone(snap, &mut log);
        let mut read = HashSet::new();
        for p in &snap.panes {
            self.facts(p, snap.now, &mut log);
            self.read_use(p, snap.now, &mut read, &mut log);
        }
        self.readers.retain(&read);
        for a in &snap.accounts {
            let s = self.slopes.entry(a.profile).or_default();
            s.0.note(a.measured_at, a.week_used, 90 * 60);
            if let Some(f) = a.fable_used {
                s.1.note(a.measured_at, f, 6 * 3600);
            }
        }
        let profiles: Vec<u8> = snap.accounts.iter().map(|a| a.profile).collect();
        self.slopes.retain(|p, _| profiles.contains(p));
        self.count_made(snap.now);
        // the turn ends `read_turns` read this scan, before a turn is judged long
        self.follow_turn_ends(snap);
        self.view = super::allocation_decide::decide(self, snap, &mut log);
        log
    }

    /// The context pane `p`'s last reply read had, if one was read.
    pub(super) fn context_of(&self, p: &PaneIn) -> Option<u64> {
        self.readers.context(p.transcript.as_deref()?)
    }

    fn write(&mut self, ev: Event, log: &mut Vec<(&'static str, String)>) {
        if let Err(e) = self.events.append(&ev) {
            log.push(("alloc.events_failed", format!("{e}")));
        }
    }

    pub(super) fn event(&mut self, at: i64, sid: u64, kind: &str, profile: Option<u8>, class: Class, detail: String, log: &mut Vec<(&'static str, String)>) {
        let ev = Event { at, sid, kind: kind.to_string(), profile, class: class_word(class).to_string(), detail };
        self.write(ev, log);
    }

    /// One `attend` line a pane for the hour that ended, once one has:
    /// how many keys went to it and how long it held the keyboard.
    pub(super) fn attended(&mut self, now: i64, log: &mut Vec<(&'static str, String)>) {
        for a in crate::pane_control::attend::take_hour(now) {
            let detail = format!("hour={} keys={} focus_s={}", a.hour, a.keys, a.focus_s);
            self.write(Event { at: now, sid: a.sid, kind: "attend".into(), profile: None, class: "-".into(), detail }, log);
        }
    }

    fn forget_gone(&mut self, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) {
        let gone: Vec<u64> = self.last.keys().copied().filter(|sid| !snap.live.contains(sid)).collect();
        for sid in gone {
            let pend = self.pending.remove(&sid);
            if let Some(l) = self.last.remove(&sid)
                && let Some(profile) = l.profile
            {
                // what was read since the last write is written, not lost with the pane
                self.write_used(sid, profile, snap.now, pend.map(|p| p.1).unwrap_or_default(), log);
                self.event(snap.now, sid, "bound", None, Class::Plain, "pane gone".into(), log);
            }
            self.used.remove(&sid);
        }
        self.told.retain(|sid| snap.live.contains(&sid));
        self.switch.retain(|sid| snap.live.contains(&sid));
    }

    fn facts(&mut self, p: &PaneIn, now: i64, log: &mut Vec<(&'static str, String)>) {
        let last = self.last.get(&p.sid).cloned().unwrap_or_default();
        let mut next = last.clone();
        if last.profile != Some(p.profile) {
            let from = last.profile.map_or_else(String::new, |f| format!("from P{f}"));
            let detail = format!("{from}{}", bind_words(p.session.as_deref(), p.cwd.as_deref()));
            self.event(now, p.sid, "bound", Some(p.profile), p.class, detail.trim_start().to_string(), log);
            if last.profile.is_some() {
                self.switch.bound(p.sid, now);
            }
            next.left = last.profile.map(|f| (f, now));
            next.profile = Some(p.profile);
            next.bound_at = Some(now);
            next.would = None;
            next.would_seen = Default::default();
            next.session = p.session.clone();
            self.used.entry(p.sid).or_default().watched(now);
        } else if p.session.is_some() && p.session != last.session {
            // a session known after the bind (a helper's): the account it runs on, from now
            self.event(now, p.sid, "session", Some(p.profile), p.class, bind_words(p.session.as_deref(), p.cwd.as_deref()).trim_start().to_string(), log);
            next.session = p.session.clone();
        }
        if last.resting != Some(p.resting) {
            let kind = if p.resting { "rest" } else { "busy" };
            self.event(now, p.sid, kind, Some(p.profile), p.class, String::new(), log);
            next.resting = Some(p.resting);
            next.busy_since = (!p.resting).then_some(now);
        }
        if p.refused_at.is_some_and(|at| last.refused_at.is_none_or(|was| at > was)) {
            self.event(now, p.sid, "refused", Some(p.profile), p.class, format!("at={}", p.refused_at.unwrap_or(0)), log);
            next.refused_at = p.refused_at;
        }
        if p.marked_at.is_some_and(|at| last.marked_at.is_none_or(|was| at > was)) {
            self.event(now, p.sid, "marked", Some(p.profile), p.class, format!("at={}", p.marked_at.unwrap_or(0)), log);
            next.marked_at = p.marked_at;
        }
        self.last.insert(p.sid, next);
    }

    fn read_use(&mut self, p: &PaneIn, now: i64, read: &mut HashSet<PathBuf>, log: &mut Vec<(&'static str, String)>) {
        let spent = match p.transcript.as_deref() {
            Some(t) => {
                read.insert(t.to_path_buf());
                self.readers.read(t, now)
            }
            None => Vec::new(),
        };
        for got in spent.iter().filter_map(|s| self.switch.spent(p.sid, s)).collect::<Vec<_>>() {
            self.event(now, p.sid, "switch_cost", Some(p.profile), p.class, got.words(), log);
        }
        let pend = self.pending.entry(p.sid).or_insert((now, Vec::new()));
        for s in spent {
            let cell = s.at - s.at.rem_euclid(CELL_S);
            match pend.1.iter().position(|(m, c, _)| *m == s.model && *c == cell) {
                Some(k) => pend.1[k].2.add(&s.tokens),
                None if pend.1.len() < MODELS_CAP => pend.1.push((s.model, cell, s.tokens)),
                // full: onto the model's latest cell rather than lost
                None => {
                    if let Some(k) = pend.1.iter().rposition(|(m, _, _)| *m == s.model) {
                        pend.1[k].2.add(&s.tokens);
                    }
                }
            }
        }
        if now - pend.0 < USED_EVERY_S {
            return;
        }
        let (_, models) = std::mem::replace(pend, (now, Vec::new()));
        self.write_used(p.sid, p.profile, now, models, log);
        if let Some(u) = self.used.get_mut(&p.sid) {
            u.prune(now);
        }
    }

    fn write_used(&mut self, sid: u64, profile: u8, now: i64, models: Vec<(String, i64, Tokens)>, log: &mut Vec<(&'static str, String)>) {
        for (model, cell, t) in models {
            let class = class_of(&model);
            self.event(now, sid, "used", Some(profile), class, format!("model={model} cell={cell} {}", t.words()), log);
            self.used.entry(sid).or_default().add(now, class, weeks(&model, &t));
        }
    }
}

#[path = "allocation_caps.rs"]
mod caps;

#[path = "allocation_rebuild.rs"]
mod rebuild;

#[path = "allocation_switch_cost.rs"]
pub(super) mod switch_cost;

#[cfg(test)]
#[path = "allocation_adapter_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "allocation_replay_tests.rs"]
mod replay_tests;
