//! The refusals a plan is judged by: each one of the last day with
//! whether the plan before it foresaw it, and how many foreseen ones
//! the executor reached only after the refusal.

use marspot_term::id_hash::IdMap;
use std::collections::VecDeque;

use crate::sched::level2::Plan;

const DAY_S: i64 = 86_400;
const CAP: usize = 64;

#[derive(Clone, Debug, Default)]
pub struct Refusals {
    /// When, whether the plan foresaw it, and the pane.
    day: VecDeque<(i64, bool, u64)>,
    /// When a refused pane's switch came after its refusal, a notice
    /// already running: foreseen, but late.
    late: VecDeque<i64>,
    seen: IdMap<u64, i64>,
    /// Panes the last plan foresaw a refusal or held a switch for.
    pub(super) foreseen: Vec<u64>,
    /// Panes refused since the executor last took them.
    now: Vec<u64>,
}

impl Refusals {
    /// The panes' refusals as read at `now` (pane, when it was last
    /// refused), each new one recorded with whether the last plan
    /// foresaw it; `live`: the panes that still exist.  True when one is new.
    pub fn note(&mut self, now: i64, refused: impl Iterator<Item = (u64, i64)>, live: &[u64]) -> bool {
        let mut any = false;
        for (sid, at) in refused {
            if self.seen.get(&sid).is_some_and(|was| *was >= at) {
                continue;
            }
            self.seen.insert(sid, at);
            any = true;
            if self.now.len() < CAP {
                self.now.push(sid);
            }
            if self.day.len() >= CAP {
                self.day.pop_front();
            }
            self.day.push_back((now, self.foreseen.contains(&sid), sid));
        }
        self.seen.retain(|sid, _| live.contains(sid));
        any
    }

    /// The panes `plan` foresees a refusal or holds a switch for.
    pub fn planned(&mut self, plan: &Plan) {
        self.foreseen = plan.refusals.iter().map(|x| x.0).chain(plan.switches.iter().map(|s| s.sid)).collect();
    }

    /// Foreseen and unforeseen refusals of the last day, and the late
    /// ones among the foreseen; older ones are forgotten.
    pub fn of_day(&mut self, now: i64) -> (usize, usize, usize) {
        self.day.retain(|(at, _, _)| now - at < DAY_S);
        let fore = self.day.iter().filter(|x| x.1).count();
        self.late.retain(|at| now - at < DAY_S);
        (fore, self.day.len() - fore, self.late.len())
    }

    /// Refusals of the last day the plan did not foresee.
    pub fn unforeseen(&self, now: i64) -> u32 {
        self.day.iter().filter(|(at, foreseen, _)| !foreseen && now - at < DAY_S).count() as u32
    }

    /// The panes refused since the last call.
    pub fn take_new(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.now)
    }

    /// The executor took over refused panes `handed` at `now`: each whose
    /// refusal was foreseen, as recorded at the refusal and not by a plan
    /// made after it, counts as late.
    pub fn handed<'a>(&mut self, handed: impl Iterator<Item = &'a u64>, now: i64) {
        for sid in handed {
            if !self.day.iter().rev().find(|r| r.2 == *sid).is_some_and(|r| r.1) {
                continue;
            }
            if self.late.len() >= CAP {
                self.late.pop_front();
            }
            self.late.push_back(now);
        }
    }
}
