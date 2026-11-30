use std::time::Duration;

use super::*;
use super::super::rebalance::{Pane, Veto};

fn resting() -> Pane {
    Pane {
        awaiting_user: true,
        user_here: false,
        work_in_flight: false,
        own_timer: false,
        idle_for: Duration::from_secs(600),
        since_last: None,
        move_in_flight: false,
        host_load: Some(4.0),
        helper_bound: false,
    }
}

#[test]
fn alloc_order_only_a_move_on_its_way_or_a_refusal_holds_a_timed_order() {
    assert_eq!(order_veto(&resting(), false), None);
    assert_eq!(order_veto(&Pane { move_in_flight: true, ..resting() }, false), Some(Veto::MoveOnItsWay));
    assert_eq!(order_veto(&resting(), true), Some(Veto::RefusedThere));
    // the session was told a minute before: nothing it is doing holds the switch
    for pane in [
        Pane { awaiting_user: false, ..resting() },
        Pane { user_here: true, ..resting() },
        Pane { work_in_flight: true, ..resting() },
        Pane { own_timer: true, ..resting() },
        Pane { host_load: Some(99.0), ..resting() },
        Pane { helper_bound: true, ..resting() },
    ] {
        assert_eq!(order_veto(&pane, false), None, "{pane:?}");
    }
}

#[test]
fn alloc_order_today_s_rule_keeps_its_waste_moves_unless_the_executor_acts_live() {
    assert!(!waste_is_today_s(true, Rebalance::Live));
    assert!(waste_is_today_s(true, Rebalance::DryRun));
    assert!(waste_is_today_s(true, Rebalance::Off));
    assert!(waste_is_today_s(false, Rebalance::Live));
}
