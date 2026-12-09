//! The routing table's rollbacks as the executor counts them: which
//! refusals of panes the table placed count against it, and a pick at
//! the last percent that the caller acted on, and the `routed` fact
//! each live placement the caller acted on leaves.

use std::path::Path;

use crate::plugins::claudecode::allocation_adapter::Last;
use crate::plugins::claudecode::allocation_events::EventLog;
use crate::plugins::claudecode::allocation_route::{Caller, Pick, ROUTED};

use super::*;

/// A refused pane `sid` that today's rule sent to P3, moved by the caller.
fn refused(dir: &Path, sid: u64) -> Caller<'_> {
    Caller { dir, kind: "refused", sid, class: Class::Plain, today: Some(3), did: "move" }
}

/// The table placed `sid` live on P7 at `at` and the pane bound there
/// five seconds later.
fn placed(a: &mut Allocation, dir: &Path, sid: u64, at: i64, short: bool) {
    assert_eq!(Pick::To { to: 7, last: false, short, seq: 1 }.used_if(|_| true, at, &refused(dir, sid)), Some(7));
    a.last.insert(sid, Last { bound_at: Some(at + 5), ..Last::default() });
}

#[test]
fn allocation_exec_a_used_pick_leaves_a_routed_fact_and_a_dropped_one_none() {
    let r = root("routed-fact");
    let dir = events_dir(&r);
    let pick = Pick::To { to: 7, last: true, short: false, seq: 1 };
    assert_eq!(pick.used_if(|_| false, NOW, &refused(&dir, 461)), None);
    let helper = Caller { dir: &dir, kind: "helper", sid: 0, class: Class::Restricted, today: None, did: "start" };
    assert_eq!(Pick::To { to: 3, last: false, short: true, seq: 2 }.used_if(|_| true, NOW + 1, &helper), Some(3));
    assert_eq!(pick.used_if(|_| true, NOW + 2, &refused(&dir, 462)), Some(7));
    let got: Vec<_> = EventLog::new(dir.clone()).read_since(NOW - 10, NOW + 10).into_iter().filter(|e| e.kind == ROUTED).map(|e| (e.at, e.sid, e.profile, e.class, e.detail)).collect();
    assert_eq!(
        got,
        vec![
            (NOW + 1, 0, Some(3), "fable".to_string(), "for=helper today=- last=0 short=1 did=start seq=2".to_string()),
            (NOW + 2, 462, Some(7), "plain".to_string(), "for=refused today=P3 last=1 short=0 did=move seq=1".to_string()),
        ]
    );
    // the last-percent pick above is the ladder's to count; leave none behind
    crate::plugins::claudecode::allocation_route::take_placed_last();
    let _ = fs::remove_dir_all(&r);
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
        placed(&mut a, &events_dir(&r), sid, t, true);
        x.count_routes(&a, &snap(t + 600, &[(sid, 7, false)]), &[sid], &mut log);
    }
    assert_eq!((x.ladder.step, x.ladder.placed_refused.len()), (Step::B, 0), "{log:?}");
    // placed with room, refused for the five-hour window: not the table's
    placed(&mut a, &events_dir(&r), 453, NOW + 1000, false);
    let five = Snapshot { refused_five: vec![453], ..snap(NOW + 1600, &[(453, 7, false)]) };
    x.count_routes(&a, &five, &[453], &mut log);
    assert_eq!((x.ladder.step, x.ladder.placed_refused.len()), (Step::B, 0));
    // two placed with room and refused otherwise roll the table back
    for (k, sid) in [(0, 454), (1, 455)] {
        let t = NOW + 1100 + k * 200;
        placed(&mut a, &events_dir(&r), sid, t, false);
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
    let pick = Pick::To { to: 7, last: true, short: false, seq: 1 };
    assert_eq!(pick.used_if(|_| false, NOW, &refused(&events_dir(&r), 1)), None, "the caller drops it");
    x.count_routes(&a, &snap(NOW, &[]), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::B, None), "a dropped pick placed nothing");
    assert_eq!(pick.used_if(|t| t == 7, NOW + 1, &refused(&events_dir(&r), 1)), Some(7));
    x.count_routes(&a, &snap(NOW + 2, &[]), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.rolled), (Step::Shadow, Some((Step::B, Why::PlacedLast))));
    assert!(log.iter().any(|(t, l)| *t == "sched.exec.rollback" && l.starts_with("reason=placed_last from=b to=shadow")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}
