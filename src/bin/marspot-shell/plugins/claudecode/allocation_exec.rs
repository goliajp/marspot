//! The planner's executor and the ladder that lets it act, on the scan
//! worker.
//!
//! Every planned switch is a timed restart (`sched::level2::exec`):
//! once its window is open the session is told it moves in a minute,
//! and a minute later it is switched, whatever runs in it, unless a
//! person is typing in the pane.  Each scan asks the rule what to do
//! with every committed switch whose window is open.  Below step C (the
//! dry run, at shadow, A and B alike) each answer is written once as a
//! `would_notify` or `would_switch` fact with what decided it and what
//! was running, read back from the event log and decided again from
//! that record alone; the ladder counts each rehearsed notice followed
//! a minute later by a rehearsed switch whose record replays toward C,
//! and each as routing evidence toward A.  The routing table's
//! decisions are judged for A once their outcome window is over
//! (`evidence`).  A would-be notice is taken as sent while rehearsing,
//! so the switch after it is rehearsed too; none of these is carried
//! into a live step.  The plan is held from calling a window missed
//! while a notice runs, rehearsed or sent, and before a window that
//! opens later, in the dry run the same as once the executor acts: what
//! is rehearsed is what acting would do.  From C it acts: the notice
//! goes to the session's inbox, and a minute later the switch is handed
//! to the main thread as an order with what was running logged (at C
//! only for panes nobody is at, at most the profile's fleet switches a
//! day, a notice holding its place); a notice not delivered by then is
//! called off.  A pane its account refused is left to the refusal path,
//! which takes over a notice or an order of the executor's that runs,
//! delivered or on its way (`handed`).  A notice sent before a restart
//! is read back from the event log with its delivery and its switch
//! comes at the first deadline, plan or not; every call-off is a
//! `switch` fact too.  Every switch and notice is checked against the
//! five rollback conditions.  At E, under strict protection, the waits
//! the plan would impose are rehearsed, and one that would hold an
//! attended pane is recorded.
//!
//! Nothing advances, and nothing is ordered, unless switching is set to
//! live; and nothing goes above `ladder::LADDER_MAX`, or above the cap a
//! person set (`person`).
//!
//! The ladder is kept in `sched/gate.txt` and logged as `sched.gate` at
//! start and whenever its counters change, at most once per full plan
//! pass; each advance is `sched.gate.advance`
//! and each rollback `sched.exec.rollback`.  A file that cannot be read
//! holds the ladder as if rolled back.  A person rolls the ladder back
//! by writing `sched.gate_rollback = <unix seconds> <reason-word>` in
//! the settings file, and releases a rollback by writing
//! `sched.gate_reset = <unix seconds>`: a stamp newer than the last one
//! applied resets the ladder at its step (`person`).

use marspot_term::id_hash::IdMap;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use marspot_agent::sched::level2::evidence::Pending as Held;
use marspot_agent::sched::level2::exec;
use marspot_agent::sched::level2::exec_gate::Done;
use marspot_agent::sched::level2::ladder::{Change, LADDER_MAX, Ladder, Step};
use marspot_agent::sched::level2::Limits;

use super::allocation_adapter::Allocation;
use super::allocation_inputs::Snapshot;
use super::allocation_more::Hold;

#[path = "allocation_exec_act.rs"]
mod act;
#[path = "allocation_exec_evidence.rs"]
mod evidence;
#[path = "allocation_exec_handed.rs"]
mod handed;
#[path = "allocation_exec_person.rs"]
mod person;
#[path = "allocation_exec_follow.rs"]
mod follow;
#[path = "allocation_exec_say.rs"]
pub(super) mod say;
#[path = "allocation_exec_timed.rs"]
mod timed;
#[path = "allocation_exec_written.rs"]
mod written;

pub(in crate::plugins::claudecode) use follow::{counting, started};
pub(in crate::plugins::claudecode) use handed::{picked, picked_now, picked_sids, refusal_told, refusing, take_over};
pub(in crate::plugins::claudecode) use person::Person;
#[cfg(test)]
pub(in crate::plugins::claudecode) use handed::{Told, tell};
#[cfg(test)]
pub(in crate::plugins::claudecode) use follow::take_counting;
pub(in crate::plugins::claudecode) use timed::{open_at, open_word, publish_open};
use act::moment;
use timed::Noticed;

/// A placed pane bound this soon after a live placement on its account
/// is taken to be that placement.
const BIND_S: i64 = 120;
pub(super) const CAP: usize = 64;
const DAY_S: i64 = 86_400;

