//! Each order followed from the main thread's start to the pane coming
//! back on its target.
//!
//! The main thread reports each switch it starts (`started`).  A switch
//! counts toward `D` once the pane works again on its target within
//! `RESUME_S` after a delivered notice; the rollback conditions read the
//! start and the notice.  An order not started within `ORDER_S` was
//! declined: a session told of it is told to carry on and the plan pins
//! the pane.

use std::collections::HashMap;
use std::sync::Mutex;

use marspot_agent::sched::level2::exec::NOTICE_S;
use marspot_agent::sched::level2::exec_gate::{Done, RESUME_S};

use super::super::allocation_inputs::Snapshot;
use super::super::allocation_more::Hold;
use super::{CAP, DAY_S, Exec};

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

impl Exec {
    /// Orders the main thread started, landed or declined.
    pub(super) fn follow_pending(&mut self, a: &mut super::super::allocation_adapter::Allocation, snap: &Snapshot, holds: &HashMap<u64, Hold>, log: &mut Vec<(&'static str, String)>) {
        let now = snap.now;
        let reports = take_started();
        let max = self.max();
        for (o, r) in std::mem::take(&mut self.landing) {
            let landed = snap.panes.iter().any(|p| p.sid == o.sid && p.profile == o.to);
            if landed || now - r.at > RESUME_S {
                self.land(o.sid, &r, landed.then_some(now), o.noticed_at, max);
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
                        self.land(x.order.sid, r, landed.then_some(now), x.order.noticed_at, max);
                    } else if self.landing.len() < CAP {
                        self.landing.push((x.order, *r));
                    }
                }
                None if now - x.at > ORDER_S && super::handed::untell(x.order.sid) => {
                    if x.order.noticed_at.is_some() {
                        self.tell_carry_on(a, x.order.sid, (x.order.from, x.order.to), holds, snap, "declined", true, log);
                    }
                    self.cancelled.push(x.order.sid);
                    log.push(("sched.switch.declined", format!("sid={} to=P{}", x.order.sid, x.order.to)));
                }
                None => self.pending.push(x),
            }
        }
        self.done.retain(|d| now - d.at < 7 * DAY_S);
        self.notices.retain(|n| now - n.0 < DAY_S);
    }

    fn land(&mut self, sid: u64, r: &Started, resumed_at: Option<i64>, noticed_at: Option<i64>, max: marspot_agent::sched::level2::ladder::Step) {
        // the notice was delivered and the pane works again on its target
        if resumed_at.is_some() && noticed_at.is_some_and(|n| r.at - n >= NOTICE_S) {
            self.ladder.switched(r.at, max);
        }
        if self.done.len() >= CAP {
            self.done.pop_front();
        }
        self.done.push_back(Done { sid, at: r.at, resumed_at, noticed_at });
    }
}
