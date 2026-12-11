//! The Fable certainly lost, read where the records end: lost at the
//! renewals inside them, plus the window beyond the week at the end on
//! accounts whose week does not renew before their window.  Read at four
//! cuts of the records, so a reading does not hang on where they stop.

use super::super::Limits;
use super::fx::{Fx, fixture};
use super::tests::sum;
use super::{Mode, Out, SPENT, run};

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
/// 0 hours early.  The new accounting ties to the old: the loss inside
/// plus the window beyond the week on accounts spent at the end is the
/// lapsed and stranded Fable the bars read today.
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
            let spent: f64 = o.ends.iter().filter(|e| e.week < SPENT).map(|e| e.beyond).sum();
            let (new, old) = (100.0 * (o.lost_inside + spent), sum(&fx, &o).lost());
            if (new - old).abs() > 1e-6 {
                off.push(format!("{name} at -{back_h}h: {new} against {old}"));
            }
        }
    }
    assert!(off.is_empty(), "the new accounting does not tie to the old: {off:?}");
}
