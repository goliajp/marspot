//! When the grid's order next changes with nothing but the clock moving.
//!
//! Between passes on inputs only the clock moved, the hours to a
//! renewal, to a pane's earliest switch, to its going back and to a
//! standing window fall at the clock's speed; the six-hour buckets, the
//! horizon and the moments an account empties before it renews stay
//! where they are; a drain cut falls faster than the clock.  Whether the
//! standing plan holds (which cut each window falls on, whether a switch
//! is in time, whether a target admits the pane) turns on comparisons
//! between two of these, so it can change only where two of them meet.

use super::super::standing::Standing;
use super::super::{H2, Input};
use super::{BUCKET_H, Grid, drain_at};
use crate::quota::EPS;

/// A stored window may read up to a second after the cut it was placed on.
const SECOND_H: f64 = 1.0 / 3600.0;

impl Grid {
    /// The first moment after `now` at which two of the quantities the
    /// standing plan's holding depends on meet, given with the second
    /// before it: a moment may come early, never late.
    pub fn next_order_change(&self, input: &Input, standing: &Standing, now: i64) -> Option<i64> {
        let q = self.quantities(input, standing, now);
        let mut first: Option<f64> = None;
        for (k, a) in q.iter().enumerate() {
            for b in &q[k + 1..] {
                if a.1 == b.1 {
                    continue;
                }
                let tau = (a.0 - b.0) / (a.1 - b.1);
                if tau > 0.0 && first.is_none_or(|x| tau < x) {
                    first = Some(tau);
                }
            }
        }
        first.map(|tau| now + ((tau * 3600.0).floor() as i64 - 1).max(1))
    }

    /// Every quantity as `(hours from now, hours it falls an hour)`.
    fn quantities(&self, input: &Input, standing: &Standing, now: i64) -> Vec<(f64, f64)> {
        let mut q: Vec<(f64, f64)> = vec![(0.0, 0.0), (H2, 0.0)];
        q.extend((1..(H2 / BUCKET_H) as usize).map(|k| (k as f64 * BUCKET_H, 0.0)));
        let mean = self.pane_level.iter().sum::<f64>() / self.pane_level.len().max(1) as f64;
        for (j, a) in input.accounts.iter().enumerate() {
            q.extend([a.q.t, a.q.tf].into_iter().filter(|t| *t > 0.0).map(|t| (t, 1.0)));
            // a drain cut exists while the rest at the renewal is above nothing
            if self.level_load[j] > 0.0 {
                q.push(((a.q.r - EPS) / self.level_load[j], 0.0));
            }
            if let Some(at) = drain_at(input, &self.level_load, j, mean) {
                q.push((at, 1.0 + self.level_load[j] / (mean * super::DRAIN_PACE)));
            }
            self.deadlines_of(input, j, &mut q);
        }
        for p in input.panes {
            q.extend([Some(p.earliest_h), p.left.map(|l| l.1)].into_iter().flatten().filter(|h| *h > 0.0).map(|h| (h, 1.0)));
        }
        for s in standing.switches.iter().filter(|s| s.open_at > now) {
            let h = (s.open_at - now) as f64 / 3600.0;
            q.extend([(h, 1.0), (h - SECOND_H, 1.0)]);
        }
        // the dwell after a first switch places the second
        if standing.switches.iter().any(|s| s.order > 0) {
            let d = input.limits.dwell_h;
            let shifted: Vec<(f64, f64)> = q.iter().flat_map(|&(v, s)| [(v + d, s), (v - d, s)]).collect();
            q.extend(shifted);
        }
        q.retain(|x| x.0 >= 0.0);
        q
    }

    /// The moments account `j` empties at the high band and the latest
    /// moments a switch off it averts that: fixed while it empties before
    /// any renewal, falling with the clock once it empties after its
    /// week's renewal, and either between the restricted window's
    /// renewal and the week's.
    fn deadlines_of(&self, input: &Input, j: usize, q: &mut Vec<(f64, f64)>) {
        let d = self.deadline[j];
        if d >= H2 {
            return;
        }
        let a = &input.accounts[j].q;
        let before = |t: f64| t <= 0.0 || t >= d;
        let speeds: &[f64] = match (before(a.t), before(a.tf)) {
            (true, true) => &[0.0],
            (false, _) => &[1.0],
            (true, false) => &[0.0, 1.0],
        };
        let others = (0..input.panes.len()).filter(|&p| self.on[p] != Some(j)).map(|p| self.dead_for(p, j));
        let values: Vec<f64> = [d, self.dead[j]].into_iter().chain(others).collect();
        for &s in speeds {
            q.extend(values.iter().map(|&v| (v, s)));
        }
    }
}
