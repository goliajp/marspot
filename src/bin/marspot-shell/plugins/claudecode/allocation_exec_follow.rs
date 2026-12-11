//! Each order followed from the main thread's start to the pane coming
//! back on its target.
//!
//! The main thread reports each switch it starts (`started`).  A switch
//! counts toward `D` once the pane works again on its target within
//! `RESUME_S` after a delivered notice; the rollback conditions read the
//! start and the notice.  An order not started within `ORDER_S` was
//! declined: a session told of it is told to carry on and the plan pins
//! the pane.  While the main thread counts down before an order
//! (`counting`) the order is not declined, and each scan hands it over
//! again so the pass that sees the count run out still has it.

use marspot_term::id_hash::IdMap;
use std::sync::Mutex;

use marspot_agent::sched::level2::exec::NOTICE_S;
use marspot_agent::sched::level2::exec_gate::{Done, RESUME_S};

use super::super::allocation_inputs::Snapshot;
use super::super::allocation_more::Hold;
use super::{CAP, DAY_S, Exec, Pending};

/// An order the main thread has not started in this long was declined.
const ORDER_S: i64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Started {
    sid: u64,
    at: i64,
}

static STARTED: Mutex<Vec<Started>> = Mutex::new(Vec::new());

/// The main thread started the switch of `sid` at `at`.
pub(in crate::plugins::claudecode) fn started(sid: u64, at: i64) {
    super::handed::untold(sid);
    let mut v = STARTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if v.len() < CAP {
        v.push(Started { sid, at });
    }
}

fn take_started() -> Vec<Started> {
    std::mem::take(&mut *STARTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

static COUNTING: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The main thread counts down before the switch of `sid` it was ordered.
pub(in crate::plugins::claudecode) fn counting(sid: u64) {
    let mut v = COUNTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if v.len() < CAP && !v.contains(&sid) {
        v.push(sid);
    }
}

pub(in crate::plugins::claudecode) fn take_counting() -> Vec<u64> {
    std::mem::take(&mut *COUNTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

impl Exec {
    /// Orders the main thread started, landed or declined; the panes it
    /// counts down over, whose orders wait on.
    pub(super) fn follow_pending(&mut self, a: &mut super::super::allocation_adapter::Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>, log: &mut Vec<(&'static str, String)>) -> Vec<u64> {
        let now = snap.now;
        let reports = take_started();
        let counting = take_counting();
        let max = self.max();
        for (o, r) in std::mem::take(&mut self.landing) {
            let landed = snap.panes.iter().any(|p| p.sid == o.sid && p.profile == o.to);
            if landed || now - r.at > RESUME_S {
                self.land(&o, &r, landed.then_some(now), max);
            } else {
                self.landing.push((o, r));
            }
        }
        for x in std::mem::take(&mut self.pending) {
            let bound = snap.panes.iter().find(|p| p.sid == x.order.sid).map(|p| p.profile);
            match reports.iter().find(|r| r.sid == x.order.sid) {
                Some(r) => {
                    let landed = bound == Some(x.order.to);
                    if landed || now - r.at > RESUME_S {
                        self.land(&x.order, r, landed.then_some(now), max);
                    } else if self.landing.len() < CAP {
                        self.landing.push((x.order, *r));
                    }
                }
                // the declining minute runs from the last count seen
                None if counting.contains(&x.order.sid) => self.pending.push(Pending { at: now, ..x }),
                None if now - x.at > ORDER_S && super::handed::untell(x.order.sid) => {
                    if x.order.noticed_at.is_some() {
                        self.tell_carry_on(a, x.order.sid, (x.order.from, x.order.to), holds, snap, "declined", true, log);
                    }
                    self.cancelled.push(x.order.sid);
                    let number = snap.panes.iter().find(|p| p.sid == x.order.sid).map_or(x.order.from, |p| p.number);
                    log.push(("sched.switch.declined", format!("sid={} P{number} → P{} account=P{}", x.order.sid, x.order.to, x.order.from)));
                }
                None => self.pending.push(x),
            }
        }
        self.done.retain(|d| now - d.at < 7 * DAY_S);
        self.counted.retain(|at| now - at < DAY_S);
        self.notices.retain(|n| now - n.0 < DAY_S);
        counting
    }

    /// The orders whose count the main thread was running at the last
    /// pass, handed over again unless this scan ordered them already.
    pub(super) fn recount(&self, counting: &[u64], orders: &mut Vec<super::Order>) {
        let again: Vec<super::Order> = self.pending.iter().filter(|x| counting.contains(&x.order.sid) && orders.iter().all(|o| o.sid != x.order.sid)).map(|x| x.order).collect();
        orders.extend(again);
    }

    fn land(&mut self, o: &super::Order, r: &Started, resumed_at: Option<i64>, max: marspot_agent::sched::level2::ladder::Step) {
        // the notice was delivered and the pane works again on its target
        if resumed_at.is_some() && o.noticed_at.is_some_and(|n| r.at - n >= NOTICE_S) {
            self.ladder.switched(r.at, max);
        }
        if self.done.len() >= CAP {
            self.done.pop_front();
        }
        self.done.push_back(Done { sid: o.sid, at: r.at, resumed_at, noticed_at: o.noticed_at });
        if !o.exempt {
            if self.counted.len() >= CAP {
                self.counted.pop_front();
            }
            self.counted.push_back(r.at);
        }
    }
}
