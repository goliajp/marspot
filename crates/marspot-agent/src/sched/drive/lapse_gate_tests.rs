//! Moves onto lapsing week past the work a pane is doing: the point of
//! the turn each is made at, what still holds them, the order a pass
//! carries them out in, the hour a turn must run and the one move a
//! renewal cycle.

use std::time::Duration;

use super::burn::Usage;
use super::day::DayLeft;
use super::gate::{Pane as Facts, Veto, lapse_held};
use super::sweep::{Desk, DeskPane, carry_out};
use super::today::{Pane, Scene};
use crate::quota::replay::Why;
use crate::quota::room::Room;
use crate::quota::{Class, KAPPA_FABLE, Quant};

const NOW: i64 = 1_796_900_000;
const BUSY: f64 = 20.0;

fn facts() -> Facts {
    Facts { awaiting_user: true, user_here: false, work_in_flight: false, own_timer: false, idle_for: Duration::from_secs(600), since_last: None, move_in_flight: false, host_load: None, helper_bound: false }
}

fn inflight() -> Facts {
    Facts { work_in_flight: true, idle_for: Duration::from_secs(5), ..facts() }
}

fn working() -> Facts {
    Facts { awaiting_user: false, idle_for: Duration::from_secs(1), ..facts() }
}

#[test]
fn sched_lapse_gate_tags_each_point_of_the_turn_and_passes_work_only_when_it_pays() {
    let yes = |_: bool| true;
    let no = |_: bool| false;
    assert_eq!(lapse_held(&facts(), BUSY, false, Why::LapseBoundary, no), (Why::LapseBoundary, None));
    assert_eq!(lapse_held(&inflight(), BUSY, false, Why::LapseBoundary, yes), (Why::LapseInflight, None));
    assert_eq!(lapse_held(&inflight(), BUSY, false, Why::LapseBoundary, no), (Why::LapseInflight, Some(Veto::WorkInFlight)));
    // between turns the cut turn is not charged, in a turn it is
    let between = |working: bool| !working;
    assert_eq!(lapse_held(&inflight(), BUSY, false, Why::LapseBoundary, between), (Why::LapseInflight, None));
    assert_eq!(lapse_held(&working(), BUSY, false, Why::LapseWorking, between), (Why::LapseWorking, Some(Veto::Working)));
    assert_eq!(lapse_held(&working(), BUSY, false, Why::LapseWorking, yes), (Why::LapseWorking, None));
    // a turn begun after a decision made at its boundary is not cut
    assert_eq!(lapse_held(&working(), BUSY, false, Why::LapseBoundary, yes), (Why::LapseBoundary, Some(Veto::Working)));
    // a move on its way, the user, the cooldown hold every one
    for p in [facts(), inflight(), working()] {
        let held = |f: Facts| lapse_held(&f, BUSY, false, Why::LapseWorking, yes).1;
        assert_eq!(held(Facts { move_in_flight: true, ..p }), Some(Veto::MoveOnItsWay));
        assert_eq!(held(Facts { user_here: true, ..p }), Some(Veto::UserHere));
        assert_eq!(held(Facts { since_last: Some(Duration::from_secs(60)), ..p }), Some(Veto::Cooldown));
    }
}

#[test]
fn sched_lapse_gate_a_resting_pane_whose_screen_moves_is_held_for_its_screen_as_a_resting_move_is() {
    let no = |_: bool| false;
    // the words core_held gives the same pane
    assert_eq!(super::gate::core_held(&working(), BUSY, true, false, false), Some(Veto::ScreenBusy));
    assert_eq!(lapse_held(&working(), BUSY, true, Why::LapseBoundary, no), (Why::LapseBoundary, Some(Veto::ScreenBusy)));
    assert_eq!(lapse_held(&working(), BUSY, true, Why::LapseWorking, no), (Why::LapseBoundary, Some(Veto::ScreenBusy)));
    assert_eq!(lapse_held(&working(), BUSY, false, Why::LapseBoundary, no), (Why::LapseBoundary, Some(Veto::Working)));
    // a veto other than the turn keeps its word
    assert_eq!(lapse_held(&inflight(), BUSY, true, Why::LapseBoundary, no), (Why::LapseInflight, Some(Veto::WorkInFlight)));
}

/// A pane the state machine has resting whose screen moves may be in a
/// turn the state machine missed: no move onto lapsing week cuts it,
/// however much the move would pay; it goes only once the screen is
/// quiet, at a turn boundary.
#[test]
fn sched_lapse_gate_a_resting_pane_whose_screen_moves_is_never_cut_however_much_it_pays() {
    let yes = |_: bool| true;
    for decided in [Why::LapseWorking, Why::LapseInflight, Why::LapseBoundary] {
        for f in [working(), Facts { work_in_flight: true, ..working() }] {
            assert_eq!(lapse_held(&f, BUSY, true, decided, yes), (Why::LapseBoundary, Some(Veto::ScreenBusy)), "{decided:?} {f:?}");
        }
    }
    // the same pane the state machine has working is in a turn that may be cut
    assert_eq!(lapse_held(&working(), BUSY, false, Why::LapseWorking, yes), (Why::LapseWorking, None));
    // through a pass: the transcript has it in a turn an hour long, the
    // state machine resting, the screen moving
    let s = scene(vec![pane(1, false)]);
    let decided = vec![Some((11, Why::LapseWorking))];
    let mut d = desk(vec![working()]);
    assert_eq!(carry_out(&s, &decided, &d, OPEN), vec![(1, 11, Why::LapseWorking)]);
    d.panes[0].resting = true;
    assert!(carry_out(&s, &decided, &d, OPEN).is_empty());
    // its screen quiet, it goes as a move at a turn boundary
    d.panes[0].facts = facts();
    assert_eq!(carry_out(&s, &decided, &d, OPEN), vec![(1, 11, Why::LapseBoundary)]);
}

