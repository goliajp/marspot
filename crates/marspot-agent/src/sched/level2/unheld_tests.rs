//! A return to an account once it renews, planned for a pane that left
//! that account a moment ago (so it is let back only from the renewal),
//! off an account that empties later: the switch is planned on the
//! renewal's cut, while its window opens at the pane's first moment, a
//! lead before the source's deadline being longer than the wait.  With
//! only the clock moving the plan still holds: the switch is found again
//! on the renewal's cut, not on the cut its window opens at, where the
//! account does not take the pane yet.

use super::gone::moved;
use super::grid::Grid;
use super::standing::Standing;
use super::tests::{acct, input, pane};
use super::{Account, Pane, pass};
use crate::sched::drive::Obs;
use crate::sched::drive::frames::{Frame, every};

const T0: i64 = 1_000_000;
/// When P10 renews, hours from `T0`.
const RENEWS_H: f64 = 1.5;

fn scene() -> (Vec<Account>, Vec<Pane>) {
    let a = vec![acct(2, 0.08, 0.0, 100.0), acct(10, 0.005, 0.005, RENEWS_H)];
    let mut leaver = pane(482, 2, false, 0.0, 0.01);
    // a slow clean rest: the lead before the deadline reaches back past now
    leaver.clean_per_h = 0.1;
    leaver.left = Some((10, 0.5));
    (a, vec![leaver, pane(483, 2, false, 0.0, 0.002)])
}

#[test]
fn sched_level2_a_return_after_a_renewal_holds_while_only_the_clock_moves() {
    let (a, p) = scene();
    let mut st = Standing::default();
    let r = pass::full(&mut st, &input(&a, &p), 1, T0);
    let sw = r.plan.switches.iter().find(|s| s.sid == 482).unwrap_or_else(|| panic!("no return planned: {:?}", r.plan.switches));
    assert_eq!(sw.to, 10);
    assert!(sw.t_open < RENEWS_H - 0.5, "the window opens well before the renewal: {sw:?}");
    for dt in [1, 2, 60, 1800] {
        let (aa, pp) = moved(&a, &p, dt as f64 / 3600.0);
        let i = input(&aa, &pp);
        let g = Grid::new(&i);
        let s = st.schedules(&i, &g, T0 + dt).unwrap_or_else(|| panic!("{dt} s on, the standing plan no longer holds"));
        // half an hour on the pane may go back at once: P10 takes it then
        if dt < 1800 {
            assert_eq!(s[0].hops().first().map(|h| h.at as usize), g.renews[1], "{dt} s on, the return falls on P10's renewal");
        }
    }
}

/// The shell's way: a pass every two seconds over a minute in which
/// only the clock moves searches once, at the start.
#[test]
fn sched_level2_a_return_after_a_renewal_is_not_searched_again_every_pass() {
    let (a, p) = scene();
    let i = input(&a, &p);
    let obs = Obs { now: T0, input: &i, refused: false, offers: 0, outside: &[], digest: None, today: None };
    let first = Frame::of(&obs);
    let (aa, pp) = first.moved(T0 + 60);
    let last = Frame { at: T0 + 60, accounts: aa, panes: pp, ..first.clone() };
    let d = every(&[first, last], 2);
    assert!(d.unheld.is_empty(), "searched again because the plan stopped holding at {:?}", d.unheld);
    let searched: Vec<i64> = d.said.iter().filter(|s| s.1).map(|s| s.0).collect();
    assert_eq!(searched, [T0]);
    assert!(d.planner.standing.switches.iter().any(|s| s.sid == 482 && s.to == 10), "{:?}", d.planner.standing.switches);
}
