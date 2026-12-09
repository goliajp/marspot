//! Each rollback condition met by the executor itself, from the notices
//! it sent, the switches it ordered and the starts the main thread
//! reported, and the calls-off that answer a notice so that no rollback
//! follows.

use marspot_term::id_hash::IdMap;
use marspot_agent::sched::level2::exec_gate::{NOTICE_ANSWER_S, RESUME_S, Rollback};

use super::*;

/// The rollback the executor holds; a rolled-back executor is the dry
/// run again and orders nothing.
fn rolled(x: &Exec) -> Option<Rollback> {
    if x.ladder.rolled.is_some() {
        assert!(x.ladder.dry_run() && !x.live(), "{:?}", x.ladder);
    }
    match x.ladder.rolled {
        Some((Step::C, Why::Exec(r))) if x.ladder.step == Step::B => Some(r),
        _ => None,
    }
}

/// An executor at C that told 441 at `NOW` and ordered it from P3 to P7
/// at `NOW + NOTICE_S`.
fn ordered(name: &str) -> (PathBuf, Allocation, Exec, Vec<(&'static str, String)>) {
    let r = root(name);
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    let o = scan(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(o.len(), 1);
    (r, a, x, log)
}

#[test]
fn allocation_exec_rolls_back_when_a_switched_pane_does_not_come_back() {
    let (r, mut a, mut x, mut log) = ordered("noresume");
    started(441, NOW + NOTICE_S + 2);
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S + 5, &[]), &quiet(false), &[], &mut log);
    assert_eq!(x.ladder.step, Step::C, "still inside its two minutes");
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S + 3 + RESUME_S, &[]), &quiet(false), &[], &mut log);
    assert_eq!(rolled(&x), Some(Rollback::NoResume));
    assert_eq!(x.ladder.done, 0, "a switch whose pane did not come back is no evidence");
    assert!(log.iter().any(|(t, l)| *t == "sched.exec.rollback" && l.starts_with("reason=no_resume from=c to=b")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_rolls_back_on_a_second_switch_inside_the_stay() {
    let (r, mut a, mut x, mut log) = ordered("twice");
    started(441, NOW + NOTICE_S + 2);
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S + 5, &[(441, 7, true)]), &quiet(false), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.done), (Step::C, 1));
    let back = Watch { from: 7, to: 3, ..watch() };
    scan(&mut x, &mut a, &snap(NOW + 3600, &[(441, 7, true)]), &quiet(false), &[back], &mut log);
    let o = scan(&mut x, &mut a, &snap(NOW + 3600 + NOTICE_S, &[(441, 7, true)]), &quiet(false), &[back], &mut log);
    assert_eq!(o.len(), 1, "{o:?}");
    started(441, NOW + 3601 + NOTICE_S);
    scan(&mut x, &mut a, &snap(NOW + 3610 + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert_eq!(rolled(&x), Some(Rollback::TwiceInStay));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_rolls_back_on_a_switch_without_a_delivered_notice_a_minute_before() {
    let (r, mut a, mut x, mut log) = ordered("unsafe");
    // an order whose notice the executor never saw delivered
    x.pending[0].order.noticed_at = None;
    started(441, NOW + NOTICE_S + 2);
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S + 5, &[(441, 7, true)]), &quiet(false), &[], &mut log);
    assert_eq!(rolled(&x), Some(Rollback::Unsafe));
    // and one delivered less than a minute before the start
    let (r2, mut a2, mut y, mut log2) = ordered("unsafe2");
    y.pending[0].order.noticed_at = Some(NOW + 10);
    started(441, NOW + NOTICE_S + 2);
    scan(&mut y, &mut a2, &snap(NOW + NOTICE_S + 5, &[(441, 7, true)]), &quiet(false), &[], &mut log2);
    assert_eq!(rolled(&y), Some(Rollback::Unsafe));
    let _ = fs::remove_dir_all(&r);
    let _ = fs::remove_dir_all(&r2);
}

