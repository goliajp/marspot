//! The week past v5's day on stand-in fleets.

use super::super::super::tests::{acct, input, pane};
use super::*;

const SP: Spread = Spread { lo: [0.3, 0.6], hi: [1.5, 1.5], resets: [0.0; 2], fives: super::super::Fives::NONE };

#[test]
fn sched_v5_other_work_strands_fable_room_only_past_the_week_fable_cannot_use() {
    // account 1: all its week is room Fable can use; account 2: most of it is not
    let a = [acct(1, 0.5, 0.5, 100.0), acct(2, 0.9, 0.1, 100.0)];
    // Fable work the fleet's Fable room cannot hold in any scenario, and one other-work pane
    let p = [pane(1, 2, true, 0.03, 0.0), pane(2, 1, false, 0.0, 0.003)];
    let i = input(&a, &p);
    let on_fable_room = week(&i, &SP, &[2, 1]);
    assert!((on_fable_room.stranded - 0.3).abs() < 1e-9, "{on_fable_room:?}");
    assert!((on_fable_room.price_f - 1.0).abs() < 1e-9, "{on_fable_room:?}");
    let off = week(&i, &SP, &[2, 2]);
    assert_eq!(off.stranded, 0.0, "{off:?}");
    assert!(off.cost() < on_fable_room.cost());
}

#[test]
fn sched_v5_lost_room_costs_nothing_while_the_fleet_has_room_to_spare() {
    let a = [acct(1, 0.5, 0.5, 100.0), acct(2, 0.9, 0.1, 100.0)];
    let p = [pane(1, 2, true, 0.0001, 0.0), pane(2, 1, false, 0.0, 0.003)];
    let w = week(&input(&a, &p), &SP, &[2, 1]);
    assert!(w.stranded > 0.0 && w.lapsed > 0.0, "{w:?}");
    assert_eq!((w.price_f, w.price_w, w.cost()), (0.0, 0.0, 0.0));
}

#[test]
fn sched_v5_lapse_inside_the_day_is_left_to_j() {
    let a = [acct(1, 0.5, 0.2, 10.0)];
    let p = [pane(1, 1, false, 0.0, 0.001)];
    assert_eq!(week(&input(&a, &p), &SP, &[1]).lapsed, 0.0);
}
