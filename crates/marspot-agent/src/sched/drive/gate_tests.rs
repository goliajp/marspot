use super::*;

const BUSY: f64 = 20.0;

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
fn sched_drive_gate_a_resting_pane_may_be_moved_and_each_veto_stops_it() {
    assert_eq!(not_now(&resting(), BUSY), None);
    let cases = [
        (Pane { move_in_flight: true, ..resting() }, "a move is on its way"),
        (Pane { awaiting_user: false, ..resting() }, "it is working"),
        (Pane { user_here: true, ..resting() }, "the user is in it"),
        (Pane { work_in_flight: true, ..resting() }, "work is in flight"),
        (Pane { own_timer: true, ..resting() }, "it waits on its own timer"),
        (Pane { idle_for: Duration::from_secs(59), ..resting() }, "it wrote within the last minute"),
        (Pane { since_last: Some(Duration::from_secs(1799)), ..resting() }, "it was moved within the half hour"),
        (Pane { host_load: Some(22.5), ..resting() }, "the machine is overloaded"),
        (Pane { helper_bound: true, ..resting() }, "it is a helper or helpers work for it"),
    ];
    for (pane, why) in cases {
        assert_eq!(not_now(&pane, BUSY).map(Veto::phrase), Some(why));
    }
    assert_eq!(not_now(&Pane { since_last: Some(COOLDOWN), ..resting() }, BUSY), None);
    assert_eq!(not_now(&Pane { host_load: None, ..resting() }, BUSY), None, "no answer is not busy");
}

#[test]
fn sched_drive_gate_a_core_move_waits_on_the_pane_then_the_target_then_the_pass() {
    let working = Pane { awaiting_user: false, ..resting() };
    assert_eq!(core_held(&working, BUSY, false, true, true), Some(Veto::Working));
    assert_eq!(core_held(&working, BUSY, true, true, true), Some(Veto::ScreenBusy), "resting by the state machine, its screen moves");
    assert_eq!(core_held(&resting(), BUSY, true, true, true), Some(Veto::ShortThere));
    assert_eq!(core_held(&resting(), BUSY, true, false, true), Some(Veto::AnotherMoved));
    assert_eq!(core_held(&resting(), BUSY, true, false, false), None);
}
