use super::*;

const H: i64 = 3600;

fn watched() -> Watched {
    Watched { open_at: 0, dead_at: 4 * H, exempt: false, clean_per_h: 0.09, long_background: false, lost_work: 0.001, gain: 0.01, noticed_at: None }
}

fn at(t: i64) -> At {
    At { at: t, typed_at: None }
}

#[test]
fn sched_exec_notices_once_the_window_opens_and_switches_a_minute_later() {
    let w = Watched { open_at: 100, ..watched() };
    assert_eq!(decide(&w, &at(99)), Would::Wait, "not before the window");
    assert_eq!(decide(&w, &at(100)), Would::Notify);
    let n = Watched { noticed_at: Some(100), ..w };
    assert_eq!(decide(&n, &at(100 + NOTICE_S - 1)), Would::Wait);
    assert_eq!(decide(&n, &at(100 + NOTICE_S)), Would::Switch);
    // a late scan switches at once
    assert_eq!(decide(&n, &at(100 + 10 * NOTICE_S)), Would::Switch);
}

#[test]
fn sched_exec_typing_at_the_deadline_holds_the_switch_five_seconds_at_most_a_minute() {
    let n = Watched { noticed_at: Some(0), ..watched() };
    let due = NOTICE_S;
    // a keystroke a second before the deadline: the switch comes five seconds after it
    let typed = |t, k| At { at: t, typed_at: Some(k) };
    assert_eq!(decide(&n, &typed(due, due - 1)), Would::Wait);
    assert_eq!(decide(&n, &typed(due + 3, due - 1)), Would::Wait);
    assert_eq!(decide(&n, &typed(due - 1 + TYPED_QUIET_S, due - 1)), Would::Switch);
    // a keystroke well before the deadline holds nothing
    assert_eq!(decide(&n, &typed(due, due - TYPED_QUIET_S)), Would::Switch);
    // typing without a pause: the switch comes a minute past the deadline
    for t in due..due + TYPED_MAX_S {
        assert_eq!(decide(&n, &typed(t, t)), Would::Wait, "at {t}");
    }
    assert_eq!(decide(&n, &typed(due + TYPED_MAX_S, due + TYPED_MAX_S)), Would::Switch);
}

#[test]
fn sched_exec_a_record_replays_to_the_same_decision() {
    let w = Watched { noticed_at: Some(77), ..watched() };
    let b = At { at: 77 + NOTICE_S, typed_at: Some(70) };
    let (w2, b2) = parse(&words(&w, &b)).unwrap();
    assert_eq!((w2.open_at, w2.dead_at, w2.noticed_at, b2), (w.open_at, w.dead_at, w.noticed_at, b));
    let would = decide(&w, &b);
    assert_eq!(replay(&format!("to=P7 {}", record(&w, &b, would))), Some(true));
    assert_eq!(replay(&record(&w, &b, Would::Notify)), Some(false), "a record whose decision is not what its fields decide fails");
    assert_eq!(replay(&record(&Watched { noticed_at: None, ..w }, &at(5), Would::Notify)), Some(true));
    assert_eq!(replay("decided=sideways open=1"), None);
    assert_eq!(parse("open=1"), None);
}

#[test]
fn sched_exec_a_committed_switch_keeps_its_earliest_deadline() {
    const WAIT: i64 = 600;
    let mut d = Deadlines::default();
    let w = |dead_at| Watched { dead_at, ..watched() };
    let hold = |d: &mut Deadlines, sid, from, to, w, now| d.hold(sid, from, to, w, now, WAIT).0.dead_at;
    // a pass re-times the window later: the deadline held does not move
    assert_eq!(hold(&mut d, 7, 1, 3, w(4 * H), 10), 4 * H);
    d.passed();
    assert_eq!(hold(&mut d, 7, 1, 3, w(5 * H), 600), 4 * H);
    assert_eq!(hold(&mut d, 8, 1, 3, w(5 * H), 600), 5 * H, "another pane's is its own");
    d.passed();
    // an earlier one is taken; a window not yet open is left as planned
    assert_eq!(hold(&mut d, 7, 1, 3, w(3 * H), 900), 3 * H);
    assert_eq!(hold(&mut d, 8, 1, 3, Watched { open_at: 2000, ..w(9 * H) }, 900), 9 * H);
    d.passed();
    // a switch no pass handed over is forgotten, as is one to another
    // account or from another one
    assert_eq!(hold(&mut d, 8, 1, 3, w(6 * H), 1200), 6 * H);
    assert_eq!(hold(&mut d, 7, 1, 4, w(6 * H), 1200), 6 * H);
    d.passed();
    assert_eq!(hold(&mut d, 7, 2, 4, w(7 * H), 1300), 7 * H);
}

#[test]
fn sched_exec_a_pass_without_a_plan_forgets_every_deadline() {
    let mut d = Deadlines::default();
    let w = |dead_at| Watched { dead_at, ..watched() };
    assert_eq!(d.hold(7, 1, 3, w(H), 10, 600).0.dead_at, H);
    d.passed();
    // a pass with no standing plan hands nothing over
    d.passed();
    // hours later the same switch comes back with the plan's deadline,
    // not the old one, which would notice and switch at once
    let (got, stale) = d.hold(7, 1, 3, w(6 * H), 4 * H, 600);
    assert_eq!((got.dead_at, stale), (6 * H, None));
}

#[test]
fn sched_exec_a_held_deadline_long_past_restarts_from_the_plan() {
    const WAIT: i64 = 600;
    let mut d = Deadlines::default();
    let w = |dead_at| Watched { dead_at, ..watched() };
    assert_eq!(d.hold(7, 1, 3, w(H), 10, WAIT).0.dead_at, H);
    d.passed();
    // past, but inside the wait: still held
    let (got, stale) = d.hold(7, 1, 3, w(3 * H), H + WAIT, WAIT);
    assert_eq!((got.dead_at, stale), (H, None));
    d.passed();
    // past by more than the wait while the plan still hands it over:
    // dropped, the plan's value starts again and is held from there
    let (got, stale) = d.hold(7, 1, 3, w(3 * H), H + WAIT + 1, WAIT);
    assert_eq!((got.dead_at, stale), (3 * H, Some(H)));
    d.passed();
    let (got, stale) = d.hold(7, 1, 3, w(4 * H), H + WAIT + 60, WAIT);
    assert_eq!((got.dead_at, stale), (3 * H, None));
}