fn home() -> Quant {
    Quant { id: 5, r: 0.57, f: KAPPA_FABLE, t: 163.0, tf: 163.0, open: true, stale: false, window_unread: false, five: None }
}

fn p11() -> Quant {
    Quant { id: 11, r: 0.7, f: KAPPA_FABLE, t: 5.0, tf: 5.0, open: true, stale: false, window_unread: false, five: None }
}

fn pane(sid: u64, resting: bool) -> Pane {
    let busy_since = (!resting).then_some(NOW - 2 * 3600);
    Pane { sid, profile: 5, class: Class::Plain, f: 0.0, n: 0.02, known: true, tokens: Some(100_000), out: false, helper: false, resting, marked: false, bound_at: None, left: None, rest_moves: Vec::new(), busy_since, lapse_until: None }
}

fn room(r: f64, renews_h: i64) -> Room {
    Room::Known { status: "allowed".into(), util_5h: None, util_7d: Some(1.0 - r), reset_7d: NOW + renews_h * 3600, models: vec![("fable".into(), Some(0.0))], models_measured_at: NOW, measured_at: NOW }
}

fn scene(panes: Vec<Pane>) -> Scene {
    // others on P5 keep its week from lapsing
    Scene::new(NOW, vec![home(), p11()], (0.0, 0.2), panes, false, 0).with_fixed(vec![(5, 0.0, 0.1)])
}

fn desk(f: Vec<Facts>) -> Desk {
    let panes = f.into_iter().map(|facts| DeskPane { facts, resting: facts.awaiting_user, model: Some("opus".into()) }).collect();
    let usage = |mail: &str, r: f64, h: i64| Usage { email: mail.into(), util_7d: Some(1.0 - r), reset_7d: Some(NOW + h * 3600), collected_at: NOW, ..Usage::default() };
    let feed = vec![usage("a", 0.57, 163), usage("b", 0.7, 5)];
    let profiles = vec![(5, Some("a".into())), (11, Some("b".into()))];
    Desk { panes, feed, profiles, rooms: vec![(5, room(0.57, 163)), (11, room(0.7, 5))], now: NOW, busy: BUSY, waste: true, ..Desk::default() }
}

const OPEN: DayLeft = DayLeft { fleet: 16, rest: 8 };

#[test]
fn sched_lapse_gate_a_pass_moves_a_boundary_pane_before_work_and_work_in_the_background_before_a_turn() {
    let s = scene(vec![pane(1, false), pane(2, true), pane(3, true)]);
    let decided = vec![Some((11, Why::LapseWorking)), Some((11, Why::LapseBoundary)), Some((11, Why::LapseBoundary))];
    // a turn, background work, a boundary: the boundary goes
    assert_eq!(carry_out(&s, &decided, &desk(vec![working(), inflight(), facts()]), OPEN), vec![(3, 11, Why::LapseBoundary)]);
    // no boundary: background work before the turn, though the turn comes first
    assert_eq!(carry_out(&s, &decided, &desk(vec![working(), inflight(), inflight()]), OPEN), vec![(2, 11, Why::LapseInflight)]);
    assert_eq!(carry_out(&s, &decided, &desk(vec![working(), Facts { user_here: true, ..inflight() }, Facts { own_timer: true, ..inflight() }]), OPEN), vec![(1, 11, Why::LapseWorking)]);
    assert!(carry_out(&s, &decided, &Desk { dry: true, ..desk(vec![working(), inflight(), inflight()]) }, OPEN).is_empty());
}

#[test]
fn sched_lapse_gate_a_turn_is_judged_after_an_hour_and_once_a_renewal_cycle() {
    let mut s = scene(vec![pane(1, false), pane(2, true)]);
    assert_eq!(s.order(), vec![1, 0], "resting panes are weighed first");
    assert_eq!(s.decide(0, 0).to, Some((11, Why::LapseWorking)));
    let short = Pane { busy_since: Some(NOW - 1800), ..pane(1, false) };
    assert!(scene(vec![short]).decide(0, 0).inputs.is_none(), "half an hour in a turn: no decision");
    // moved onto lapsing week before P11 renews: not again until it does
    let moved = Pane { lapse_until: Some(NOW + 5 * 3600), ..pane(1, false) };
    assert_eq!(scene(vec![moved.clone()]).decide(0, 0).to, None);
    let renewed = Pane { lapse_until: Some(NOW - 1), ..moved };
    assert_eq!(scene(vec![renewed]).decide(0, 0).to, Some((11, Why::LapseWorking)));
}

/// A pane on an account no reading names (an unnumbered config
/// directory, which the shell numbers 255) is weighed against nothing:
/// no move onto lapsing week starts from it, resting or in a turn, so a
/// failed switch from it never has a lapse move to give back.
#[test]
fn sched_lapse_gate_no_move_onto_lapsing_week_starts_from_an_account_no_reading_names() {
    // a slower pane stays on P5 to keep its week
    let keeper = Pane { n: 0.01, ..pane(2, true) };
    for resting in [true, false] {
        let d = scene(vec![pane(1, resting), keeper.clone()]).decide(0, 0);
        assert!(d.to.is_some_and(|(to, why)| to == 11 && why.lapse()), "resting={resting} {:?}", d.to);
        let unnumbered = Pane { profile: u8::MAX, ..pane(1, resting) };
        assert_eq!(scene(vec![unnumbered, keeper.clone()]).decide(0, 0).to, None, "resting={resting}");
    }
}
