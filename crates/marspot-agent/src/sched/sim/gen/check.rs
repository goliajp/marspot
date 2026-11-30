//! The generated load set against the trace it was fitted from: over
//! the same span, the fleet's Claude points per hour and the turn and
//! rest lengths, at the 10th, 50th and 90th percentiles, measured the
//! same way on both (the generated lines are read back as a trace).

use std::collections::BTreeMap;

use super::fit::{Fit, span};
use super::generate::generate_span;
use super::line::records;
use super::panes::{HOUR, hour_of, turn_rest};
use super::sample::quantile;
use crate::sched::sim::world::World;

/// Within this share of the recorded quantile is a pass.
pub const TOLERANCE: f64 = 0.15;
pub const QUANTILES: [f64; 3] = [0.1, 0.5, 0.9];
/// A duration also passes this many seconds away: lengths are recorded
/// in whole seconds, so on a short turn or rest one step of a quantile
/// is more than 15% of it.
pub const DURATION_STEP_S: f64 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub what: &'static str,
    pub q: f64,
    pub recorded: f64,
    pub generated: f64,
    /// The largest difference that passes.
    pub allowed: f64,
    pub pass: bool,
}

/// The measures of one trace: fleet points per hour over [start, end),
/// turn lengths, rest lengths.
pub fn measures(text: &str, start: i64, end: i64) -> [Vec<f64>; 3] {
    let recs = records(text);
    let mut hours: BTreeMap<i64, f64> = (hour_of(start)..end).step_by(HOUR as usize).map(|h| (h, 0.0)).collect();
    for r in recs.iter().filter(|r| r.kind == "use" && r.get("agent") == Some("claude")) {
        if let Some(h) = hours.get_mut(&hour_of(r.at)) {
            *h += r.num("pts").unwrap_or(0.0);
        }
    }
    let (turns, rests) = turn_rest(&recs, "claude");
    [hours.into_values().collect(), turns, rests]
}

/// The difference from `recorded` that still passes: `TOLERANCE` of it,
/// and for durations at least `DURATION_STEP_S`.
pub fn allowed(what: &str, recorded: f64) -> f64 {
    let share = TOLERANCE * recorded.abs();
    if what == "fleet_pts_per_hour" { share } else { share.max(DURATION_STEP_S) }
}

/// The check over `seeds` seeds of `world`, pooled.
pub fn check(text: &str, fit: &Fit, world: &World, seeds: u64) -> Vec<Row> {
    let (start, end) = span(&records(text)).unwrap_or((fit.start, fit.end));
    let mut want = measures(text, start, end);
    let mut got: [Vec<f64>; 3] = Default::default();
    for seed in 0..seeds {
        let lines: String = generate_span(fit, world, seed, start, end).into_iter().map(|l| l.1).collect();
        for (all, one) in got.iter_mut().zip(measures(&lines, start, end)) {
            all.extend(one);
        }
    }
    let mut rows = Vec::new();
    for (k, what) in ["fleet_pts_per_hour", "turn_s", "rest_s"].into_iter().enumerate() {
        for v in [&mut want[k], &mut got[k]] {
            marspot_sort::by(v, |a, b| a.total_cmp(b));
        }
        for q in QUANTILES {
            let (r, g) = (quantile(&want[k], q).unwrap_or(0.0), quantile(&got[k], q).unwrap_or(0.0));
            let allowed = allowed(what, r);
            rows.push(Row { what, q, recorded: r, generated: g, allowed, pass: (g - r).abs() <= allowed });
        }
    }
    rows
}

/// The rows as a table, then `PASS` or `FAIL`.
pub fn table(rows: &[Row]) -> String {
    let mut s = String::from("# fleet_pts_per_hour counts Claude panes only: Codex use is recorded in tokens, not points\n");
    s.push_str("measure\tq\treplay\tgenerated\tdiff\tallowed\tresult\n");
    for r in rows {
        let diff = if r.recorded != 0.0 { (r.generated - r.recorded) / r.recorded * 100.0 } else { 0.0 };
        let pass = if r.pass { "pass" } else { "FAIL" };
        s.push_str(&format!("{}\tp{:.0}\t{:.4}\t{:.4}\t{:+.1}%\t±{:.4}\t{pass}\n", r.what, r.q * 100.0, r.recorded, r.generated, diff, r.allowed));
    }
    s.push_str(if rows.iter().all(|r| r.pass) { "PASS\n" } else { "FAIL\n" });
    s
}
