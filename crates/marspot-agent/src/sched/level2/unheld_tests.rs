//! A return to an account once it renews, off an account that empties
//! later: the switch is planned on the renewal's cut, and its window opens
//! there too, though a lead before the source's deadline reaches back past
//! now: whatever executes the window would move the pane onto an account
//! that does not take it yet.  With only the clock moving the plan still
//! holds: the switch is found again on the renewal's cut.
//! Two reasons the account takes the pane only from its renewal: the pane
//! left it a moment ago, or it reads its last percent with none of it
//! for plain panes while Fable is protected (2026-12-08).
//!
//! A switch planned while its target took the pane, whose target then
//! read its last percent, is not put off to the renewal: the plan stops
//! holding and the switch is cancelled.

use super::gone::moved;
use super::grid::Grid;
use super::standing::Standing;
use super::tests::{acct, input, pane};
use super::exec::{self, At, Deadlines, Would};
use super::standing::Ended;
use super::{Account, FableGuard, Input, Pane, pass};
use crate::sched::drive::{Obs, Watch, watches};
use crate::sched::drive::frames::{Frame, every};

const T0: i64 = 1_000_000;
/// When P10 renews, hours from `T0`.
const RENEWS_H: f64 = 1.5;

#[derive(Clone, Copy)]
enum Why {
    /// The pane left P10 half an hour ago.
    Left,
    /// P10 reads 1% left, all of it Fable's, and Fable is protected.
    AtLast,
}

fn scene(why: Why) -> (Vec<Account>, Vec<Pane>) {
    let p10 = match why {
        Why::Left => acct(10, 0.005, 0.005, RENEWS_H),
        Why::AtLast => acct(10, 0.01, 0.01, RENEWS_H),
    };
    let a = vec![acct(2, 0.08, 0.0, 100.0), p10];
    let mut leaver = pane(482, 2, false, 0.0, 0.01);
    // a slow clean rest: the lead before the deadline reaches back past now
    leaver.clean_per_h = 0.1;
    if let Why::Left = why {
        leaver.left = Some((10, 0.5));
    }
    (a, vec![leaver, pane(483, 2, false, 0.0, 0.002)])
}

fn on<'a>(why: Why, a: &'a [Account], p: &'a [Pane]) -> Input<'a> {
    let mut i = input(a, p);
    if let Why::AtLast = why {
        i.limits.fable = FableGuard::Protect;
    }
    i
}

fn holds_while_only_the_clock_moves(why: Why) {
    let (a, p) = scene(why);
    let i = on(why, &a, &p);
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1) && g.admits_after_renewal(&i, 0, 1), "P10 takes the pane only once it renews");
    let mut st = Standing::default();
    let r = pass::full(&mut st, &i, 1, T0);
    let sw = r.plan.switches.iter().find(|s| s.sid == 482).unwrap_or_else(|| panic!("no return planned: {:?}", r.plan.switches));
    assert_eq!(sw.to, 10);
    assert!(sw.on_renewal, "planned on P10's renewal: {sw:?}");
    assert!(sw.t_open >= RENEWS_H - 1e-9 && sw.t_dead >= sw.t_open, "the window opens at the renewal, not before: {sw:?}");
    for dt in [1, 2, 60, 1800] {
        let (aa, pp) = moved(&a, &p, dt as f64 / 3600.0);
        let i = on(why, &aa, &pp);
        let g = Grid::new(&i);
        let s = st.schedules(&i, &g, T0 + dt).unwrap_or_else(|| panic!("{dt} s on, the standing plan no longer holds"));
        // with the pane just left, half an hour on it may go back at once
        if dt < 1800 || matches!(why, Why::AtLast) {
            assert_eq!(s[0].hops().first().map(|h| h.at as usize), g.renews[1], "{dt} s on, the return falls on P10's renewal");
        }
    }
}

#[test]
fn sched_level2_a_return_after_a_renewal_holds_while_only_the_clock_moves() {
    holds_while_only_the_clock_moves(Why::Left);
}

#[test]
fn sched_level2_a_return_to_an_account_at_its_last_percent_holds_while_only_the_clock_moves() {
    holds_while_only_the_clock_moves(Why::AtLast);
}

/// Passed every two seconds over `span` seconds in which only the clock
/// moves, as the shell passes the planner.
fn passed_every_two_seconds(why: Why, span: i64) -> crate::sched::drive::frames::Driven {
    let (a, p) = scene(why);
    let i = on(why, &a, &p);
    let obs = Obs { now: T0, input: &i, refused: false, offers: 0, outside: &[], digest: None, today: None };
    let first = Frame::of(&obs);
    let (aa, pp) = first.moved(T0 + span);
    let last = Frame { at: T0 + span, accounts: aa, panes: pp, ..first.clone() };
    every(&[first, last], 2)
}

/// Over a minute it searches once, at the start.
fn searched_once(why: Why) {
    let d = passed_every_two_seconds(why, 60);
    assert!(d.unheld.is_empty(), "searched again because the plan stopped holding at {:?}", d.unheld);
    let searched: Vec<i64> = d.said.iter().filter(|s| s.1).map(|s| s.0).collect();
    assert_eq!(searched, [T0]);
    assert!(d.planner.standing.switches.iter().any(|s| s.sid == 482 && s.to == 10), "{:?}", d.planner.standing.switches);
}

