//! The world check's verdict: a policy against today's rule, seed by
//! seed on the same demand path, with a bootstrap interval.
//!
//! A world's runs differ from seed to seed far more than two policies
//! differ on one seed: one cell's verdict mostly reads which path the
//! seed drew.  So every seed is run under both policies (the seed fixes
//! the demand), the per-seed differences are resampled over the seeds
//! `RESAMPLES` times from a fixed stream, and the 2.5% and 97.5%
//! quantiles of the resampled means bound the difference.
//!
//! A world passes when the upper bound of the difference is at most
//! zero for `J` either way it is priced, for the Fable window lapsed and for switches a day:
//! the policy is shown to be no worse than today's rule in each.

use super::r#gen::rng::Stream;

pub const RESAMPLES: usize = 10_000;
/// Fewer seeds than this bound nothing at 2.5% a side: a policy no
/// different from today's rule is below it on all of `n` with chance 2⁻ⁿ.
pub const MIN_SEEDS: usize = 6;

/// What the check compares, per run: `J` at the profile's charges and
/// with refusals and switches at their measured costs alone, the Fable
/// window lapsed (points), switches a day.
pub const METRICS: [&str; 4] = ["j", "j_measured", "lapse_f", "switches_day"];
/// One run's `METRICS`.
pub type Row = [f64; METRICS.len()];

/// A difference's mean over the seeds and its interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Diff {
    pub mean: f64,
    pub lo: f64,
    pub hi: f64,
}

/// The paired bootstrap of `d`, one difference per seed; `key` names
/// the stream so each world and metric resamples the same way every run.
pub fn paired(d: &[f64], key: &str) -> Diff {
    let n = d.len();
    let mean = d.iter().sum::<f64>() / n.max(1) as f64;
    if n < 2 {
        return Diff { mean, lo: mean, hi: mean };
    }
    let mut s = Stream::new(key, 0, "bootstrap");
    let mut means: Vec<f64> = (0..RESAMPLES).map(|_| (0..n).map(|_| d[s.below(n)]).sum::<f64>() / n as f64).collect();
    marspot_sort::by(&mut means, f64::total_cmp);
    let at = |q: f64| means[((q * RESAMPLES as f64) as usize).min(RESAMPLES - 1)];
    Diff { mean, lo: at(0.025), hi: at(0.975) }
}

/// One world's verdict on one policy: each metric's difference from
/// today's rule, in `METRICS` order.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub seeds: usize,
    pub diffs: [Diff; METRICS.len()],
}

impl Verdict {
    /// `rows[s]` is seed `s`'s metrics under the policy and under today's rule.
    pub fn of(world: &str, policy: &str, rows: &[(Row, Row)]) -> Verdict {
        let diffs = std::array::from_fn(|m| {
            let d: Vec<f64> = rows.iter().map(|(p, t)| p[m] - t[m]).collect();
            paired(&d, &format!("{world}/{policy}/{}", METRICS[m]))
        });
        Verdict { seeds: rows.len(), diffs }
    }

    /// The metrics whose interval reaches above zero, and `seeds` where
    /// there are too few for an interval.
    pub fn fails(&self) -> Vec<&'static str> {
        let few = (self.seeds < MIN_SEEDS).then_some("seeds");
        METRICS.iter().zip(&self.diffs).filter(|(_, d)| d.hi > 0.0).map(|(m, _)| *m).chain(few).collect()
    }

    pub fn passes(&self) -> bool {
        self.fails().is_empty()
    }
}
