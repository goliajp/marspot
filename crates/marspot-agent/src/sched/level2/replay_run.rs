//! One run of the replay, read where the records end or at earlier cuts
//! of them: a run cut `h` hours early is the first part of the full run,
//! so one run gives every cut.

use std::collections::BTreeMap;

use super::super::Limits;
use super::super::exec::NOTICE_S;
use super::super::standing_delay::Delay;
use super::fx::Fx;
use super::{Acc, Mode, Out, USAGE_SCALE, W};
use crate::sched::drive::Planner;
use crate::sched::drive::classes::Classes;
use crate::sched::forecast::Facts;

pub(in super::super) fn run(fx: &Fx, mode: Mode) -> Out {
    run_holding(fx, mode, false)
}

/// `run`, new and refused panes placed by price.
#[cfg(test)]
pub(in super::super) fn run_priced(fx: &Fx, mode: Mode) -> Out {
    run_with(fx, mode, false, true)
}

/// `run`, with strict protection's waits made, not only rehearsed.
pub(in super::super) fn run_holding(fx: &Fx, mode: Mode, hold: bool) -> Out {
    run_with(fx, mode, hold, false)
}

fn run_with(fx: &Fx, mode: Mode, hold: bool, priced: bool) -> Out {
    drive(fx, mode, hold, priced, None, &[0]).pop().expect("one cut")
}

/// One run, its windows opening `delay` late under the planner, read
/// at the records cut each of `backs` hours early, in that order.
pub(in super::super) fn run_cuts(fx: &Fx, mode: Mode, hold: bool, delay: Option<Delay>, backs: &[i64]) -> Vec<Out> {
    drive(fx, mode, hold, false, delay, backs)
}

fn drive(fx: &Fx, mode: Mode, hold: bool, priced: bool, delay: Option<Delay>, backs: &[i64]) -> Vec<Out> {
    let accs = fx.start.iter().map(|&(id, r, f, renew, renew_f)| Acc::new(id, r, f, renew, renew_f)).collect();
    let mut w = W { mode, accs, panes: BTreeMap::new(), gone: BTreeMap::new(), went: false, out: Out::default(), planner: Planner::default(), refused: false, table: None, watch: Vec::new(), facts: Facts::default(), forecast: None, forecast_hour: None, hours: BTreeMap::new(), classes: Classes::default(), slopes: BTreeMap::new(), waits: Vec::new(), hold, stuck: false, priced, delay };
    w.planner = w.fresh_planner();
    let mut cuts: Vec<Option<Out>> = vec![None; backs.len()];
    let mut next = 0;
    for k in 0..fx.len / fx.step {
        // a run cut here would have stopped before this step's renewals
        for (i, back) in backs.iter().enumerate() {
            if *back > 0 && k == (fx.len - back * 3600) / fx.step {
                cuts[i] = Some(Out { ends: w.ends(), ..w.out.clone() });
            }
        }
        let now = fx.t0 + k * fx.step;
        w.renew(now);
        // today's rule ran the planner in shadow: its level 1 still says what Fable was to use
        w.pass(now, if let Mode::Planner(lim) = mode { lim } else { Limits::STEADY });
        // the shell scans every few seconds: a window found open is told
        // now and its switch made when the notice's time is over
        if let Mode::Planner(lim) = mode {
            w.execute(now, &lim);
            w.execute(now + NOTICE_S, &lim);
        }
        while next < fx.events.len() && fx.events[next].0 < now + fx.step {
            let (at, ev) = fx.events[next];
            w.event(at, ev);
            next += 1;
        }
        for &(sid, class, amount, ctx) in fx.usage.get(&k).map_or(&[][..], Vec::as_slice) {
            w.use_(now, sid, class, amount * USAGE_SCALE, ctx);
        }
    }
    w.close();
    let mut whole = Some(w.out);
    backs.iter().zip(cuts).map(|(back, c)| if *back > 0 { c.expect("the cut is a step of the run") } else { whole.take().expect("the whole run read once") }).collect()
}

#[cfg(test)]
mod tests {
    use super::super::super::Limits;
    use super::super::cut_tests::{CUTS, cut};
    use super::super::fx::fixture;
    use super::super::super::loop_streams::fan;
    use super::*;

    /// A run read at each record cut is the run of the records cut there,
    /// and today's rule moves no window however late they open.
    #[test]
    fn sched_replay_one_run_read_at_every_cut_is_a_run_of_each_cut() {
        let fx = fixture();
        let mode = Mode::Planner(Limits::STEADY);
        let fx = &fx;
        let mut jobs: Vec<fan::Job<'_, Vec<Out>>> = vec![Box::new(move || run_cuts(fx, mode, false, None, &CUTS))];
        jobs.extend(CUTS.iter().map(|&h| Box::new(move || vec![run(&cut(&fixture(), h), mode)]) as fan::Job<'_, Vec<Out>>));
        jobs.push(Box::new(move || vec![run(fx, Mode::Actual)]));
        jobs.push(Box::new(move || run_cuts(fx, Mode::Actual, false, Some(Delay { seed: 7, span_s: 10 }), &[0])));
        let mut all = fan::jobs(jobs);
        let (late, actual) = (all.pop().expect("today, late"), all.pop().expect("today").remove(0));
        let whole = all.remove(0);
        let each: Vec<Out> = all.into_iter().flatten().collect();
        for ((h, a), b) in CUTS.iter().zip(&whole).zip(&each) {
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "cut -{h}h");
        }
        assert_eq!(format!("{:?}", late[0]), format!("{actual:?}"));
    }
}
