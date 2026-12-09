//! First switches the search places on their target's renewal, off an
//! account that empties later.
//!
//! One whose target takes the pane now, only not for long enough to be a
//! target, opens at once: it may use up what lapses at the renewal.  If
//! the target then stops taking the pane, the switch falls on the
//! renewal's cut and its window is put off to the renewal.
//!
//! One whose source empties before the target renews, and which the pane
//! may make only from that renewal, gets a window that closes as it opens.

use super::exec::{self, At, Deadlines, Would};
use super::gone::moved;
use super::grid::Grid;
use super::standing::{Ended, Standing};
use super::tests::{acct, input, pane};
use super::{Account, FableGuard, Input, Pane, pass};
use crate::sched::drive::notices;
use crate::sched::drive::{Watch, watches};

const T0: i64 = 1_000_000;
/// When P10 renews, hours from `T0`.
const RENEWS_H: f64 = 1.5;

fn renews_at() -> i64 {
    T0 + (RENEWS_H * 3600.0) as i64
}

fn protected<'a>(a: &'a [Account], p: &'a [Pane]) -> Input<'a> {
    let mut i = input(a, p);
    i.limits.fable = FableGuard::Protect;
    i
}

/// P10 holds 3 points, none of it Fable's, which the pane on it uses up
/// just by its renewal: it takes the pane, but it is no target (it does
/// not last the pane) and nothing on it would lapse for a move before
/// the renewal to use up.
fn short_target() -> (Vec<Account>, Vec<Pane>) {
    let a = vec![acct(2, 0.08, 0.0, 100.0), acct(10, 0.03, 0.0, RENEWS_H)];
    let mut leaver = pane(482, 2, false, 0.0, 0.01);
    // a slow clean rest: the lead before the deadline reaches back past now
    leaver.clean_per_h = 0.1;
    (a, vec![leaver, pane(483, 2, false, 0.0, 0.002), pane(484, 10, false, 0.0, 0.02)])
}

fn watched(plan: &super::Plan, i: &Input, now: i64) -> Option<Watch> {
    watches(plan, i, &Ended::default(), now, 8, &mut Deadlines::default(), &mut Vec::new()).into_iter().find(|w| w.sid == 482)
}

/// A switch on a renewal whose target takes the pane now opens at once,
/// not at the renewal: opened there, what lapses at it is not used up
/// (on the balanced replay, 14.5 Fable points lapsed against 9.5).
#[test]
fn sched_level2_a_switch_on_a_renewal_whose_target_takes_the_pane_now_opens_at_once() {
    let (a, p) = short_target();
    let i = protected(&a, &p);
    let g = Grid::new(&i);
    assert!(g.admits(&i, 0, 1) && !g.target(&i, 0, 1), "P10 takes the pane now, but is no target");
    let mut st = Standing::default();
    let r = pass::full(&mut st, &i, 1, T0);
    let sw = r.plan.switches.iter().find(|s| s.sid == 482).unwrap_or_else(|| panic!("no switch planned: {:?}", r.plan.switches));
    assert!(sw.to == 10 && sw.on_renewal, "planned on P10's renewal: {sw:?}");
    assert!(sw.t_open <= 0.0 && sw.t_dead >= RENEWS_H, "the window opens now, not at the renewal: {sw:?}");
    let w = watched(&r.plan, &i, T0).expect("the switch is watched");
    assert_eq!(w.w.open_at, T0, "{:?}", w.w);
    assert_eq!(exec::decide(&w.w, &At { at: T0 + 60, typed_at: None }), Would::Notify);
}

