use super::*;
use crate::plugins::claudecode::allocation_exec::Person;
use marspot_agent::sched::drive::notices;
use marspot_agent::sched::level2::ladder::{Ladder, Step};

/// At C with switching set off nothing is told or rehearsed, yet the
/// plan holds a switch whose window opens later for the notice a live
/// executor would give at its opening: the pass after its short window
/// closed, and before the notice would run out, does not call it missed
/// and pin the pane, and no pass records a notice or a switch or orders
/// a move.  The plan's switch is the one a first search places; its
/// window is set to open in 30 seconds and close 10 seconds later.
#[test]
fn allocation_level2_at_c_with_switching_off_the_plan_holds_a_short_later_window_and_nothing_moves() {
    let r = root("hold-off");
    let gate = r.join("sched").join("gate.txt");
    fs::create_dir_all(gate.parent().unwrap()).unwrap();
    fs::write(&gate, Ladder { step: Step::C, ..Ladder::default() }.encode()).unwrap();
    let mut a = Allocation::new(events_dir(&r));
    let (snap, view, fc) = scene();
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let mut pp = PanePlan::new(&r);
    let holds: IdMap<u64, Hold> = snap.panes.iter().map(|p| (p.sid, Hold::default())).collect();
    let mut log = pp.scan(&mut a, &snap, &view, Some(&fc), cp.last());
    let w = *pp.run.watch.first().unwrap_or_else(|| panic!("the plan holds no switch: {:?}", pp.run.watch));
    let (open, dead) = (NOW + 30, NOW + 40);
    for s in pp.drive.standing.switches.iter_mut().filter(|s| s.sid == w.sid && s.order == 0) {
        (s.open_at, s.dead_at) = (open, dead);
    }
    for x in pp.run.watch.iter_mut().filter(|x| x.sid == w.sid) {
        (x.w.open_at, x.w.dead_at) = (open, dead);
    }
    let (orders, live, more) = pp.execute(&mut a, &snap, &holds, false, Person::default());
    assert!(orders.is_empty() && !live, "switching off: nothing acts");
    log.extend(more);
    assert!(pp.run.exec.told_until().is_empty(), "nothing told or rehearsed");
    let held = pp.drive.standing.switches.iter().find(|s| s.sid == w.sid && s.order == 0).map(|s| s.dead_at);
    assert_eq!(held, Some(notices::until(open)), "held for the notice its opening would give");

    // past the window, inside the notice's minute
    let (mut later, _, _) = scene();
    later.now = dead + 5;
    log.extend(pp.scan(&mut a, &later, &view, Some(&fc), cp.last()));
    let missed = format!("sid={} missed", w.sid);
    assert!(!log.iter().any(|(t, l)| *t == "sched.plan.ended" && *l == missed), "{log:?}");
    assert_eq!(pp.drive.standing.pinned_h(w.sid, later.now), None, "the pane is not pinned");
    let (orders, live, more) = pp.execute(&mut a, &later, &holds, false, Person::default());
    assert!(orders.is_empty() && !live);
    log.extend(more);

    let kinds: Vec<String> = a.events.read_since(NOW - 60, NOW + 3600).into_iter().map(|e| e.kind).collect();
    assert!(!kinds.iter().any(|k| k == "told" || k == "switch" || k.starts_with("would_")), "{kinds:?}");
    assert!(!log.iter().any(|(t, _)| *t == "sched.switch.order"), "no order logged");
    let _ = fs::remove_dir_all(&r);
}
