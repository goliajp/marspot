//! What the executor keeps across a restart: a rehearsed notice known
//! only from its record still leads to its switch, and a refusal counted
//! as evidence is not counted again.

use marspot_agent::sched::level2::evidence::{Added, Decision, Source};

use super::*;

#[test]
fn allocation_exec_a_notice_rehearsed_before_a_restart_leads_to_one_rehearsed_switch() {
    let r = root("notice-restart");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::B), LADDER_MAX);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW + 5, &[(441, 3, true)]), &working(), &[busy_watch()], &mut log);
    assert_eq!(events(&a, "would_notify").len(), 1);
    // the restart forgets the notice; only its record in the event log is left
    let mut y = Exec::load(&r, NOW + 6);
    assert_eq!(y.ladder.step, Step::B);
    let mut a = Allocation::new(events_dir(&r));
    for t in [600, 610, 620, 900] {
        assert!(scan(&mut y, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[busy_watch()], &mut log).is_empty());
    }
    assert_eq!(events(&a, "would_notify").len(), 1, "the notice is not written again");
    let sw = events(&a, "would_switch");
    assert!(sw.len() == 1 && sw[0].detail.contains("decided=switch:drain"), "{sw:?}");
    assert_eq!((y.ladder.dry, y.ladder.dry_notices), (1, 1), "the switch after the notice counts once toward c");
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
    assert!(y.held.is_empty(), "the decision itself is not kept");
    assert_eq!(y.held.add(refused(NOW + 7200), Some(NOW - 30)), Added::Again, "the same refusal");
    assert_eq!(y.held.add(refused(NOW + 7200), Some(NOW + 7000)), Added::Held, "a newer refusal");
    assert_eq!(y.ladder, x.ladder);
    let _ = fs::remove_dir_all(&r);
}