/// One committed switch whose window the last pass left open.
pub(super) use marspot_agent::sched::drive::Watch;

/// A switch for the main thread to make; `noticed_at`: when the notice
/// the session received went out; `exempt`: it averts a refusal, and the
/// fleet's daily limit neither counts nor holds it (`level2::Switch::exempt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::plugins::claudecode) struct Order {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub noticed_at: Option<i64>,
    pub exempt: bool,
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    order: Order,
    at: i64,
}

/// What one scan hands the executor besides the panes.
pub(super) struct Scan<'a> {
    pub watches: &'a [Watch],
    pub lim: &'a Limits,
    /// Refusals the plan did not foresee in the last day, and the panes
    /// refused since the last scan.
    pub unforeseen: u32,
    pub refused: &'a [u64],
    /// The other-model panes strict protection would make wait.
    pub waits: &'a [u64],
    /// Switching is set to live.
    pub setting_live: bool,
    /// The ladder's settings: cap, rollback and reset.
    pub person: Person,
    /// Full plan passes run so far.
    pub full: usize,
}

pub(super) struct Exec {
    pub ladder: Ladder,
    path: PathBuf,
    saved: String,
    /// The ladder's line as last logged, and the full pass it was logged on.
    said: (String, usize),
    /// Lines for the first scan to log.
    start: Vec<(&'static str, String)>,
    setting_live: bool,
    /// The highest step the ladder may enter: `LADDER_MAX`.
    top: Step,
    /// The cap a person set, as last applied.
    capped: Step,
    noticed: IdMap<u64, Noticed>,
    /// Notices sent before a start have been read back.
    told_seeded: bool,
    /// Dry-run records written in the last day.
    written: written::Written,
    done: VecDeque<Done>,
    /// When each switch of the last day that the fleet's daily limit
    /// counts started: `done`'s but the exempt ones.
    counted: VecDeque<i64>,
    /// Notices sent: when, whether answered, the pane.
    notices: VecDeque<(i64, bool, u64)>,
    pending: Vec<Pending>,
    /// Orders started, until the pane comes back on its target.
    landing: Vec<(Order, follow::Started)>,
    /// Panes whose switch was called off this scan: the plan pins them.
    pub cancelled: Vec<u64>,
    pub handed: handed::Handed,
    /// Routing decisions waiting for their outcome window, and how many
    /// the last scan dropped for want of room.
    held: Held,
    dropped: usize,
}

impl Exec {
    /// The ladder as kept under `state_root`, logged; a missing file
    /// starts it in shadow, an unreadable one holds it as rolled back,
    /// and one above this build's highest step is held at it.
    pub(super) fn load(state_root: &Path, now: i64) -> Exec {
        let path = state_root.join("sched").join("gate.txt");
        let text = std::fs::read_to_string(&path).ok();
        let mut start = Vec::new();
        let mut ladder = match text.as_deref().map(Ladder::decode) {
            None => Ladder::default(),
            Some(Some(l)) => l,
            Some(None) => {
                start.push(("sched.gate.unreadable", path.display().to_string()));
                Ladder::unreadable(now)
            }
        };
        if ladder.cap(LADDER_MAX) {
            start.push(("sched.gate.capped", format!("max={}", LADDER_MAX.word())));
        }
        start.insert(0, ("sched.gate", ladder.words()));
        let held = Held::from_gate(text.as_deref().unwrap_or_default());
        let saved = text.unwrap_or_default();
        let said = (ladder.words(), 0);
        Exec { ladder, path, saved, said, start, setting_live: false, top: LADDER_MAX, capped: LADDER_MAX, noticed: IdMap::default(), told_seeded: false, written: written::Written::default(), done: VecDeque::new(), counted: VecDeque::new(), notices: VecDeque::new(), pending: Vec::new(), landing: Vec::new(), cancelled: Vec::new(), handed: handed::Handed::default(), held, dropped: 0 }
    }

