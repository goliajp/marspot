//! When the grid's order next changes with nothing but the clock moving.
//!
//! Between passes on inputs only the clock moved, the hours to a
//! renewal, to a pane's earliest switch, to its going back and to a
//! standing window fall at the clock's speed; the six-hour buckets, the
//! horizon and the moments an account empties before it renews stay
//! where they are; a drain cut falls faster than the clock.  Whether the
//! standing plan holds (which cut each window falls on, whether a switch
//! is in time, whether a target admits the pane) and what its switches
//! read (whether one averts a refusal within `EXEMPT_H`, the kind of
//! boundary a window is expected at) turn on comparisons between two of
//! these, so they can change only where two of them meet.

use super::super::standing::Standing;
use super::super::window::{CLEAN_CHANCE, NOTICE_LEAD_H};
use super::super::{EXEMPT_H, H2, Input};
use super::{BUCKET_H, Grid, drain_at};
use crate::quota::EPS;

/// A stored window may read up to a second after the cut it was placed on.
const SECOND_H: f64 = 1.0 / 3600.0;

/// The quantities of the last pass and where each speed's run of them
/// starts, kept between passes so a pass allocates nothing once warm.
#[derive(Clone, Debug, Default)]
pub struct OrderScratch {
    q: Vec<(f64, f64)>,
    runs: Vec<usize>,
}

impl Grid {
    /// The first moment after `now` at which two of the quantities the
    /// standing plan's holding depends on meet, given with the second
    /// before it: a moment may come early, never late.
    pub fn next_order_change(&self, input: &Input, standing: &Standing, now: i64, s: &mut OrderScratch) -> Option<i64> {
        self.quantities(input, standing, now, &mut s.q);
        first_meeting(&mut s.q, &mut s.runs).map(|tau| now + ((tau * 3600.0).floor() as i64 - 1).max(1))
    }

    /// Every quantity as `(hours from now, hours it falls an hour)`.
    fn quantities(&self, input: &Input, standing: &Standing, now: i64, q: &mut Vec<(f64, f64)>) {
        q.clear();
        q.extend([(0.0, 0.0), (H2, 0.0)]);
        q.extend((1..(H2 / BUCKET_H) as usize).map(|k| (k as f64 * BUCKET_H, 0.0)));
        // a window ending at the horizon changes kind where a cut meets
        // the horizon less a kind's lead
        self.leads(input, H2, &[0.0], q);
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
            // an account that empties after its renewal, past the horizon
            // now, enters it as the renewal comes nearer
            if let Some(b) = self.beyond[j] {
                q.push((b, 1.0));
            }
            self.deadlines_of(input, j, q);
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
            let (d, n) = (input.limits.dwell_h, q.len());
            for k in 0..n {
                let (v, s) = q[k];
                q.extend([(v + d, s), (v - d, s)]);
            }
        }
        q.retain(|x| x.0 >= 0.0);
    }

    /// The moments account `j` empties at the high band, the latest
    /// moments a switch off it averts that, and the moments a switch off
    /// it stops or starts averting a refusal within `EXEMPT_H` or changes
    /// kind: fixed while it empties before any renewal, falling with the
    /// clock once it empties after its week's renewal, and either between
    /// the restricted window's renewal and the week's.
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
        for v in [d, self.dead[j], d - EXEMPT_H].into_iter().chain(others) {
            q.extend(speeds.iter().map(|&s| (v, s)));
        }
        self.leads(input, d, speeds, q);
    }

    /// `end` less each lead at which a window closing at `end` changes
    /// kind, at each of `speeds`: the five-minute notice's, and each
    /// pane's lead to a clean rest at the stopping rule's chance.
    fn leads(&self, input: &Input, end: f64, speeds: &[f64], q: &mut Vec<(f64, f64)>) {
        let clean = input.panes.iter().filter(|p| p.clean_per_h > 0.0).map(|p| -crate::detmath::ln(1.0 - CLEAN_CHANCE) / p.clean_per_h);
        for lead in std::iter::once(NOTICE_LEAD_H).chain(clean) {
            q.extend(speeds.iter().map(|&s| (end - lead, s)));
        }
    }
}

/// The least positive time at which two of `q` meet, `(value, speed)`:
/// only quantities of different speeds meet, and of two speeds the
/// faster meets the slower only from above, so each speed's run is
/// merged once with each slower run, the nearest value below each value.
fn first_meeting(q: &mut Vec<(f64, f64)>, runs: &mut Vec<usize>) -> Option<f64> {
    // the order of this pass's quantities, sorted in place
    q.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    // many panes share a lead or a deadline: one of each is enough
    q.dedup();
    runs.clear();
    runs.extend((0..q.len()).filter(|&k| k == 0 || q[k].1 != q[k - 1].1));
    runs.push(q.len());
    let mut first: Option<f64> = None;
    for slow in 0..runs.len() - 1 {
        let b = &q[runs[slow]..runs[slow + 1]];
        for fast in slow + 1..runs.len() - 1 {
            let a = &q[runs[fast]..runs[fast + 1]];
            let gap = a[0].1 - b[0].1;
            let mut k = 0;
            for &(x, _) in a {
                while k < b.len() && b[k].0 < x {
                    k += 1;
                }
                if k > 0 {
                    let tau = (x - b[k - 1].0) / gap;
                    if first.is_none_or(|f| tau < f) {
                        first = Some(tau);
                    }
                }
            }
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use super::first_meeting;

    /// Every pair of different speeds, as the planner first worked it out.
    fn pairs(q: &[(f64, f64)]) -> Option<f64> {
        let mut first: Option<f64> = None;
        for (k, a) in q.iter().enumerate() {
            for b in &q[k + 1..] {
                if a.1 != b.1 {
                    let tau = (a.0 - b.0) / (a.1 - b.1);
                    if tau > 0.0 && first.is_none_or(|x| tau < x) {
                        first = Some(tau);
                    }
                }
            }
        }
        first
    }

    #[test]
    fn sched_level2_order_merging_runs_by_speed_meets_where_every_pair_does() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut runs = Vec::new();
        for n in [0, 1, 2, 5, 40, 300] {
            let mut q: Vec<(f64, f64)> = (0..n).map(|_| ((next() * 48.0 * 64.0).round() / 64.0, [0.0, 1.0, 1.7, 2.25][(next() * 4.0) as usize])).collect();
            let want = pairs(&q);
            assert_eq!(first_meeting(&mut q, &mut runs), want, "{n} quantities");
        }
    }
}
