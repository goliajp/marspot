//! The fleet's day as a charge (`Limits::past_day`) instead of a bound.

use super::tests::{acct, input, pane};
use super::*;

#[test]
fn sched_level2_a_soft_day_lets_a_switch_worth_more_than_its_charge_pass_the_count() {
    let mut a = vec![acct(1, 0.0, 0.0, 100.0)];
    a[0].spare = 0.0;
    a[0].q.r = 0.3;
    a[0].q.f = 0.3;
    a.extend((2..=5).map(|id| acct(id, 0.9, 0.0, 120.0)));
    let p: Vec<Pane> = (0..6).map(|k| pane(10 + k, 1, false, 0.0, 0.001)).collect();
    let mut i = input(&a, &p);
    i.fleet_left = 0;
    let counted = |pl: &Plan| pl.switches.iter().filter(|s| !s.exempt).count();
    assert_eq!(counted(&plan(&i, None)), 0, "the day's count is a bound");
    i.limits.past_day = 0.0001;
    assert!(counted(&plan(&i, None)) >= 1, "a cheap charge lets the worth of a switch pass the count");
    i.limits.past_day = 10.0;
    assert_eq!(counted(&plan(&i, None)), 0, "no switch is worth ten weeks");
    assert_ne!(i.limits.digest(), crate::sched::level2::Limits::STEADY.digest());
}