    /// Every notice sent so far was taken by its inbox (a test pane has
    /// none).
    #[cfg(test)]
    pub(in crate::plugins::claudecode) fn deliver_all(&self) {
        for n in self.noticed.values() {
            n.delivered.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn changed(&mut self, c: Option<Change>, log: &mut Vec<(&'static str, String)>) {
        let Some(c) = c else { return };
        match c.why {
            None => log.push(("sched.gate.advance", format!("step={} from={} {}", c.to.word(), c.from.word(), self.ladder.words()))),
            Some(w) => log.push(("sched.exec.rollback", format!("reason={} from={} to={} {}", w.word(), c.from.word(), c.to.word(), self.ladder.words()))),
        }
    }

    /// The highest step this scan may advance to: none above the current
    /// one unless switching is live, none above a person's cap.
    fn max(&self) -> Step {
        let top = self.top.min(self.capped);
        if self.setting_live { top } else { self.ladder.step.min(top) }
    }

    /// One scan: the orders for the main thread.
    pub(super) fn step(&mut self, a: &mut Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>, s: &Scan, log: &mut Vec<(&'static str, String)>) -> Vec<Order> {
        let now = snap.now;
        let before = self.ladder.step;
        self.setting_live = s.setting_live;
        log.append(&mut self.start);
        self.written.seed(a, now);
        self.seed_told(a, now);
        self.note_delivered(a, snap, log);
        self.cancelled.clear();
        self.take_handed(a, snap, log);
        self.drop_picked(a, snap, holds, log);
        self.take_person(a, snap, holds, &s.person, log);
        self.count_routes(a, snap, s.refused, log);
        let counting = self.follow_pending(a, snap, holds, log);
        let c = self.ladder.tick(s.unforeseen, now, self.max());
        self.changed(c, log);
        if self.ladder.step == Step::C && before < Step::C {
            // what was rehearsed was never said: no live switch follows it
            self.noticed.retain(|_, n| n.sent);
        }
        if !self.live() && self.noticed.values().any(|n| n.sent) {
            self.answer_all(a, holds, snap, if s.setting_live { "not_live" } else { "set_off" }, log);
        }
        let kept = self.kept_watches(a, s.watches, holds, snap, log);
        let mut orders = self.watch_all(a, snap, holds, s, &kept, log);
        if self.live() {
            self.recount(&counting, &mut orders);
        }
        self.rehearse_waits(a, snap, holds, s, log);
        self.answer_gone(a, s.watches, holds, snap, log);
        let notices: Vec<(i64, bool)> = self.notices.iter().map(|n| (n.0, n.1)).collect();
        let stay_s = (s.lim.dwell_h * 3600.0) as i64;
        let c = self.ladder.check(self.done.make_contiguous(), stay_s, &notices, s.unforeseen, now);
        if c.is_some() {
            self.answer_all(a, holds, snap, "rolled_back", log);
        }
        self.changed(c, log);
        self.save(s.full, log);
        self.publish_told();
        orders
    }

    #[allow(clippy::too_many_arguments)] // one scan and the switches it watches
    fn watch_all(&mut self, a: &mut Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>, s: &Scan, kept: &[Watch], log: &mut Vec<(&'static str, String)>) -> Vec<Order> {
        let (dry, acting) = (self.ladder.dry_run(), self.live());
        let mut orders = Vec::new();
        if !dry && !acting {
            return orders;
        }
        for w in s.watches.iter().chain(kept).filter(|w| w.w.open_at <= snap.now) {
            let Some(p) = snap.panes.iter().find(|p| p.sid == w.sid && p.profile == w.from) else { continue };
            // a refused pane is the refusal path's, live or rehearsed: told
            // by it, or by this executor and then taken over
            if handed::refusals(p) || handed::by_hand(p.sid) {
                continue;
            }
            if self.pending.iter().any(|x| x.order.sid == w.sid) || self.landing.iter().any(|x| x.0.sid == w.sid) || self.handed.owns(w.sid) {
                continue;
            }
            let hold = holds.get(&w.sid).copied().unwrap_or_default();
            let (b, attended) = moment(a, p, hold, snap.now);
            let mut watched = w.w;
            // only a notice the session received counts once live
            watched.noticed_at = self.noticed.get(&w.sid).filter(|n| n.to == w.to && (dry || n.sent)).map(|n| n.at);
            let would = exec::decide(&watched, &b);
            let running = timed::running(a, p, hold, b.at);
            if dry {
                self.rehearse(a, p, w, &watched, &b, would, &running, log);
            } else if let Some(o) = self.act(a, p, w, b.at, attended, hold, would, s.lim.fleet_per_day, &running, log) {
                orders.push(o);
            }
        }
        orders
    }

    /// The executor acts: switching is live and the ladder at C or above.
    pub(super) fn live(&self) -> bool {
        self.setting_live && self.ladder.executes().is_some()
    }
}

#[cfg(test)]
#[path = "allocation_exec_tests.rs"]
mod tests;
