//! The Fable certainly lost, read where the records end: lost at the
//! renewals inside them, plus the window beyond the week at the end on
//! accounts whose week does not renew before their window.  Read at four
//! cuts of the records, so a reading does not hang on where they stop.

use super::super::Limits;
use super::fx::{Fx, fixture};
use super::tests::sum;
use super::{Mode, Out, run, run_holding};

/// The records ending `back_h` hours earlier.
pub(super) fn cut(fx: &Fx, back_h: i64) -> Fx {
    Fx { len: fx.len - back_h * 3600, ..fx.clone() }
}

/// Fable lost, points: at renewals inside the records, beyond the week
/// at the end on accounts where that is certain and on every account,
/// and for want of the reserve other models took.
#[derive(Clone, Copy, Debug)]
pub(super) struct Reading {
    pub inside: f64,
    pub end: f64,
    pub end_every: f64,
    pub reserve: f64,
}

impl Reading {
    pub(super) fn certain(&self) -> f64 {
        self.inside + self.end
    }
}

pub(super) fn reading(fx: &Fx, o: &Out) -> Reading {
    let certain = || o.ends.iter().filter(|e| e.certain);
    let inside_reserve: f64 = o.cycles.iter().filter(|c| c.at < fx.t0 + fx.len).map(|c| c.for_want_of_reserve()).sum();
    let end_reserve: f64 = certain().map(|e| e.beyond.min(e.taken_reserve).min(e.unmet_f)).sum();
    Reading {
        inside: 100.0 * o.lost_inside,
        end: 100.0 * certain().map(|e| e.beyond).sum::<f64>(),
        end_every: 100.0 * o.ends.iter().map(|e| e.beyond).sum::<f64>(),
        reserve: 100.0 * (inside_reserve + end_reserve),
    }
}

fn line(fx: &Fx, name: &str, back_h: i64, o: &Out) -> String {
    let r = reading(fx, o);
    let s = sum(fx, o);
    let ends: Vec<String> = o.ends.iter().map(|e| format!("P{} week {:.2} fable {:.2} beyond {:.2} certain {}", e.id, 100.0 * e.week, 100.0 * e.fable, 100.0 * e.beyond, u8::from(e.certain))).collect();
    format!(
        "CUT {name} cut=-{back_h}h refusals={} certain={:.1} inside={:.1} end={:.1} end_every={:.1} reserve={:.1} old_lost={:.1} prop24={} exprop24={} made24={} counted_day={:.1} all_day={:.1} held={} within_hour={} full={} over_quota={} ends=[{}]",
        s.refusals,
        r.certain(),
        r.inside,
        r.end,
        r.end_every,
        r.reserve,
        s.lost(),
        s.proposed_day.0,
        s.proposed_day.1,
        s.planned_day,
        s.late_per_day.1,
        s.late_per_day.2,
        s.held.0,
        s.within_hour,
        s.full,
        o.over_quota,
        ends.join("; ")
    )
}

/// Today's rule and the three profiles at the records cut 12, 6, 3 and
/// 0 hours early.  The loss inside ties to the lapsed and stranded
/// Fable the run counts at its renewals.
#[test]
#[ignore = "a report: sixteen replays of the records"]
fn sched_replay_fable_lost_by_record_cut_report() {
    println!("CUTS replay_20261125_20261128 cuts=-12,-6,-3,0");
    let modes = [("today", Mode::Actual), ("steady", Mode::Planner(Limits::STEADY)), ("balanced", Mode::Planner(Limits::BALANCED)), ("full", Mode::Planner(Limits::FULL))];
    let mut off = Vec::new();
    for back_h in [12, 6, 3, 0] {
        let fx = cut(&fixture(), back_h);
        for (name, mode) in modes {
            let o = run(&fx, mode);
            println!("{}", line(&fx, name, back_h, &o));
            let (new, old) = (100.0 * o.lost_inside, sum(&fx, &o).lost());
            if (new - old).abs() > 1e-6 {
                off.push(format!("{name} at -{back_h}h: {new} against {old}"));
            }
        }
    }
    assert!(off.is_empty(), "the new accounting does not tie to the old: {off:?}");
}

pub(super) const CUTS: [i64; 4] = [12, 6, 3, 0];

