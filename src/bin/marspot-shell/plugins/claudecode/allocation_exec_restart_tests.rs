//! What the executor keeps across a restart: a notice known only from
//! the event log still leads to its switch at the first deadline, with
//! no second notice, live or rehearsed; a refusal counted as evidence is
//! not counted again; and a routing decision held is judged once.

use marspot_agent::sched::level2::evidence::{Added, Decision, Source};
use marspot_agent::sched::level2::exec_gate::NOTICE_ANSWER_S;

use super::*;

/// An executor at C that told 441 at `NOW` it moves to P7, and, when
/// `delivered`, saw the inbox take it on its next scan; then a restart.
fn told_then_restarted(name: &str, delivered: bool) -> (PathBuf, Exec, Vec<(&'static str, String)>) {
    let r = root(name);
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    let sc = Scan { watches: &[watch()], lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    x.step(&mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &sc, &mut log);
    if delivered {
        deliver(&x);
    }
    x.step(&mut a, &snap(NOW + 5, &[(441, 3, true)]), &quiet(false), &sc, &mut log);
    x.save(1, &mut log);
    // the restart forgets the notice; only the facts are left, and the
    // pass that rebuilds the plan has not run: the executor starts with
    // no switch to watch, as `ExecRun::new` does
    (r.clone(), Exec::load(&r, NOW + 30), log)
}

#[test]
fn allocation_exec_a_notice_sent_before_a_restart_switches_at_its_deadline_without_a_second() {
    let (r, mut y, mut log) = told_then_restarted("told-restart", true);
    let mut a = Allocation::new(events_dir(&r));
    assert_eq!(events(&a, "delivered").len(), 1, "the delivery is a fact of its own");
    assert!(scan(&mut y, &mut a, &snap(NOW + 30, &[(441, 3, true)]), &quiet(false), &[], &mut log).is_empty());
    assert!(events(&a, "switch").is_empty(), "the notice keeps its switch without the plan: {:?}", events(&a, "switch"));
    assert_eq!(events(&a, "told").len(), 1, "no second notice");
    assert_eq!(y.told_until(), vec![(441, 7, NOW + NOTICE_S + TYPED_MAX_S)], "the plan is told not to miss it");
    let o = scan(&mut y, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert_eq!(o, vec![order(NOW)], "at the original deadline");
    assert!(y.ladder.rolled.is_none());
    // a notice a switch fact already followed is not read back
    let mut z = Exec::load(&r, NOW + 90);
    let mut a = Allocation::new(events_dir(&r));
    scan(&mut z, &mut a, &snap(NOW + 90, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert!(z.noticed.is_empty());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_read_back_is_carried_by_the_rebuilt_plans_open_window_to_the_same_account() {
    let (r, mut y, mut log) = told_then_restarted("told-replanned", true);
    let mut a = Allocation::new(events_dir(&r));
    // the rebuilt plan has the pane's open window to P7, and a later one
    let later = Watch { w: Watched { open_at: NOW + 3600, ..watch().w }, to: 5, ..watch() };
    assert!(scan(&mut y, &mut a, &snap(NOW + 30, &[(441, 3, true)]), &quiet(false), &[later, watch()], &mut log).is_empty());
    assert!(events(&a, "switch").is_empty() && events(&a, "told").len() == 1, "kept, no second notice");
    let o = scan(&mut y, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW)], "at the original deadline");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_read_back_is_called_off_when_the_rebuilt_plans_window_is_not_open_yet() {
    let (r, mut y, mut log) = told_then_restarted("told-later", true);
    let mut a = Allocation::new(events_dir(&r));
    let later = Watch { w: Watched { open_at: NOW + 3600, ..watch().w }, ..watch() };
    for t in [30, NOTICE_S, NOTICE_S + 10] {
        assert!(scan(&mut y, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[later], &mut log).is_empty());
    }
    let sw = events(&a, "switch");
    assert!(sw.len() == 1 && sw[0].detail == "to=P7 cancelled why=no_longer_planned told=1", "{sw:?}");
    assert!(y.noticed.is_empty() && y.notices.iter().all(|n| n.1), "answered: condition 5 does not fire");
    // nothing rolls back once the answer window is over either
    scan(&mut y, &mut a, &snap(NOW + 30 + NOTICE_ANSWER_S, &[(441, 3, true)]), &quiet(false), &[later], &mut log);
    assert!(y.ladder.rolled.is_none());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_not_delivered_before_a_restart_is_called_off_at_its_deadline() {
    let (r, mut y, mut log) = told_then_restarted("undelivered-restart", false);
    let mut a = Allocation::new(events_dir(&r));
    assert!(events(&a, "delivered").is_empty());
    let sc = Scan { watches: &[], lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    assert!(y.step(&mut a, &snap(NOW + 30, &[(441, 3, true)]), &quiet(false), &sc, &mut log).is_empty());
    assert!(y.step(&mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &sc, &mut log).is_empty(), "no switch without a delivered notice");
    assert!(events(&a, "switch").iter().any(|e| e.detail == "to=P7 cancelled why=undelivered told=0"), "the session never heard it: {:?}", events(&a, "switch"));
    assert!(y.ladder.rolled.is_none());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_the_plan_dropped_is_written_off_and_not_read_back() {
    let r = root("dropped-restart");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    scan(&mut x, &mut a, &snap(NOW + 10, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert!(events(&a, "switch").iter().any(|e| e.detail == "to=P7 cancelled why=no_longer_planned told=1"), "{:?}", events(&a, "switch"));
    let mut y = Exec::load(&r, NOW + 20);
    let mut a = Allocation::new(events_dir(&r));
    scan(&mut y, &mut a, &snap(NOW + 20, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert!(y.noticed.is_empty(), "a cancelled notice is not live after a start");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_rehearsed_before_a_restart_leads_to_one_rehearsed_switch() {
    let r = root("notice-restart");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::B), LADDER_MAX);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, false)]), &working(), &[watch()], &mut log);
    assert_eq!(events(&a, "would_notify").len(), 1);
    let mut y = Exec::load(&r, NOW + 6);
    assert_eq!(y.ladder.step, Step::B);
    let mut a = Allocation::new(events_dir(&r));
    for t in [30, NOTICE_S, NOTICE_S + 10, 900] {
        assert!(scan(&mut y, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log).is_empty());
    }
    assert_eq!(events(&a, "would_notify").len(), 1, "the notice is not written again");
    let sw = events(&a, "would_switch");
    assert!(sw.len() == 1 && sw[0].at == NOW + NOTICE_S && sw[0].detail.contains("decided=switch"), "{sw:?}");
    assert_eq!((y.ladder.dry, y.ladder.dry_notices), (1, 1), "the pair counts once toward c");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_counted_refusal_is_not_counted_again_after_a_restart() {
    let r = root("counted-restart");
    let mut x = exec_at(&r, Ladder::default(), LADDER_MAX);
    let mut log = Vec::new();
    let refused = |at| Decision { kind: Source::Refused, at, sid: Some(441), class: Class::Plain, table: 3, today: Some(7), wrong: false };
    assert_eq!(x.held.add(refused(NOW), Some(NOW - 30)), Added::Held);
    x.save(0, &mut log);
    let mut y = Exec::load(&r, NOW + 7200);
    assert_eq!(y.held.len(), 1, "the decision is kept too, its window long over");
    assert_eq!(y.held.add(refused(NOW + 7200), Some(NOW - 30)), Added::Again, "the same refusal");
    assert_eq!(y.held.add(refused(NOW + 7200), Some(NOW + 7000)), Added::Held, "a newer refusal");
    assert_eq!(y.ladder, x.ladder);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_decision_held_before_a_restart_is_counted_once_after_it() {
    let r = root("held-restart");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder::default(), LADDER_MAX);
    let mut log = Vec::new();
    let pane = Decision { kind: Source::Pane, at: NOW, sid: Some(483), class: Class::Plain, table: 3, today: Some(7), wrong: false };
    assert_eq!(x.held.add(pane, None), Added::Held);
    // a scan inside the window reads both accounts, then the shell restarts
    scan(&mut x, &mut a, &snap(NOW + 600, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    let mut y = Exec::load(&r, NOW + 900);
    assert_eq!(y.held.len(), 1, "the decision survives the restart");
    let judged = |log: &[(&'static str, String)]| log.iter().filter(|(t, l)| *t == "sched.gate.evidence" && l.contains("sid=483")).cloned().collect::<Vec<_>>();
    assert!(judged(&log).is_empty(), "not judged before its window is over");
    for t in [1800, 3600, 3700] {
        scan(&mut y, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    }
    let once = judged(&log);
    assert!(once.len() == 1 && once[0].1.starts_with("kind=pane verdict=good why=held run=1/20"), "{once:?}");
    assert_eq!((y.ladder.route_run, y.ladder.ev_placed), (1, 1));
    // and a second restart has nothing left to judge
    let mut z = Exec::load(&r, NOW + 3800);
    assert!(z.held.is_empty());
    scan(&mut z, &mut a, &snap(NOW + 3800, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert_eq!(judged(&log).len(), 1);
    assert_eq!(z.ladder.route_run, 1);
    let _ = fs::remove_dir_all(&r);
}
