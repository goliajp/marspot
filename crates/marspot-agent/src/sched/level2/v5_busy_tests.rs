//! An other-model pane whose background work never ended, every number
//! made up.  For over eight hours a rule wanted it moved off an account
//! whose week the pane was using up beside Fable room, to one with more
//! room, and every time its background work held the move back: each
//! switch was charged the pane's speed for the hours its background
//! work had lived.
//!
//! Background shells and watch loops use no quota while they run, so a
//! switch loses only the turn in flight, as `drive::input` counts it
//! now: two hours of background work weigh no more on the move than
//! none, and the notice's minute that turn ran is charged once.

use super::super::super::objective::REFUSAL_STALL_S;
use super::super::super::tests::{acct, input, pane};
use super::super::super::{Account, Pane};
use super::super::{exit, refusal};
use super::*;
use crate::sched::drive::input::in_flight;

fn four() -> [Account; 4] {
    [acct(21, 0.08, 0.0, 100.0), acct(22, 0.05, 0.0, 12.0), acct(23, 0.62, 0.3, 155.0), acct(24, 0.72, 0.33, 106.0)]
}

/// The pane at `speed` weeks an hour, its background work long-lived or
/// not, its lost work counted as `drive::input` counts it.
fn fleet(speed: f64, long_background: bool) -> Vec<Pane> {
    let busy = Pane { long_background, ..pane(91, 23, false, 0.0, speed) };
    vec![busy, pane(92, 23, true, 0.015, 0.0), pane(93, 23, false, 0.0, 0.004), pane(94, 24, true, 0.0015, 0.0), pane(95, 24, false, 0.0, 0.006)]
}

fn best(p: &[Pane]) -> Move {
    let a = four();
    moves(&input(&a, p), &SP, &[], |i| p[i].sid == 91, |_, _| true).into_iter().next().expect("a move")
}

#[test]
fn sched_v5_hours_of_background_work_do_not_hold_a_move_back() {
    for speed in [0.006, 0.009, 0.012, 0.015, 0.02] {
        let idle = fleet(speed, false);
        assert_eq!(idle[0].lost_work, in_flight(idle[0].speed));
        let free = best(&idle);
        assert_eq!(free.to, 24);
        assert!(free.value.abs() < 0.005, "{}", free.line());
        // the rewrite and one minute of the pane's work, not two
        assert!((free.switch - (idle[0].rewrite + speed / 60.0)).abs() < 1e-15, "{}", free.line());
        assert!((exit(&idle[0], 1.0) - free.switch).abs() < 1e-15);
        let busy = best(&fleet(speed, true));
        assert_eq!((busy.to, busy.switch, busy.value), (free.to, free.switch, free.value), "{} | {}", free.line(), busy.line());
    }
}

#[test]
fn sched_v5_a_refusal_throws_no_turn_in_flight_away() {
    let p = pane(91, 23, false, 0.0, 0.012);
    assert!(p.lost_work > 0.0);
    let stall = REFUSAL_STALL_S / 3600.0 * 0.012;
    assert!((refusal(&p) - (p.rewrite + stall)).abs() < 1e-15);
    assert_eq!(exit(&p, 0.0), refusal(&p));
}