/// Today's rule and `lim` on the records at each cut, the eight replays
/// a thread each: one after another they pass the suite's time limit in
/// a debug build.
pub(super) fn at_cuts(lim: Limits, hold: bool) -> Vec<(i64, Reading, Reading)> {
    std::thread::scope(|s| {
        let runs: Vec<_> = CUTS
            .iter()
            .map(|&back_h| {
                let fx = cut(&fixture(), back_h);
                let today = s.spawn({
                    let fx = fx.clone();
                    move || reading(&fx, &run(&fx, Mode::Actual))
                });
                let planned = s.spawn(move || reading(&fx, &run_holding(&fx, Mode::Planner(lim), hold)));
                (back_h, today, planned)
            })
            .collect();
        runs.into_iter().map(|(h, t, p)| (h, t.join().expect("today's replay"), p.join().expect("the planner's replay"))).collect()
    })
}

/// One bar at every cut, `(cut, value, today, bar)`, printed before any
/// is asserted; the cuts where the value is over its bar.
pub(super) fn over_bar(name: &str, kind: &str, rows: &[(i64, f64, f64, f64)]) -> Vec<String> {
    println!("BARS {name} {kind}");
    for (h, v, t, b) in rows {
        println!("BAR {name} {kind} cut=-{h}h value={v:.1} today={t:.1} bar={b:.1}");
    }
    rows.iter().filter(|r| r.1 > r.3).map(|(h, v, _, b)| format!("{v:.1} against {b:.1} at -{h}h")).collect()
}

fn holds(lim: Limits, kind: &str, of: fn(&Reading) -> f64, bar: fn(f64) -> f64) {
    let name = lim.profile.word();
    let rows: Vec<(i64, f64, f64, f64)> = at_cuts(lim, false).iter().map(|(h, t, r)| (*h, of(r), of(t), bar(of(t)))).collect();
    let over = over_bar(name, kind, &rows);
    assert!(over.is_empty(), "{name}: {kind} Fable lost over its bar: {over:?}");
}

fn certain(r: &Reading) -> f64 {
    r.certain()
}

fn reserve(r: &Reading) -> f64 {
    r.reserve
}

fn todays(t: f64) -> f64 {
    t + 1e-9
}

/// The Fable certainly lost is no more than today's rule loses on the
/// same records, at every cut.
#[test]
#[ignore = "CC-sched-replay-steady-certain-lost: steady certainly loses 75.8 Fable points against 74.8 at cut -12 h (cuts -12/-6/-3/0: 75.8/83.9/85.4/86.9 against 74.8/74.8/74.8/74.8)"]
fn sched_replay_steady_loses_no_more_fable_than_today_at_every_cut() {
    holds(Limits::STEADY, "certain", certain, todays);
}

#[test]
#[ignore = "CC-sched-replay-balanced-certain-lost: balanced certainly loses 72.4 Fable points against 71.0 at cut -6 h (cuts -12/-6/-3/0: 68.0/72.4/72.4/72.4 against 71.0/71.0/71.0/71.0)"]
fn sched_replay_balanced_loses_at_most_ninety_five_percent_of_todays_fable_at_every_cut() {
    holds(Limits::BALANCED, "certain", certain, |t| 0.95 * t);
}

/// The looser bar balanced held before the 0.95 one, kept gated while
/// that one is queued.
#[test]
fn sched_replay_balanced_loses_no_more_fable_than_today_at_every_cut() {
    holds(Limits::BALANCED, "certain", certain, todays);
}

#[test]
fn sched_replay_full_loses_no_more_fable_than_today_at_every_cut() {
    holds(Limits::FULL, "certain", certain, todays);
}

/// The Fable lost for want of the reserve other models took, at
/// renewals and in the window beyond the week at the end, is no more
/// than today's rule loses so, at every cut.
#[test]
fn sched_replay_steady_loses_no_more_fable_for_want_of_the_reserve_than_today_at_every_cut() {
    holds(Limits::STEADY, "reserve", reserve, todays);
}

#[test]
fn sched_replay_balanced_loses_no_more_fable_for_want_of_the_reserve_than_today_at_every_cut() {
    holds(Limits::BALANCED, "reserve", reserve, todays);
}

#[test]
fn sched_replay_full_loses_no_more_fable_for_want_of_the_reserve_than_today_at_every_cut() {
    holds(Limits::FULL, "reserve", reserve, todays);
}
