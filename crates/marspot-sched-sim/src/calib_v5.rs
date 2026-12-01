//! `sched-sim run --calib`: what the run realized over the day after
//! each time v5 was read (`sim.v5.eval`) or a move made (`sim.value`),
//! set beside what v5 predicted then.
//!
//! One `real` line per such moment: the demand the windowed panes asked
//! over the next day (`[Fable, other]` weeks), the demand that went
//! short, the refusals and the switches the run made in that day.

use marspot_agent::sched::sim::script::{Quota, Script};
use marspot_agent::sched::sim::Outcome;

const DAY_S: i64 = 86_400;
const BIN_S: i64 = 300;

/// The demand the windowed panes ask from `t0` to `t1`.
fn demand(s: &Script, t0: i64, t1: i64) -> [f64; 2] {
    let mut d = [0.0; 2];
    for p in s.panes.iter().filter(|p| p.quota == Quota::Window) {
        for t in &p.turns {
            let h = (t.until.min(t1) - t.at.max(t0)).max(0) as f64 / 3600.0;
            d[0] += t.rate[0] * h;
            d[1] += t.rate[1] * h;
        }
    }
    d
}

pub fn lines(s: &Script, o: &Outcome) -> String {
    let mut out = String::new();
    for (t, tag, line) in o.log.iter().filter(|l| l.1 == "sim.v5.eval" || l.1 == "sim.value") {
        let (t0, t1) = (*t, *t + DAY_S);
        let d = demand(s, t0, t1);
        let bins = o.short.get((t0 / BIN_S) as usize..((t1 / BIN_S) as usize).min(o.short.len())).unwrap_or(&[]);
        let short = bins.iter().fold([0.0; 2], |a, x| [a[0] + x[0], a[1] + x[1]]);
        let within = |tag: &str| o.log.iter().filter(|l| l.1 == tag && l.0 >= t0 && l.0 < t1).count();
        let kind = if *tag == "sim.value" { "move" } else { "eval" };
        out.push_str(&format!(
            "real t={t} {kind} demand={:.5},{:.5} short={:.5},{:.5} refusals={} switches={} | {line}\n",
            d[0],
            d[1],
            short[0],
            short[1],
            within("sim.refused"),
            within("sim.switch"),
        ));
    }
    out
}
