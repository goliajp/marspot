//! A pane refused while a notice of the executor's runs moves once,
//! whether the notice was delivered or is still on its way.  A deadline
//! the plan held back can fall after its account runs out; the refusal
//! path on the main thread then takes the switch over: the same account,
//! the same deadline, the same delivery, no second notice and no word to
//! carry on.  A notice taken over is the refusal path's at once: an
//! executor about to call it off or replace it on the same scan leaves it
//! alone (`untell`).  The executor hears of it on its next scan, drops the
//! notice and any order it gave for the pane, writes a `switch` fact
//! (`handed why=refused`, so that a start does not read the notice back
//! as live) and counts it, so that a refusal the plan counted as
//! foreseen still shows that its switch came late.  A pane its account
//! refused is the refusal path's: the executor neither tells nor
//! switches it (`watch_all`), and neither does it a pane the refusal path
//! told of a move of its own (`refusing`): the two may read a pane's
//! refusal a scan apart.  Nor does it a pane a person placed by hand
//! (`picked`): the pick reaches the executor at once (`picked_now`), and
//! its next scan calls off a notice it sent the pane and drops an order
//! not started (`drop_picked`).

use marspot_term::id_hash::IdMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use super::super::allocation_adapter::Allocation;
use super::super::allocation_inputs::{PaneIn, Snapshot};
use super::{CAP, Exec};

/// A live notice of the executor's, on its way to the session or
/// received, or a switch ordered after one and not started yet.
#[derive(Clone, Debug)]
pub(in crate::plugins::claudecode) struct Told {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub at: i64,
    /// The inbox took the notice; shared, so a notice taken over while
    /// on its way is read as delivered once it is.
    pub delivered: Arc<AtomicBool>,
}

/// The executor's live notices, and `(sid, to, late_s)`: the switches
/// the refusal path took over since the executor's last scan.  One lock
/// for both, so that a notice is either taken over or called off, never
/// both.  `refusing`: the panes the refusal path told of a move.
struct Shared {
    told: Vec<Told>,
    handed: Vec<(u64, u8, i64)>,
    refusing: Vec<u64>,
    picked: Vec<u64>,
}

/// Every notice published (`publish_told`) and every order not started.
const TOLD_CAP: usize = 2 * CAP;

static SHARED: Mutex<Shared> = Mutex::new(Shared { told: Vec::new(), handed: Vec::new(), refusing: Vec::new(), picked: Vec::new() });

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The refusal path takes over the notice pane `sid`, on `from`, was
/// given, with how long after the refusal its switch comes (`late`, from
/// the notice's time); from here the executor cannot call it off.
pub(in crate::plugins::claudecode) fn take_over(sid: u64, from: u8, late: impl FnOnce(i64) -> i64) -> Option<Told> {
    let mut s = shared();
    if s.handed.len() >= CAP {
        return None;
    }
    let i = s.told.iter().position(|t| t.sid == sid && t.from == from)?;
    let t = s.told.remove(i);
    s.told.retain(|x| x.sid != sid);
    s.handed.push((sid, t.to, late(t.at)));
    Some(t)
}

/// The executor is about to call off or replace `sid`'s notice: false
/// when the refusal path took it over first, and then it is left alone.
pub(super) fn untell(sid: u64) -> bool {
    let mut s = shared();
    if s.handed.iter().any(|h| h.0 == sid) {
        return false;
    }
    s.told.retain(|t| t.sid != sid);
    true
}

/// A notice of the executor's just went out: the refusal path sees it
/// before the scan that sent it ends.
pub(in crate::plugins::claudecode) fn tell(t: Told) {
    let mut s = shared();
    if s.handed.iter().any(|h| h.0 == t.sid) {
        return;
    }
    s.told.retain(|x| x.sid != t.sid);
    if s.told.len() >= TOLD_CAP {
        s.told.remove(0);
    }
    s.told.push(t);
}

