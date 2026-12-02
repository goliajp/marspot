//! The made-up stranding day and the demand check.

use marspot_agent::sched::level2::{Limits, Profile};
use marspot_agent::sched::level2::objective::Params;
use marspot_agent::sched::sim::{self, Config, Kind, trace};

/// Stranded Fable window over the made-up day under `policy`, points,
/// and the switches made.
fn stranded(policy: Kind) -> (f64, u32) {
    let s = trace::read(&crate::strand_day::text()).unwrap();
    let mut cfg = Config::new(&s, policy, "trace", 1);
    (cfg.params, cfg.limits, cfg.warmup) = (Params::of(Profile::Balanced), Limits::of(Profile::Balanced), 0);
    let o = sim::run(&cfg);
    (100.0 * o.sum.stranded, o.sum.switches)
}

#[test]
fn sim_v5_strands_less_fable_room_than_todays_rule_on_the_stranding_day() {
    let (today, _) = stranded(Kind::Today);
    let (v5, _) = stranded(Kind::V5);
    assert!(today > 10.0, "the day strands Fable room under today's rule: {today:.1}");
    assert!(v5 < 0.75 * today, "v5 {v5:.1} against today's rule {today:.1}");
}

#[test]
fn sim_demand_measures_a_script_over_the_span_given() {
    let s = trace::read(&crate::strand_day::text()).unwrap();
    let t0 = crate::strand_day::T0;
    let m = crate::demand::measures(&s, t0, t0 + 24 * 3600);
    assert_eq!(m.hours.len(), 24);
    let hours: f64 = m.hours.iter().sum();
    assert!((hours - m.day[0]).abs() < 1e-6, "a day of hours sums to the day: {hours} {:?}", m.day);
    assert!((m.day[0] - m.day[1] - m.day[2]).abs() < 1e-6);
    // the Fable pane at a 0.47 share spends over half its points on other models
    assert!(m.day[3] > 0.5 * 1.5 * 24.0 * 2.0 / 3.0 * 0.5, "{:?}", m.day);
}
