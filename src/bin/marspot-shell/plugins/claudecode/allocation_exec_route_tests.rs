//! The routing table's rollbacks as the executor counts them: which
//! refusals of panes the table placed count against it, and a pick at
//! the last percent that the caller acted on.

use crate::plugins::claudecode::allocation_adapter::Last;
use crate::plugins::claudecode::allocation_route::Pick;

use super::*;

/// The table placed `sid` live on P7 at `at` and the pane bound there
/// five seconds later.
fn placed(a: &mut Allocation, sid: u64, at: i64, short: bool) {
    assert_eq!(Pick::To { to: 7, last: false, short }.used_if(|_| true, at), Some(7));
    a.last.insert(sid, Last { bound_at: Some(at + 5), ..Last::default() });
}

#[test]
fn allocation_exec_refusals_after_short_or_five_hour_placements_do_not_roll_back() {
    let r = root("placed-short");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::B), Step::B);
    let mut log = Vec::new();
    // two panes placed short, each refused within the hour: expected
    for (k, sid) in [(0, 451), (1, 452)] {
        let t = NOW + k * 200;
        placed(&mut a, sid, t, true);
        x.count_routes(&a, &snap(t + 600, &[(sid, 7, false)]), &[sid], &mut log);
    }
    assert_eq!((x.ladder.step, x.ladder.placed_refused.len()), (Step::B, 0), "{log:?}");
    // placed with room, refused for the five-hour window: not the table's
    placed(&mut a, 453, NOW + 1000, false);
    let five = Snapshot { refused_five: vec![453], ..snap(NOW + 1600, &[(453, 7, false)]) };
    x.count_routes(&a, &five, &[453], &mut log);
    assert_eq!((x.ladder.step, x.ladder.placed_refused.len()), (Step::B, 0));
    // two placed with room and refused otherwise roll the table back
    for (k, sid) in [(0, 454), (1, 455)] {
        let t = NOW + 1100 + k * 200;
        placed(&mut a, sid, t, false);
        x.count_routes(&a, &snap(t + 600, &[(sid, 7, false)]), &[sid], &mut log);
    }
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::Shadow, Some((Step::B, Why::PlacedRefused))));
    assert!(log.iter().any(|(t, l)| *t == "sched.exec.rollback" && l.starts_with("reason=placed_refused from=b to=shadow")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_used_pick_at_the_last_percent_rolls_the_table_back() {
    let r = root("used-last");
    let a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::B), Step::B);
    let mut log = Vec::new();
    // the table's pick of a placement that said last=1
    let pick = Pick::To { to: 7, last: true, short: false };
    assert_eq!(pick.used_if(|_| false, NOW), None, "the caller drops it");
    x.count_routes(&a, &snap(NOW, &[]), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::B, None), "a dropped pick placed nothing");
    assert_eq!(pick.used_if(|t| t == 7, NOW + 1), Some(7));
    x.count_routes(&a, &snap(NOW + 2, &[]), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::Shadow, Some((Step::B, Why::PlacedLast))));
    assert!(log.iter().any(|(t, l)| *t == "sched.exec.rollback" && l.starts_with("reason=placed_last from=b to=shadow")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}
