//! An other-model pane whose background work never ended, every number
//! made up.  For over eight hours a rule wanted it moved off an account
//! whose week the pane was using up beside Fable room, to one with more
//! room, and every time its background work held the move back.
//!
//! The day's demand fits on either account, so at every speed v5 sees
//! less than half a point either way in the move: what is lost past the
//! day, week only Fable panes' room needs, is not in its horizon.  Two
//! hours of background work, counted as `drive::input` counts it, cost
//! more than that, so v5 never interrupts the pane for it.

use super::super::super::tests::{acct, input, pane};
use super::super::super::{Account, Pane};
use super::*;

fn four() -> [Account; 4] {
    [acct(21, 0.08, 0.0, 100.0), acct(22, 0.05, 0.0, 12.0), acct(23, 0.62, 0.3, 155.0), acct(24, 0.72, 0.33, 106.0)]
}

/// The pane at `speed` weeks an hour with `background_h` hours of work
/// running behind it.
fn fleet(speed: f64, background_h: f64) -> Vec<Pane> {
    let mut busy = pane(91, 23, false, 0.0, speed);
    busy.lost_work = speed * background_h;
    vec![busy, pane(92, 23, true, 0.015, 0.0), pane(93, 23, false, 0.0, 0.004), pane(94, 24, true, 0.0015, 0.0), pane(95, 24, false, 0.0, 0.006)]
}

fn best(speed: f64, background_h: f64) -> Move {
    let (a, p) = (four(), fleet(speed, background_h));
    moves(&input(&a, &p), &SP, &[], |i| p[i].sid == 91, |_, _| true).into_iter().next().expect("a move")
}

#[test]
fn sched_v5_a_little_more_room_is_not_worth_interrupting_a_busy_pane() {
    for speed in [0.006, 0.009, 0.012, 0.015, 0.02] {
        let free = best(speed, 0.0);
        assert_eq!(free.to, 24);
        assert!(free.value.abs() < 0.005, "{}", free.line());
        let busy = best(speed, 2.0);
        assert!(!busy.worth() && busy.value < free.value - 0.005, "{} | {}", free.line(), busy.line());
    }
}
