//! The world check's rule asked about today's rule against itself: how
//! often it fails a policy no different from today's rule.
//!
//! The same rule on the same demand and the same streams gives the same
//! run, every difference zero, and passes.  So one side is run with a
//! change that says nothing about the policy: the same demand with other
//! reading errors and feed outages (`Spec::noise`), or another seed's
//! demand.  Each repetition is one check on its own seeds.

use super::verdict::{METRICS, Row, Verdict};

/// What the checks of one world came to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub checks: usize,
    /// Checks that failed on any metric.
    pub failed: usize,
    /// Checks that failed on each (`METRICS`).
    pub by: [usize; METRICS.len()],
    /// Checks whose whole interval lay above zero: the copy shown worse.
    pub worse: [usize; METRICS.len()],
    /// Checks whose every difference was zero.
    pub same: [usize; METRICS.len()],
}

impl Tally {
    /// Whether the two sides of every check were the same runs, which a
    /// rule of any kind passes.
    pub fn nothing_differed(&self) -> bool {
        self.same == [self.checks; METRICS.len()]
    }
}

/// `a[s]` against `b[s]`, `seeds` of them a check; a rest too short for a
/// check is left out.
pub fn tally(world: &str, seeds: usize, a: &[Row], b: &[Row]) -> Tally {
    let rows: Vec<(Row, Row)> = a.iter().copied().zip(b.iter().copied()).collect();
    let mut t = Tally::default();
    for (k, r) in rows.chunks_exact(seeds.max(1)).enumerate() {
        let v = Verdict::of(world, &format!("self{k}"), r);
        t.checks += 1;
        t.failed += usize::from(!v.passes());
        for (m, d) in v.diffs.iter().enumerate() {
            t.by[m] += usize::from(d.hi > 0.0);
            t.worse[m] += usize::from(d.lo > 0.0);
            t.same[m] += usize::from(d.lo == 0.0 && d.hi == 0.0);
        }
    }
    t
}

/// `rows` with each check's block taken from the next one: the same runs
/// beside another seed's demand.
pub fn shifted(rows: &[Row], seeds: usize) -> Vec<Row> {
    let mut v = rows.to_vec();
    v.rotate_left(seeds.min(rows.len()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::sim::r#gen::rng::Stream;

    #[test]
    fn sched_sim_self_check_fails_a_copy_that_only_differs_by_chance() {
        let mut s = Stream::new("w", 1, "self");
        let mut row = || std::array::from_fn(|_| s.below(1000) as f64 / 100.0);
        let a: Vec<Row> = (0..40 * 20).map(|_| row()).collect();
        let same = tally("w", 20, &a, &a);
        assert_eq!((same.checks, same.failed, same.same), (40, 0, [40; 4]));
        assert!(same.nothing_differed());
        assert!(tally("w", 20, &a[..20], &shifted(&a[..20], 20)).nothing_differed(), "one check has no other seeds to take");
        let t = tally("w", 20, &a, &shifted(&a, 20));
        assert_eq!(t.checks, 40);
        assert!(t.failed >= 38 && !t.nothing_differed(), "{t:?}");
        // no difference: the bound is above zero nearly always, the whole interval rarely
        assert!(t.by.iter().all(|n| *n >= 33) && t.worse.iter().all(|n| *n <= 6), "{t:?}");
        // a copy better by more than chance passes
        let b: Vec<Row> = a.iter().map(|r| r.map(|x| x + 1.0)).collect();
        assert_eq!(tally("w", 20, &a, &b).failed, 0);
        assert_eq!(tally("w", 20, &a[..19], &b).checks, 0);
    }
}
