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
/// Quantiles both under this are equal (points or seconds).
pub const FLOOR: f64 = 0.01;
pub const QUANTILES: [f64; 3] = [0.1, 0.5, 0.9];
/// A generated quantile equal to a recorded one this near in rank also
/// passes.  Times are recorded in whole seconds, most two apart, so a
/// quantile on the edge of a step jumps a whole step (15% of a 12-second
/// rest is under two seconds) on the smallest change of the share below.
pub const RANK_SLACK: f64 = 0.005;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub what: &'static str,
    /// The recorded quantiles at `q` less and more `RANK_SLACK`.
    pub band: (f64, f64),
    pub q: f64,
    pub recorded: f64,
    pub generated: f64,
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

/// Within `TOLERANCE` of the recorded quantile, or inside `band`.
pub fn pass(recorded: f64, generated: f64, band: (f64, f64)) -> bool {
    let near = (recorded.abs() < FLOOR && generated.abs() < FLOOR) || (generated - recorded).abs() <= TOLERANCE * recorded.abs();
    near || (band.0 <= generated && generated <= band.1)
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
            let at = |q: f64| quantile(&want[k], q).unwrap_or(0.0);
            let (r, g, band) = (at(q), quantile(&got[k], q).unwrap_or(0.0), (at(q - RANK_SLACK), at(q + RANK_SLACK)));
            rows.push(Row { what, band, q, recorded: r, generated: g, pass: pass(r, g, band) });
        }
    }
    rows
}

/// The rows as a table, then `PASS` or `FAIL`.
pub fn table(rows: &[Row]) -> String {
    let mut s = String::from("measure\tq\treplay\tgenerated\tdiff\tband\tresult\n");
    for r in rows {
        let diff = if r.recorded != 0.0 { (r.generated - r.recorded) / r.recorded * 100.0 } else { 0.0 };
        let pass = match (r.pass, (r.generated - r.recorded).abs() <= TOLERANCE * r.recorded.abs()) {
            (false, _) => "FAIL",
            (true, false) if r.recorded.abs() >= FLOOR => "pass(band)",
            _ => "pass",
        };
        s.push_str(&format!("{}\tp{:.0}\t{:.4}\t{:.4}\t{:+.1}%\t{:.4}..{:.4}\t{pass}\n", r.what, r.q * 100.0, r.recorded, r.generated, diff, r.band.0, r.band.1));
    }
    s.push_str(if rows.iter().all(|r| r.pass) { "PASS\n" } else { "FAIL\n" });
    s
}
