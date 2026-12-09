//! A plan refusing fewer panes for no more money and less stall is
//! taken for that alone unless a pane it moves is the last off an
//! account renewing past the horizon, or, against the standing plan,
//! a pane barely in use.

use super::grid::Grid;
use super::averts::averts;
use super::tests::{acct, input, pane};
use super::*;

fn totals(refusals: u16, money: f64, eff: f64) -> Totals {
    Totals { refusals, money, eff, ..Totals::default() }
}

/// P1 has two points left and renews in 100 h; P2 has room.
#[test]
fn sched_level2_a_switch_averting_a_refusal_leaves_a_pane_behind() {
    let a = [acct(1, 0.02, 0.0, 100.0), acct(2, 0.9, 0.0, 150.0)];
    let p = [pane(10, 1, false, 0.0, 0.002), pane(11, 1, false, 0.0, 0.002)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let base = [Sched::STAY; 2];
    let (fewer, refused) = (totals(0, 0.01, 0.1), totals(2, 0.01, 0.5));
    let one = [Sched::one(1, 0), Sched::STAY];
    assert!(averts(&i, &g, (&one, &fewer), (&base, &refused), |_| true, false), "one pane goes, the other uses P1 up");
    let both = [Sched::one(1, 0), Sched::one(1, 0)];
    assert!(!averts(&i, &g, (&both, &fewer), (&base, &refused), |_| true, false), "the last pane off P1 stays and uses it up");
    assert!(!averts(&i, &g, (&one, &totals(0, 0.02, 0.1)), (&base, &refused), |_| true, false), "not for more money");
    assert!(!averts(&i, &g, (&one, &totals(2, 0.01, 0.1)), (&base, &refused), |_| true, false), "not without a refusal fewer");
}

/// An account renewing inside the horizon: what is left there lapses in
/// the plan's own money, so the last pane may go.
#[test]
fn sched_level2_the_last_pane_may_leave_an_account_renewing_inside_the_horizon() {
    let a = [acct(1, 0.02, 0.0, 10.0), acct(2, 0.9, 0.0, 150.0)];
    let p = [pane(10, 1, false, 0.0, 0.002)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let s = [Sched::one(1, 0)];
    assert!(averts(&i, &g, (&s, &totals(0, 0.01, 0.1)), (&[Sched::STAY], &totals(1, 0.01, 0.5)), |_| true, false));
}

/// Against the standing plan only a pane drawing a quarter of a new
/// pane's rate is moved for a refusal alone; a search from nothing still
/// moves one drawing less.
#[test]
fn sched_level2_the_standing_plan_keeps_a_pane_barely_in_use_for_a_refusal_alone() {
    let a = [acct(1, 0.02, 0.0, 10.0), acct(2, 0.9, 0.0, 150.0)];
    let (busy, idle) = ([pane(10, 1, false, 0.0, 0.002)], [pane(10, 1, false, 0.0, 0.001)]);
    let s = [Sched::one(1, 0)];
    let (fewer, refused) = (totals(0, 0.01, 0.1), totals(1, 0.01, 0.5));
    let i = input(&a, &busy);
    assert!(averts(&i, &Grid::new(&i), (&s, &fewer), (&[Sched::STAY], &refused), |_| true, true), "a pane drawing 0.2 points an hour");
    let i = input(&a, &idle);
    let g = Grid::new(&i);
    assert!(!averts(&i, &g, (&s, &fewer), (&[Sched::STAY], &refused), |_| true, true), "a pane drawing 0.1 points an hour stays");
    assert!(averts(&i, &g, (&s, &fewer), (&[Sched::STAY], &refused), |_| true, false), "the search from nothing moves it");
}
