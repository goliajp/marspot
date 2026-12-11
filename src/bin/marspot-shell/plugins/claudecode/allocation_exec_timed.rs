//! What a timed restart needs besides the rule: each notice's delivery
//! kept as a fact of its own, the notices sent before a start read back
//! with their delivery so that their switch still comes at the first
//! deadline with no second notice, and what was running in a pane at
//! the moment of a switch, so that what the switch cost is measured.
//!
//! A notice read back after a start keeps its switch while the plan
//! rebuilt since holds nothing for its pane, and leaves it to the plan's
//! window when that window is open and goes to the same account; any
//! other plan for the pane calls it off.  The session was told it moves:
//! it is moved at the deadline or told to carry on.  Until the pane's switch is
//! made or called off, the plan is told not to call its window missed
//! before the notice's minute and the typing grace are over.

use marspot_term::id_hash::IdMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use marspot_agent::sched::drive::notices::{self, Kept};
use marspot_agent::sched::level2::exec_gate::NOTICE_ANSWER_S;

use super::super::allocation_adapter::Allocation;
use super::super::allocation_inputs::{PaneIn, Snapshot};
use super::super::allocation_more::Hold;
use super::super::allocation_turns::Open;
use super::{CAP, Exec, Watch};

#[derive(Clone, Debug)]
pub(super) struct Noticed {
    pub from: u8,
    pub to: u8,
    pub at: i64,
    /// Sent to the session, not only rehearsed.
    pub sent: bool,
    /// The inbox took it.
    pub delivered: Arc<AtomicBool>,
    /// Its `delivered` fact is written.
    pub logged: bool,
    /// Read back after a start: it keeps its switch without the plan.
    pub kept: bool,
    /// Its switch averts a refusal: the fleet's daily limit does not count it.
    pub exempt: bool,
}

impl Noticed {
    pub(super) fn new(from: u8, to: u8, at: i64, sent: bool) -> Noticed {
        Noticed { from, to, at, sent, delivered: Arc::default(), logged: false, kept: false, exempt: false }
    }

    /// The session received it.
    pub(super) fn heard(&self) -> bool {
        self.sent && self.delivered.load(Ordering::Relaxed)
    }
}

/// `tasks=<n>/oldest_s=<s|->/child=<0|1|->/helpers=<0|1>/turn=<0|1>`:
/// the background tasks of the transcript and the age of the oldest,
/// a process under claude (`-` unread), helpers, a turn running.
pub(super) fn running(a: &Allocation, p: &PaneIn, hold: Hold, now: i64) -> String {
    let o = open(a, p, hold, now);
    let (tasks, oldest) = (o.tasks, o.oldest_s);
    let child = hold.child.map_or("-", |c| if c { "1" } else { "0" });
    format!("tasks={tasks}/oldest_s={}/child={child}/helpers={}/turn={}", oldest.map_or("-".to_string(), |s| s.to_string()), u8::from(hold.helpers), u8::from(!p.resting))
}

fn open(a: &Allocation, p: &PaneIn, hold: Hold, now: i64) -> Open {
    p.transcript.as_deref().map(|t| a.open_of(t, hold.child.unwrap_or(true), now)).unwrap_or_default()
}

/// Each pane's background tasks at the last scan and the scan's time,
/// for the main thread to log with its moves.
static OPEN: Mutex<Vec<(u64, Open, i64)>> = Mutex::new(Vec::new());

pub(in crate::plugins::claudecode) fn publish_open(a: &Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>) {
    let v = snap.panes.iter().take(CAP).map(|p| (p.sid, open(a, p, holds.get(&p.sid).copied().unwrap_or_default(), snap.now), snap.now));
    *OPEN.lock().unwrap_or_else(PoisonError::into_inner) = v.collect();
}

/// Pane `sid`'s background tasks at the last scan, the oldest one's age
/// taken at `now`; `None` when the last scan did not list it.
pub(in crate::plugins::claudecode) fn open_at(sid: u64, now: i64) -> Option<Open> {
    let v = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    v.iter().find(|e| e.0 == sid).map(|(_, o, at)| Open { oldest_s: o.oldest_s.map(|s| s + (now - at).max(0)), ..*o })
}

/// `tasks=<n>/oldest_s=<s|->` of pane `sid` at the last scan, `-` unread.
pub(in crate::plugins::claudecode) fn open_word(sid: u64) -> String {
    let v = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    match v.iter().find(|e| e.0 == sid) {
        Some((_, o, _)) => format!("tasks={}/oldest_s={}", o.tasks, o.oldest_s.map_or("-".to_string(), |s| s.to_string())),
        None => "tasks=-/oldest_s=-".to_string(),
    }
}