#[test]
fn allocation_exec_rolls_back_on_more_unforeseen_refusals_than_before() {
    let r = root("refusals");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder { refusals_before: 1, ..at(Step::C) }, Step::E);
    let mut log = Vec::new();
    let with = |n| Scan { watches: &[], lim: &Limits::BALANCED, unforeseen: n, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    x.step(&mut a, &snap(NOW, &[]), &quiet(false), &with(1), &mut log);
    assert_eq!(x.ladder.step, Step::C);
    x.step(&mut a, &snap(NOW + 1, &[]), &quiet(false), &with(2), &mut log);
    assert_eq!(rolled(&x), Some(Rollback::Refusals));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_rolls_back_on_a_notice_followed_by_no_switch_or_cancel() {
    let r = root("unanswered");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    // the executor has no room for another order, so neither switches nor cancels
    let fill = |i: u64| Pending { order: Order { sid: 1000 + i, from: 3, to: 7, noticed_at: None }, at: NOW + NOTICE_ANSWER_S + 10 };
    x.pending = (0..CAP as u64).map(fill).collect();
    scan(&mut x, &mut a, &snap(NOW + NOTICE_ANSWER_S, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(x.ladder.step, Step::C, "still inside the minute and the typing grace");
    scan(&mut x, &mut a, &snap(NOW + NOTICE_ANSWER_S + 1, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(rolled(&x), Some(Rollback::Unanswered));
    assert!(log.iter().any(|(t, l)| *t == "sched.switch.cancelled" && l.contains("why=rolled_back")), "the session hears to carry on: {log:?}");
    let _ = fs::remove_dir_all(&r);
}

fn cancels(a: &Allocation, why: &str) -> usize {
    events(a, "switch").iter().filter(|e| e.detail == format!("to=P7 cancelled why={why} told=1") || e.detail == format!("to=P7 cancelled why={why} told=0")).count()
}

#[test]
fn allocation_exec_switching_set_off_inside_the_minute_answers_the_notice() {
    let r = root("set-off");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    let w = [watch()];
    let off = Scan { watches: &w, lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: false, person: Person::default(), full: 0 };
    for t in [30, NOTICE_ANSWER_S + 1, 3 * NOTICE_ANSWER_S] {
        assert!(x.step(&mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &off, &mut log).is_empty());
    }
    assert_eq!(cancels(&a, "set_off"), 1, "{:?}", events(&a, "switch"));
    assert!(x.noticed.is_empty() && x.notices.iter().all(|n| n.1));
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::C, None), "answered, not unanswered");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_feed_out_past_the_deadline_cancels_the_switch_and_rolls_nothing_back() {
    let r = root("feed-gap");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    let gap = |t: i64| Snapshot { feed_at: None, panes: Vec::new(), ..snap(t, &[]) };
    for t in [NOTICE_S, NOTICE_ANSWER_S - 1] {
        assert!(scan(&mut x, &mut a, &gap(NOW + t), &quiet(false), &[watch()], &mut log).is_empty());
        assert_eq!(cancels(&a, "feed_gap"), 0, "the switch may still come while the typing grace runs");
    }
    scan(&mut x, &mut a, &gap(NOW + NOTICE_ANSWER_S), &quiet(false), &[watch()], &mut log);
    assert_eq!(cancels(&a, "feed_gap"), 1);
    scan(&mut x, &mut a, &gap(NOW + 3 * NOTICE_ANSWER_S), &quiet(false), &[watch()], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::C, None));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_retargeted_notice_that_meets_typing_rolls_nothing_back() {
    let r = root("retarget");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    let eight = Watch { to: 8, ..watch() };
    let typed = |t: i64| IdMap::from_iter([(441, Hold { typed_at: Some(t), ..hold(false, false) })]);
    scan(&mut x, &mut a, &snap(NOW + 30, &[(441, 3, true)]), &quiet(false), &[eight], &mut log);
    assert_eq!(cancels(&a, "retargeted"), 1, "{:?}", events(&a, "switch"));
    assert_eq!(events(&a, "told").len(), 2, "told again, of P8");
    // typing holds the new switch to its last minute
    let mut orders = Vec::new();
    for t in (30 + NOTICE_S..=30 + NOTICE_S + TYPED_MAX_S).step_by(10) {
        orders = scan(&mut x, &mut a, &snap(NOW + t, &[(441, 3, true)]), &typed(NOW + t), &[eight], &mut log);
        assert!(x.ladder.rolled.is_none(), "at {t}");
    }
    assert_eq!(orders, vec![Order { sid: 441, from: 3, to: 8, noticed_at: Some(NOW + 30) }]);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_called_off_at_c_is_answered_and_rolls_nothing_back() {
    // the user came to the pane after the notice
    let r = root("attended");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    scan(&mut x, &mut a, &snap(NOW + 30, &[(441, 3, true)]), &quiet(true), &[watch()], &mut log);
    assert!(x.cancelled.contains(&441));
    assert!(events(&a, "switch").iter().any(|e| e.detail.contains("cancelled why=attended told=1")), "{:?}", events(&a, "switch"));
    scan(&mut x, &mut a, &snap(NOW + 1 + NOTICE_ANSWER_S, &[(441, 3, true)]), &quiet(true), &[watch()], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::C, None));
    // the pane left P3 some other way inside the minute
    let r3 = root("moved");
    let mut a3 = Allocation::new(events_dir(&r3));
    let mut z = exec_at(&r3, at(Step::C), Step::E);
    scan(&mut z, &mut a3, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    scan(&mut z, &mut a3, &snap(NOW + 20, &[(441, 8, true)]), &quiet(false), &[watch()], &mut log);
    assert!(log.iter().any(|(t, l)| *t == "sched.switch.cancelled" && l.contains("why=moved_elsewhere")), "{log:?}");
    scan(&mut z, &mut a3, &snap(NOW + 1 + NOTICE_ANSWER_S, &[(441, 8, true)]), &quiet(false), &[], &mut log);
    assert_eq!(z.ladder.rolled, None);
    // the main thread declined the order: a minute later the session hears to carry on
    let (r2, mut a2, mut y, mut log2) = ordered("declined");
    scan(&mut y, &mut a2, &snap(NOW + 2 * NOTICE_S + 1, &[(441, 3, true)]), &quiet(false), &[], &mut log2);
    assert!(y.cancelled.contains(&441));
    assert!(log2.iter().any(|(t, l)| *t == "sched.switch.cancelled" && l.contains("why=declined")), "{log2:?}");
    scan(&mut y, &mut a2, &snap(NOW + 1 + 3 * NOTICE_ANSWER_S, &[(441, 3, true)]), &quiet(false), &[], &mut log2);
    assert_eq!((y.ladder.step, y.ladder.rolled), (Step::C, None));
    for d in [r, r2, r3] {
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn allocation_exec_a_notice_whose_window_the_next_pass_moves_on_is_called_off() {
    // the pass that told 441 pinned it, and the next pass re-timed its
    // switch to the pin's end: nothing watches it inside the minute
    let r = root("moved-on");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    deliver(&x);
    assert_eq!(events(&a, "told").len(), 1);
    let later = Watch { w: Watched { open_at: NOW + 3600, ..watch().w }, ..watch() };
    for t in [32, NOTICE_S + 4, NOTICE_S + 39, NOTICE_ANSWER_S + 1] {
        assert!(scan(&mut x, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[later], &mut log).is_empty(), "at {t}");
    }
    assert_eq!(cancels(&a, "no_longer_planned"), 1, "{:?}", events(&a, "switch"));
    assert!(x.noticed.is_empty() && x.notices.iter().all(|n| n.1));
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::C, None), "answered, not unanswered: {log:?}");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_pane_placed_by_hand_after_its_notice_hears_to_carry_on_and_is_not_switched() {
    let r = root("picked");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(events(&a, "told").len(), 1);
    // the person switched the pane by hand inside the notice's minute; the plan still holds the switch
    handed::picked_now(441);
    let o = scan(&mut x, &mut a, &snap(NOW + 20, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert!(o.is_empty() && x.cancelled.contains(&441));
    assert_eq!(cancels(&a, "picked"), 1, "{:?}", events(&a, "switch"));
    assert!(x.noticed.is_empty());
    for t in [NOTICE_S + 1, NOTICE_S + 60, NOTICE_ANSWER_S + 1] {
        assert!(scan(&mut x, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log).is_empty(), "at {t}");
    }
    assert_eq!(events(&a, "told").len(), 1, "no second notice");
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::C, None), "answered: {log:?}");
    let _ = fs::remove_dir_all(&r);
}

/// While the main thread counts down before the order it is handed over
/// on every scan and not declined, past the minute; once the count
/// stops it is no longer handed over and is declined a minute later.
#[test]
fn allocation_exec_an_order_counted_down_is_handed_over_again_until_the_count_stops() {
    let (r, mut a, mut x, mut log) = ordered("counting");
    let mut t = NOW + NOTICE_S;
    for _ in 0..4 {
        counting(441);
        t += 30;
        let o = scan(&mut x, &mut a, &snap(t, &[(441, 3, true)]), &quiet(false), &[], &mut log);
        assert_eq!(o.iter().map(|o| (o.sid, o.from, o.to)).collect::<Vec<_>>(), vec![(441, 3, 7)], "{log:?}");
    }
    assert!(!log.iter().any(|(t, _)| *t == "sched.switch.declined"), "{log:?}");
    t += 30;
    assert!(scan(&mut x, &mut a, &snap(t, &[(441, 3, true)]), &quiet(false), &[], &mut log).is_empty(), "no count: not again");
    scan(&mut x, &mut a, &snap(t + 61, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert!(log.iter().any(|(t, l)| *t == "sched.switch.declined" && l.starts_with("sid=441")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_live_placement_at_the_last_percent_rolls_the_table_back() {
    let r = root("placed-last");
    let mut x = exec_at(&r, at(Step::B), Step::B);
    let mut log = Vec::new();
    x.placed_last(&[], &mut log);
    assert!(log.is_empty() && x.ladder.step == Step::B);
    x.placed_last(&[NOW], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::Shadow, Some((Step::B, Why::PlacedLast))));
    assert!(log.iter().any(|(t, l)| *t == "sched.exec.rollback" && l.starts_with("reason=placed_last from=b to=shadow")), "{log:?}");
    // from C the executor's own rollbacks hold
    let mut c = exec_at(&r, at(Step::C), Step::E);
    c.placed_last(&[NOW], &mut log);
    assert_eq!((c.ladder.step, c.ladder.rolled), (Step::C, None));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_used_pick_at_the_last_percent_rolls_the_table_back() {
    use crate::plugins::claudecode::allocation_route::Pick;
    let r = root("used-last");
    let a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::B), Step::B);
    let mut log = Vec::new();
    // the table's pick of a placement that said last=1
    let pick = Pick::To { to: 7, last: true };
    assert_eq!(pick.used_if(|_| false, NOW), None, "the caller drops it");
    x.count_routes(&a, &snap(NOW, &[]), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::B, None), "a dropped pick placed nothing");
    assert_eq!(pick.used_if(|t| t == 7, NOW + 1), Some(7));
    x.count_routes(&a, &snap(NOW + 2, &[]), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::Shadow, Some((Step::B, Why::PlacedLast))));
    assert!(log.iter().any(|(t, l)| *t == "sched.exec.rollback" && l.starts_with("reason=placed_last from=b to=shadow")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}
