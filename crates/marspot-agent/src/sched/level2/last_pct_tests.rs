//! The planner passes over an account read at its last percent while
//! another account has room, as today's rule and the routing table do.

use super::grid::Grid;
use super::tests::{KAPPA, acct, input, pane};
use super::*;

/// P8 reads 99% and renews in 7.3 h: a slow pane would use its last
/// point up just by the renewal, which the drain proposal offers.  The
/// feed rounds down, so that point may not be there: P8 is no target
/// while P9 has room, and the plan sends nobody there.
#[test]
fn sched_level2_an_account_at_its_last_percent_is_no_target_while_another_has_room() {
    let a = [acct(1, 0.5, 0.0, 150.0), acct(8, 0.01, 0.0, 7.3), acct(9, 0.5, 0.0, 124.3)];
    let p = [pane(10, 1, false, 0.0, 0.000_5)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1) && g.admits(&i, 0, 2), "P8 at 99% is passed over for P9");
    assert!(!g.targets(&i, 0).contains(&1), "{:?}", g.targets(&i, 0));
    let pl = plan(&i, None);
    assert!(pl.switches.iter().all(|s| s.to != 8), "{:?}", pl.switches);
}

/// With nothing else left, the last percent is still a target.
#[test]
fn sched_level2_the_last_percent_is_a_target_when_nothing_else_is_left() {
    let a = [acct(1, 0.5, 0.0, 150.0), acct(8, 0.01, 0.0, 7.3), acct(9, 0.0, 0.0, 124.3)];
    let p = [pane(10, 1, false, 0.0, 0.000_5)];
    let i = input(&a, &p);
    assert!(Grid::new(&i).admits(&i, 0, 1));
}

/// A Fable window read at 99% is passed over for a Fable pane only.
#[test]
fn sched_level2_a_fable_window_at_its_last_percent_is_no_target_for_a_fable_pane() {
    let a = [acct(1, 0.5, 0.2, 150.0), acct(5, 0.3, 0.01 * KAPPA, 3.0), acct(7, 0.9, 0.43, 150.0)];
    let p = [pane(10, 1, true, 0.000_5, 0.0), pane(11, 1, false, 0.0, 0.000_5)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1) && g.admits(&i, 0, 2), "the Fable pane passes over P5");
    assert!(g.admits(&i, 1, 1), "the plain pane may still go to P5");
}
