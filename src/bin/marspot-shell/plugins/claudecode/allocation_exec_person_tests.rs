//! The ladder's settings on the executor: a person's rollback and cap
//! take a live ladder back to the dry run on the next pass, and no
//! switch is ordered after them.

use marspot_agent::sched::level2::ladder::Word;

use super::*;

fn with(x: &mut Exec, a: &mut Allocation, s: &Snapshot, p: Person, log: &mut Vec<(&'static str, String)>) -> Vec<Order> {
    let w = [watch()];
    let sc = Scan { watches: &w, lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: p, full: 0 };
    let o = x.step(a, s, &quiet(false), &sc, log);
    deliver(x);
    o
}

fn rollback(stamp: i64) -> Person {
    Person { rollback: Some((stamp, Word::new("hold_at_b"))), ..Person::default() }
}

#[test]
fn allocation_exec_a_persons_rollback_at_d_takes_the_ladder_to_b_and_no_switch_follows() {
    let r = root("manual");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder { since: NOW, ..at(Step::D) }, Step::E);
    let mut log = Vec::new();
    with(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), Person::default(), &mut log);
    assert_eq!(events(&a, "told").len(), 1, "live at d: the session is told");
    log.clear();
    let o = with(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), rollback(NOW + 30), &mut log);
    assert!(o.is_empty(), "no switch after the rollback: {o:?}");
    let line = log.iter().find(|(t, _)| *t == "sched.exec.rollback").map(|l| l.1.clone()).unwrap_or_default();
    assert!(line.starts_with("reason=manual:hold_at_b from=d to=b step=b "), "{log:?}");
    assert!(log.iter().any(|(t, l)| *t == "sched.switch.cancelled" && l.contains("why=rolled_back")), "the told session carries on: {log:?}");
    assert!(!log.iter().any(|(t, _)| *t == "sched.switch.order"), "{log:?}");
    assert_eq!((x.ladder.step, x.ladder.rollback_at), (Step::B, NOW + 30));
    // the same stamp on later passes and after a restart applies once
    log.clear();
    let o = with(&mut x, &mut a, &snap(NOW + 2 * NOTICE_S, &[(441, 3, true)]), rollback(NOW + 30), &mut log);
    assert!(o.is_empty() && !log.iter().any(|(t, _)| *t == "sched.exec.rollback"), "{log:?}");
    x.save(1, &mut log);
    let mut y = Exec::load(&r, NOW + 200);
    assert_eq!((y.ladder.step, y.ladder.rollback_at, y.ladder.rolled.map(|w| w.1.word().into_owned())), (Step::B, NOW + 30, Some("manual:hold_at_b".into())));
    log.clear();
    with(&mut y, &mut a, &snap(NOW + 200, &[]), rollback(NOW + 30), &mut log);
    assert!(!log.iter().any(|(t, _)| *t == "sched.exec.rollback"), "{log:?}");
    // a reset stamped before the rollback does not release it; one after does
    with(&mut y, &mut a, &snap(NOW + 210, &[]), Person { reset: Some(NOW + 10), ..rollback(NOW + 30) }, &mut log);
    assert!(y.ladder.rolled.is_some());
    with(&mut y, &mut a, &snap(NOW + 220, &[]), Person { reset: Some(NOW + 40), ..rollback(NOW + 30) }, &mut log);
    assert_eq!((y.ladder.step, y.ladder.rolled), (Step::B, None));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_persons_rollback_and_cap_together_at_d_roll_back_from_d() {
    let r = root("manual-capped");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder { since: NOW, ..at(Step::D) }, Step::E);
    let mut log = Vec::new();
    with(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), Person::default(), &mut log);
    assert_eq!(events(&a, "told").len(), 1, "live at d: the session is told");
    log.clear();
    let o = with(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), Person { cap: Step::B, ..rollback(NOW + 30) }, &mut log);
    assert!(o.is_empty(), "no switch after the rollback: {o:?}");
    let line = log.iter().find(|(t, _)| *t == "sched.exec.rollback").map(|l| l.1.clone()).unwrap_or_default();
    assert!(line.starts_with("reason=manual:hold_at_b from=d to=b step=b "), "{log:?}");
    assert!(log.iter().any(|(t, l)| *t == "sched.switch.cancelled" && l.contains("why=rolled_back")), "{log:?}");
    assert!(log.iter().any(|(t, l)| *t == "sched.gate.capped" && l.contains("held=0")), "the rollback already took it to b: {log:?}");
    assert!(!log.iter().any(|(_, l)| l.contains("why=not_live")), "{log:?}");
    assert_eq!((x.ladder.step, x.ladder.rollback_at), (Step::B, NOW + 30));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_persons_cap_holds_a_live_ladder_and_is_logged_once() {
    let r = root("capped");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder { since: NOW, ..at(Step::D) }, Step::E);
    let mut log = Vec::new();
    with(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), Person::default(), &mut log);
    assert!(!log.iter().any(|(t, _)| *t == "sched.gate.capped"), "no cap set: {log:?}");
    let b = Person { cap: Step::B, ..Person::default() };
    for k in 0..3 {
        let o = with(&mut x, &mut a, &snap(NOW + NOTICE_S + k, &[(441, 3, true)]), b, &mut log);
        assert!(o.is_empty(), "held at b: only the dry run");
        assert_eq!((x.ladder.step, x.live(), x.ladder.rolled), (Step::B, false, None));
    }
    let capped: Vec<&String> = log.iter().filter(|(t, _)| *t == "sched.gate.capped").map(|l| &l.1).collect();
    assert_eq!(capped.len(), 1, "{log:?}");
    assert!(capped[0].starts_with("max=b by=setting held=1 step=b "), "{capped:?}");
    assert!(log.iter().any(|(t, l)| *t == "sched.switch.cancelled" && l.contains("why=not_live")), "{log:?}");
    // enough pairs do not climb past the cap; lifting it lets the ladder climb
    x.ladder.dry = 99;
    x.ladder.dry_notices = 99;
    with(&mut x, &mut a, &snap(NOW + 300, &[]), b, &mut log);
    assert_eq!(x.ladder.step, Step::B);
    log.clear();
    with(&mut x, &mut a, &snap(NOW + 310, &[]), Person::default(), &mut log);
    assert!(log.iter().any(|(t, l)| *t == "sched.gate.capped" && l.starts_with("max=e by=setting held=0 ")), "{log:?}");
    assert_eq!(x.ladder.step, Step::C);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_opens_c_on_enough_pairs_up_to_its_cap() {
    let r = root("count");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::B), LADDER_MAX);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, false)]), &working(), &[watch()], &mut log);
    assert_eq!(events(&a, "would_notify").len(), 1);
    assert_eq!((x.ladder.dry, x.ladder.dry_notices), (0, 0), "a notice alone is not a pair");
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S - 1, &[(441, 3, false)]), &working(), &[watch()], &mut log);
    assert!(events(&a, "would_switch").is_empty(), "inside the minute");
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, false)]), &working(), &[watch()], &mut log);
    assert_eq!((x.ladder.dry, x.ladder.dry_notices), (1, 1));
    // enough pairs do not open c above a cap at b
    x.ladder.dry = 20;
    x.ladder.dry_notices = 20;
    x.top = Step::B;
    scan(&mut x, &mut a, &snap(NOW + 700, &[]), &quiet(false), &[], &mut log);
    assert_eq!(x.ladder.step, Step::B);
    x.top = LADDER_MAX;
    log.clear();
    scan(&mut x, &mut a, &snap(NOW + 710, &[]), &quiet(false), &[], &mut log);
    assert_eq!(x.ladder.step, Step::C);
    assert!(log.iter().any(|(t, l)| *t == "sched.gate.advance" && l.starts_with("step=c from=b ")), "{log:?}");
    x.ladder = at(Step::E);
    x.save(1, &mut log);
    let held = Exec::load(&r, NOW);
    assert_eq!(held.ladder.step, Step::E);
    assert!(!held.start.iter().any(|(t, _)| *t == "sched.gate.capped"), "{:?}", held.start);
    let _ = fs::remove_dir_all(&r);
}
