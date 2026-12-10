//! Credits beside the fleet: two accounts, each with a week and a credits
//! balance that pays automatically once the week is spent, and two panes
//! whose use is a share of the recorded plain hours.
//!
//! Level 2 plans the fleet's panes only; credit-paid panes keep their own rule
//! under both policies: a pane stays on its account, and moves to the
//! other only when its own week is spent and the other still has week
//! (it stops paying).  So the credits paid are measured, and are the
//! same under both policies by construction.  Shares, balances and
//! renewal times are assumptions; a credits move's rewrite is not priced.

use super::loop_world::WEEK;
use super::oracle_tests::Rng;

/// Each credits pane's share of the recorded plain hours.
const SHARE: [f64; 2] = [0.16, 0.12];
/// Credits at the start, weeks of the account.
const BALANCE: f64 = 0.15;
const RENEW_H: [i64; 2] = [40, 110];

#[derive(Clone)]
pub(super) struct Credits {
    /// Per account: week left, credits left, next renewal.
    acc: [(f64, f64, i64); 2],
    on: [usize; 2],
}

impl Credits {
    pub(super) fn new(seed: u64) -> Credits {
        let mut rng = Rng(seed ^ 0xC0DE_C0DE_5EED_0001);
        let acc = [0, 1].map(|j| (0.3 + 0.7 * rng.next(), BALANCE, RENEW_H[j] * 3600));
        Credits { acc, on: [0, 1] }
    }

    /// One step of `step_s` at plain hours `plain`: returns the credits
    /// paid and the use left unserved.
    pub(super) fn step(&mut self, now: i64, plain: f64, step_s: i64) -> (f64, f64) {
        for a in &mut self.acc {
            if now >= a.2 {
                a.0 = 1.0;
                a.2 += WEEK;
            }
        }
        let (mut paid, mut short) = (0.0, 0.0);
        for k in 0..2 {
            let other = 1 - self.on[k];
            if self.acc[self.on[k]].0 <= 0.0 && self.acc[other].0 > 0.0 {
                self.on[k] = other;
            }
            let need = plain * SHARE[k] * step_s as f64 / 3600.0;
            let a = &mut self.acc[self.on[k]];
            let week = need.min(a.0.max(0.0));
            a.0 -= week;
            let credits = (need - week).min(a.1.max(0.0));
            a.1 -= credits;
            paid += credits;
            short += need - week - credits;
        }
        (paid, short)
    }
}