/// Past P10's renewal with no fresh reading (the hours to it held at
/// none, so the grid knows no renewal there), the plan is searched once
/// more, at the renewal, and not again every pass.
#[test]
fn sched_level2_a_renewal_passed_without_a_fresh_reading_is_searched_once() {
    for why in [Why::Left, Why::AtLast] {
        let d = passed_every_two_seconds(why, 2 * 3600);
        assert!(d.unheld.is_empty(), "searched again because the plan stopped holding at {:?}", d.unheld);
        let searched: Vec<i64> = d.said.iter().filter(|s| s.1).map(|s| s.0 - T0).collect();
        assert_eq!(searched, [0, (RENEWS_H * 3600.0) as i64]);
    }
}

#[test]
fn sched_level2_a_return_after_a_renewal_is_not_searched_again_every_pass() {
    searched_once(Why::Left);
}

#[test]
fn sched_level2_a_return_to_an_account_at_its_last_percent_is_not_searched_again_every_pass() {
    searched_once(Why::AtLast);
}

/// P10 has room now and renews in an hour and a half: the pane is moved
/// there off P2, which empties later, at once.  A second on, P10 reads
/// its last percent, all of it Fable's: the switch is not put off to
/// P10's renewal, as a return planned there would be; the plan no longer
/// holds and the committed switch is cancelled for failing a filter.
#[test]
fn sched_level2_a_switch_whose_target_fell_to_its_last_percent_is_not_put_off_to_the_renewal() {
    let a = vec![acct(2, 0.08, 0.0, 100.0), acct(10, 0.5, 0.0, RENEWS_H)];
    let mut leaver = pane(482, 2, false, 0.0, 0.01);
    leaver.clean_per_h = 0.1;
    let p = vec![leaver, pane(483, 2, false, 0.0, 0.002)];
    let i = on(Why::AtLast, &a, &p);
    let mut st = Standing::default();
    let r = pass::full(&mut st, &i, 1, T0);
    let sw = r.plan.switches.iter().find(|s| s.sid == 482).unwrap_or_else(|| panic!("no move planned: {:?}", r.plan.switches));
    assert_eq!(sw.to, 10);
    assert!(!sw.on_renewal && sw.t_open <= 0.0, "planned now, not on the renewal: {sw:?}");
    let (mut aa, pp) = moved(&a, &p, 1.0 / 3600.0);
    (aa[1].q.r, aa[1].q.f) = (0.01, 0.01);
    let i = on(Why::AtLast, &aa, &pp);
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1) && g.admits_after_renewal(&i, 0, 1) && g.renews[1].is_some());
    assert!(st.schedules(&i, &g, T0 + 1).is_none(), "the move is not put off to P10's renewal");
    let ended = match pass::retimed(&mut st, &i, T0 + 1) {
        Ok(r) => r.ended,
        Err(e) => e,
    };
    assert!(ended.cancelled.contains(&(482, "target fails a filter")), "{ended:?}");
}

/// The executor's watches of a full pass at `T0`.
fn watched(i: &Input, st: &mut Standing) -> Vec<Watch> {
    let r = pass::full(st, i, 1, T0);
    watches(&r.plan, i, &Ended::default(), T0, 8, &mut Deadlines::default(), &mut Vec::new())
}

/// The 2026-12-08 return: the executor's window and the standing plan's
/// open no earlier than P10's renewal, and a minute on the executor waits.
#[test]
fn sched_level2_a_return_on_a_renewal_is_not_executed_before_it() {
    for why in [Why::Left, Why::AtLast] {
        let (a, p) = scene(why);
        let i = on(why, &a, &p);
        let mut st = Standing::default();
        let w = watched(&i, &mut st).into_iter().find(|w| w.sid == 482).expect("the return is watched");
        let renews = T0 + (RENEWS_H * 3600.0) as i64;
        assert!(w.w.open_at >= renews - 1 && w.w.dead_at >= w.w.open_at, "{:?}", w.w);
        assert_eq!(exec::decide(&w.w, &At { at: T0 + 60, typed_at: None }), Would::Wait);
        assert_eq!(exec::decide(&w.w, &At { at: renews - 2, typed_at: None }), Would::Wait);
        let planned = st.switches.iter().find(|s| s.sid == 482 && s.order == 0).expect("the return stands");
        assert!(planned.on_renewal && planned.open_at >= renews - 1, "{planned:?}");
    }
}

/// A move onto an account with room now, not placed on its renewal: its
/// window opens at once, as before.
#[test]
fn sched_level2_a_move_not_on_a_renewal_opens_as_planned() {
    let a = vec![acct(2, 0.08, 0.0, 100.0), acct(10, 0.5, 0.0, RENEWS_H)];
    let mut leaver = pane(482, 2, false, 0.0, 0.01);
    leaver.clean_per_h = 0.1;
    let p = vec![leaver, pane(483, 2, false, 0.0, 0.002)];
    let i = on(Why::AtLast, &a, &p);
    let w = watched(&i, &mut Standing::default()).into_iter().find(|w| w.sid == 482).expect("the move is watched");
    assert_eq!(w.w.open_at, T0, "{:?}", w.w);
    assert_eq!(exec::decide(&w.w, &At { at: T0 + 60, typed_at: None }), Would::Notify);
}
