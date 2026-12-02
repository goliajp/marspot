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
fn sim_the_accounts_strand_at_least_what_their_renewals_count() {
    let s = trace::read(&crate::strand_day::text()).unwrap();
    let probes = crate::strand_accts::probes(&s);
    let mut cfg = Config::new(&s, Kind::Today, "trace", 1);
    (cfg.params, cfg.limits, cfg.warmup) = (Params::of(Profile::Balanced), Limits::of(Profile::Balanced), 0);
    cfg.probes = &probes;
    let o = sim::run(&cfg);
    let v = crate::strand_accts::stranded(&o);
    let total: f64 = v.iter().map(|x| x.total).sum();
    // sampled a second before each renewal: a second's use short at most
    assert!(!v.is_empty() && total >= o.sum.stranded * (1.0 - 1e-4), "accounts {total} against renewals {}", o.sum.stranded);
    assert!(v.iter().all(|x| x.at_start >= 0.0 && x.made() >= -1e-12), "{v:?}");
}

#[test]
fn sim_the_accounts_sampled_leave_the_run_as_it_was() {
    let s = trace::read(&crate::strand_day::text()).unwrap();
    let probes = crate::strand_accts::probes(&s);
    let go = |sampled: bool| {
        let mut cfg = Config::new(&s, Kind::V5, "trace", 1);
        (cfg.params, cfg.limits, cfg.warmup) = (Params::of(Profile::Balanced), Limits::of(Profile::Balanced), 0);
        if sampled {
            cfg.probes = &probes;
        }
        let o = sim::run(&cfg);
        (o.digest, o.sum.switches, o.record.probes.len())
    };
    let (plain, sampled) = (go(false), go(true));
    assert_eq!(plain.2, 0);
    assert_eq!(sampled.2, probes.len());
    assert_eq!((plain.0, plain.1), (sampled.0, sampled.1), "sampling the accounts changed the run");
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