/// The same switch, its window open, when a second later all P10 has left
/// reads as Fable's while Fable is protected: P10 no longer takes the
/// plain pane until it renews, and nothing else moves (read at its last
/// percent instead, P10 would refuse the pane on it, which would fall to
/// P2 and bring P2's deadline before the renewal).  The switch was placed
/// on the renewal, so the plan still holds with the switch on the
/// renewal's cut, nothing is cancelled, and the next watch opens at the
/// renewal.
#[test]
fn sched_level2_an_open_switch_on_a_renewal_whose_target_stops_taking_the_pane_waits_for_the_renewal() {
    let (a, p) = short_target();
    let mut st = Standing::default();
    pass::full(&mut st, &protected(&a, &p), 1, T0);
    assert!(st.committed(T0).any(|s| s.sid == 482 && s.to == 10 && s.on_renewal), "{:?}", st.switches);
    let (mut aa, pp) = moved(&a, &p, 1.0 / 3600.0);
    aa[1].q.f = aa[1].q.r;
    let i = protected(&aa, &pp);
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1) && g.admits_after_renewal(&i, 0, 1));
    let s = st.schedules(&i, &g, T0 + 1).unwrap_or_else(|| panic!("the standing plan no longer holds: {:?} cuts {:?} renews {:?} first {:?} dead {:?}", st.switches, g.cuts, g.renews, g.first, g.dead));
    assert_eq!(s[0].hops().first().map(|h| h.at as usize), g.renews[1], "the switch falls on P10's renewal");
    let r = pass::retimed(&mut st, &i, T0 + 1).unwrap_or_else(|e| panic!("the standing plan no longer holds: {e:?}"));
    assert!(r.ended.cancelled.is_empty() && r.ended.missed.is_empty(), "{:?}", r.ended);
    let w = watched(&r.plan, &i, T0 + 1).expect("the switch is still watched");
    assert!(w.to == 10 && w.w.open_at >= renews_at() - 1, "the watch opens at the renewal: {:?}", w.w);
    assert_eq!(exec::decide(&w.w, &At { at: T0 + 60, typed_at: None }), Would::Wait);
}

/// P2 holds 3 points: at the high band it empties two hours on, and the
/// latest moment a switch off it surely averts the refusal comes before
/// P10 renews; at the level it lasts three hours.  The pane left P10
/// half an hour ago and may switch only from P10's renewal; what is left
/// on P2 is worth more than on P10.  The return is placed there, past
/// that latest moment: its window opens at the renewal and closes as it
/// opens.  A window that opens later is held for the notice
/// (`notices::holds`), whether the executor acts or only rehearses, so
/// shadow takes the decision live takes: the switch is not missed at the
/// renewal, and the notice told there holds it for its minute.
#[test]
fn sched_level2_a_return_on_a_renewal_past_its_source_deadline_has_a_window_that_closes_as_it_opens() {
    let mut a = vec![acct(2, 0.03, 0.0, 100.0), acct(10, 0.5, 0.0, RENEWS_H)];
    // what is left on P2 at the end of the horizon is worth more than P10's
    a[0].price = [2.0, 2.0];
    let mut leaver = pane(482, 2, false, 0.0, 0.01);
    (leaver.earliest_h, leaver.left) = (RENEWS_H, Some((10, 0.5)));
    let p = vec![leaver];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    assert!(g.dead_for(0, 0) < RENEWS_H && g.renews[1] == Some(g.first[0]), "P2's latest moment comes before P10 renews, the pane's first cut");
    let mut st = Standing::default();
    let r = pass::full(&mut st, &i, 1, T0);
    let sw = r.plan.switches.iter().find(|s| s.sid == 482).unwrap_or_else(|| panic!("no return planned: {:?}", r.plan.switches));
    assert!(sw.to == 10 && sw.on_renewal, "{sw:?}");
    assert!((sw.t_open - RENEWS_H).abs() < 1e-9 && sw.t_dead == sw.t_open, "a window at the renewal that closes as it opens: {sw:?}");
    let planned = *st.switches.iter().find(|s| s.sid == 482).expect("the return stands");
    let at = renews_at();
    let w = watched(&r.plan, &input(&a, &p), T0).expect("the return is watched");
    let hold = |st: &mut Standing, h: Vec<(u64, u8, i64)>| h.into_iter().for_each(|(sid, to, until)| st.hold_until(sid, to, until));
    hold(&mut st, notices::holds([], &[w], T0));
    let (aa, pp) = moved(&a, &p, RENEWS_H);
    let held = pass::full(&mut st, &input(&aa, &pp), 2, at);
    assert!(held.ended.missed.is_empty() && held.ended.cancelled.is_empty(), "held for the notice: {:?} {planned:?}", held.ended);
    assert_eq!(st.pinned_h(482, at), None);
    // told at the renewal, whether sent or rehearsed, the switch comes a
    // minute later
    hold(&mut st, notices::holds([(482, 10, notices::until(at))], &[], at));
    let due = at + exec::NOTICE_S - 1;
    let (aa, pp) = moved(&a, &p, RENEWS_H + (exec::NOTICE_S - 1) as f64 / 3600.0);
    let r = pass::full(&mut st, &input(&aa, &pp), 3, due);
    assert!(r.ended.missed.is_empty() && r.ended.cancelled.is_empty(), "held through the notice's minute: {:?}", r.ended);
    assert_eq!(st.pinned_h(482, due), None);
}