/// The `to=P<n>` a fact's detail starts with.
fn to_of(detail: &str) -> Option<u8> {
    detail.strip_prefix("to=P")?.split(' ').next()?.parse().ok()
}

impl Exec {
    /// The notices of the last `NOTICE_ANSWER_S` and a minute more that
    /// no switch fact followed, once, on the first scan after a start,
    /// each delivered only if its `delivered` fact was written.
    pub(super) fn seed_told(&mut self, a: &Allocation, now: i64) {
        if self.told_seeded {
            return;
        }
        self.told_seeded = true;
        let mut open: Vec<(u64, Noticed)> = Vec::new();
        for e in a.events.read_since(now - NOTICE_ANSWER_S - 60, now) {
            let to = to_of(&e.detail);
            match (e.kind.as_str(), e.profile, to) {
                ("told", Some(from), Some(to)) => {
                    open.retain(|(s, _)| *s != e.sid);
                    open.push((e.sid, Noticed { sent: true, logged: true, kept: true, ..Noticed::new(from, to, e.at, true) }));
                }
                ("delivered", _, Some(to)) => {
                    for (_, n) in open.iter_mut().filter(|(s, n)| *s == e.sid && n.to == to) {
                        n.delivered.store(true, Ordering::Relaxed);
                    }
                }
                ("switch", _, _) => open.retain(|(s, _)| *s != e.sid),
                _ => {}
            }
        }
        for (sid, n) in open.into_iter().take(CAP) {
            if self.notices.len() >= CAP {
                self.notices.pop_front();
            }
            self.notices.push_back((n.at, false, sid));
            self.noticed.insert(sid, n);
        }
    }

    /// A `delivered` fact for each notice the inbox took since the last
    /// scan, so that a start reads its delivery back.
    pub(super) fn note_delivered(&mut self, a: &mut Allocation, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) {
        let mut sids: Vec<u64> = self.noticed.iter().filter(|(_, n)| n.sent && !n.logged && n.delivered.load(Ordering::Relaxed)).map(|(s, _)| *s).collect();
        marspot_sort::all(&mut sids);
        for sid in sids {
            let Some(n) = self.noticed.get_mut(&sid) else { continue };
            n.logged = true;
            let (from, to, at) = (n.from, n.to, n.at);
            let class = snap.panes.iter().find(|p| p.sid == sid).map_or(crate::plugins::allocation::Class::Plain, |p| p.class);
            a.event(snap.now, sid, "delivered", Some(from), class, format!("to=P{to} told_at={at}"), log);
        }
    }

    /// The switches of notices read back after a start, by what this
    /// pass's plan holds for their pane: nothing, and the notice keeps its
    /// switch; an open window to the same account, and that window carries
    /// it; anything else (another account, a window not open yet), and the
    /// switch is called off as `no_longer_planned`.
    pub(super) fn kept_watches(&mut self, a: &mut Allocation, watches: &[Watch], holds: &IdMap<u64, Hold>, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) -> Vec<Watch> {
        let mut v = Vec::new();
        let mut off = Vec::new();
        for (sid, n) in self.noticed.iter_mut().filter(|(_, n)| n.kept && n.sent) {
            match notices::kept(*sid, n.from, n.to, n.at, watches, snap.now) {
                Kept::Alone(w) => v.push(w),
                Kept::Carried => n.kept = false,
                // a pane the refusal path holds is left to it
                Kept::Off if !snap.panes.iter().any(|p| p.sid == *sid && super::handed::refusals(p)) => off.push((*sid, n.from, n.to, n.heard())),
                Kept::Off => {}
            }
        }
        marspot_sort::all(&mut off);
        for (sid, from, to, heard) in off.into_iter().filter(|o| super::handed::untell(o.0)) {
            self.noticed.remove(&sid);
            self.tell_carry_on(a, sid, (from, to), holds, snap, "no_longer_planned", heard, log);
        }
        marspot_sort::by_key(&mut v, |w| w.sid);
        v
    }

    /// `(sid, to, until)`: each pane told of a switch, or in the dry run
    /// rehearsed as told, and when the notice's minute and the typing
    /// grace are over; the plan must not call its window missed before
    /// then.
    pub(in crate::plugins::claudecode) fn told_until(&self) -> Vec<(u64, u8, i64)> {
        let dry = self.ladder.dry_run();
        self.noticed.iter().filter(|(_, n)| n.sent || dry).map(|(sid, n)| (*sid, n.to, notices::until(n.at))).collect()
    }
}