/// The inbox took `sid`'s published notice (a test pane has no inbox).
#[cfg(test)]
pub(in crate::plugins::claudecode) fn deliver_told(sid: u64) {
    for t in shared().told.iter().filter(|t| t.sid == sid) {
        t.delivered.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The refusal path took `sid`'s notice over and the executor has not
/// heard yet: it neither orders nor tells the pane.
pub(super) fn is_handed(sid: u64) -> bool {
    shared().handed.iter().any(|h| h.0 == sid)
}

/// The panes the refusal path has told of a move of its own, as of its
/// last pass.
pub(in crate::plugins::claudecode) fn refusing(sids: impl Iterator<Item = u64>) {
    let mut s = shared();
    s.refusing.clear();
    s.refusing.extend(sids.take(TOLD_CAP));
}

/// The refusal path just told `sid` of a move: seen before its pass ends.
pub(in crate::plugins::claudecode) fn refusal_told(sid: u64) {
    let mut s = shared();
    if s.refusing.contains(&sid) {
        return;
    }
    if s.refusing.len() >= TOLD_CAP {
        s.refusing.remove(0);
    }
    s.refusing.push(sid);
}

/// The panes a person placed by hand, as of the main thread's last pass.
pub(in crate::plugins::claudecode) fn picked(sids: impl Iterator<Item = u64>) {
    let mut s = shared();
    s.picked.clear();
    s.picked.extend(sids.take(TOLD_CAP));
}

/// A person placed pane `sid` just now: seen before the main thread's
/// pass ends.
pub(in crate::plugins::claudecode) fn picked_now(sid: u64) {
    let mut s = shared();
    if s.picked.contains(&sid) {
        return;
    }
    if s.picked.len() >= TOLD_CAP {
        s.picked.remove(0);
    }
    s.picked.push(sid);
}

/// The panes a person placed by hand, for the plan to hold where they are.
pub(in crate::plugins::claudecode) fn picked_sids() -> Vec<u64> {
    shared().picked.clone()
}

/// Pane `sid` stays where a person put it: never told, never ordered.
pub(super) fn by_hand(sid: u64) -> bool {
    shared().picked.contains(&sid)
}

/// Pane `p` is the refusal path's: out, or told of a move by it.
pub(super) fn refusals(p: &PaneIn) -> bool {
    p.out || shared().refusing.contains(&p.sid)
}

/// The main thread started `sid`'s switch: no longer to be taken over.
pub(super) fn untold(sid: u64) {
    shared().told.retain(|t| t.sid != sid);
}

/// The switches the refusal path took over.
#[derive(Default)]
pub(in crate::plugins::claudecode) struct Handed {
    /// The panes taken over on this scan.
    pub now: Vec<u64>,
    /// `(sid, from, at)`: each pane taken over, until it leaves `from` or
    /// `TAKEN_S` passes; the executor neither watches nor tells it then.
    taken: Vec<(u64, u8, i64)>,
}

/// Long enough for the refusal path's minute, the typing grace and the
/// resume after them.
const TAKEN_S: i64 = 600;

impl Handed {
    pub(super) fn owns(&self, sid: u64) -> bool {
        self.taken.iter().any(|t| t.0 == sid)
    }
}

impl Exec {
    /// Every notice sent, delivered or still on its way, and every order
    /// not started, for the refusal path; none it already took over.
    pub(super) fn publish_told(&self) {
        let mut s = shared();
        s.told.clear();
        if !self.live() {
            return;
        }
        let Shared { told, handed, .. } = &mut *s;
        let free = |sid: &u64| !handed.iter().any(|h| h.0 == *sid);
        let sent = self.noticed.iter().filter(|(sid, n)| n.sent && free(sid));
        told.extend(sent.map(|(sid, n)| Told { sid: *sid, from: n.from, to: n.to, at: n.at, delivered: Arc::clone(&n.delivered) }).take(CAP));
        // `pending` holds at most `CAP` orders: the two fill `TOLD_CAP`
        let ordered = self.pending.iter().filter(|p| free(&p.order.sid));
        let delivered = || Arc::new(AtomicBool::new(true));
        told.extend(ordered.filter_map(|p| Some(Told { sid: p.order.sid, from: p.order.from, to: p.order.to, at: p.order.noticed_at?, delivered: delivered() })).take(CAP));
    }

    /// Each pane a person placed by hand: a notice sent it is called off
    /// with a word to carry on, an order not started is dropped, and the
    /// plan pins the pane.
    pub(super) fn drop_picked(&mut self, a: &mut Allocation, snap: &Snapshot, holds: &IdMap<u64, super::Hold>, log: &mut Vec<(&'static str, String)>) {
        let mut sids: Vec<u64> = self.noticed.keys().copied().chain(self.pending.iter().map(|p| p.order.sid)).filter(|sid| by_hand(*sid)).collect();
        marspot_sort::all(&mut sids);
        sids.dedup();
        for sid in sids.into_iter().filter(|sid| untell(*sid)) {
            let order = self.pending.iter().position(|p| p.order.sid == sid).map(|i| self.pending.remove(i).order);
            let notice = self.noticed.remove(&sid);
            self.cancelled.push(sid);
            let told = match (&notice, order) {
                (Some(n), _) if n.sent => Some(((n.from, n.to), n.heard())),
                (_, Some(o)) if o.noticed_at.is_some() => Some(((o.from, o.to), true)),
                _ => None,
            };
            if let Some((ft, heard)) = told {
                self.tell_carry_on(a, sid, ft, holds, snap, "picked", heard, log);
            }
        }
    }

    /// The switches the refusal path took over since the last scan.
    pub(super) fn take_handed(&mut self, a: &mut Allocation, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) {
        let handed = std::mem::take(&mut shared().handed);
        self.handed.now.clear();
        // without the usage feed no pane is listed, which says nothing of where it is
        let on = |sid: u64, from: u8| snap.feed_at.is_none() || snap.panes.iter().any(|p| p.sid == sid && p.profile == from);
        self.handed.taken.retain(|(sid, from, at)| snap.now - at < TAKEN_S && on(*sid, *from));
        for (sid, to, late_s) in handed {
            let noticed = self.noticed.get(&sid).is_some_and(|n| n.to == to);
            let ordered = self.pending.iter().any(|p| p.order.sid == sid && p.order.to == to);
            if !noticed && !ordered {
                continue;
            }
            let from = self.noticed.remove(&sid).map(|n| n.from).or_else(|| self.pending.iter().find(|p| p.order.sid == sid).map(|p| p.order.from));
            self.pending.retain(|p| p.order.sid != sid);
            self.answered(sid);
            self.handed.now.push(sid);
            if let Some(from) = from.filter(|_| self.handed.taken.len() < CAP) {
                self.handed.taken.push((sid, from, snap.now));
            }
            let pane = snap.panes.iter().find(|p| p.sid == sid);
            let class = pane.map_or(crate::plugins::allocation::Class::Plain, |p| p.class);
            a.event(snap.now, sid, "switch", pane.map(|p| p.profile), class, format!("to=P{to} handed why=refused late_s={late_s}"), log);
        }
    }
}
