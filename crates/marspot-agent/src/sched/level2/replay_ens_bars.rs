//! Each bar of the replay read over the window delays: a reading per
//! seed against a limit from today's rule or a fixed one, at the cuts
//! the bar is read at.  A bar at several cuts passes at every one.

use super::super::super::Limits;
use super::super::cut_tests::CUTS;
use super::{Ens, Row, over};

type Bar = fn(&Ens) -> Vec<Read>;

/// One bar read at one cut: its id and, when the mean is over the
/// limit, what failed.
pub(in super::super) struct Read {
    pub id: String,
    pub failed: Option<String>,
}

/// The bars of `tier`.
pub(in super::super) fn bars(tier: &str) -> Vec<Bar> {
    match tier {
        "steady" => vec![refusals, steady_certain, reserve, steady_proposed_day, steady_488],
        "balanced" => vec![refusals, balanced_certain_95, balanced_certain, reserve, balanced_all_day],
        "full" => vec![refusals, full_certain, reserve, full_counted_day, full_twice],
        "full-hold" => vec![full_certain_10, full_reserve_10],
        _ => panic!("no tier {tier}"),
    }
}

/// `of` over the seeds against `limit` of today's row, at each of `cuts`.
fn read(e: &Ens, id: &str, cuts: &[i64], of: fn(&Row) -> f64, limit: impl Fn(&Row) -> f64) -> Vec<Read> {
    cuts.iter()
        .map(|h| {
            let i = CUTS.iter().position(|c| c == h).expect("a record cut");
            let values: Vec<f64> = e.seeds.iter().map(|s| of(&s[i])).collect();
            Read { id: id.to_string(), failed: over(e.tag, id, *h, &values, limit(&e.today[i])) }
        })
        .collect()
}

/// No more refusals than today's rule, nor than it moved as recorded.
fn refusals(e: &Ens) -> Vec<Read> {
    read(e, &format!("{}-refusals", e.tier), &[0], |r| r.refusals, |t| t.refusals.min(e.refused_today))
}

/// No more Fable certainly lost than today's rule, at every cut.
fn steady_certain(e: &Ens) -> Vec<Read> {
    read(e, "steady-certain", &CUTS, |r| r.certain, |t| t.certain)
}

fn balanced_certain(e: &Ens) -> Vec<Read> {
    read(e, "balanced-certain", &CUTS, |r| r.certain, |t| t.certain)
}

fn full_certain(e: &Ens) -> Vec<Read> {
    read(e, "full-certain", &CUTS, |r| r.certain, |t| t.certain)
}

/// At most 95% of today's Fable certainly lost, at every cut.
fn balanced_certain_95(e: &Ens) -> Vec<Read> {
    read(e, "balanced-certain-95", &CUTS, |r| r.certain, |t| 0.95 * t.certain)
}

/// No more Fable lost for want of the reserve than today's rule, at every cut.
fn reserve(e: &Ens) -> Vec<Read> {
    read(e, &format!("{}-reserve", e.tier), &CUTS, |r| r.reserve, |t| t.reserve)
}

/// Steady proposes at most its fleet's day in any 24 hours, exempt
/// switches not counted.
fn steady_proposed_day(e: &Ens) -> Vec<Read> {
    read(e, "steady-proposed-day", &[0], |r| r.proposed_day, |_| Limits::STEADY.fleet_per_day as f64)
}

/// Full's counted switches a day from the first recorded boundary on.
fn full_counted_day(e: &Ens) -> Vec<Read> {
    read(e, "full-counted-day", &[0], |r| r.counted_day, |_| Limits::FULL.fleet_per_day as f64)
}

/// Balanced's changes of account a day from the first recorded boundary on.
fn balanced_all_day(e: &Ens) -> Vec<Read> {
    read(e, "balanced-all-day", &[0], |r| r.all_day, |_| Limits::BALANCED.fleet_per_day as f64)
}

/// Full changes no pane's account twice within an hour.
fn full_twice(e: &Ens) -> Vec<Read> {
    read(e, "full-twice", &[0], |r| r.within_hour, |_| 0.0)
}

/// Steady's first switch of 488 onto P1 is exempt and before +63 h.
fn steady_488(e: &Ens) -> Vec<Read> {
    read(e, "steady-488", &[0], Row::late_488, |_| 0.0)
}

/// Full with strict protection's waits made certainly loses at most 10
/// Fable points, and at most 10 for want of the reserve, at every cut.
fn full_certain_10(e: &Ens) -> Vec<Read> {
    read(e, "full-certain-10", &CUTS, |r| r.certain, |_| 10.0)
}

fn full_reserve_10(e: &Ens) -> Vec<Read> {
    read(e, "full-reserve-10", &CUTS, |r| r.reserve, |_| 10.0)
}
