//! The timed restart, live: the notice, the switch a minute later
//! whatever runs in the pane, the one guard of a person typing, and a
//! notice the inbox never took.

use marspot_term::id_hash::IdMap;
use super::*;

/// An executor at C that told 441 at `NOW` it moves from P3 to P7.
fn told(name: &str) -> (PathBuf, Allocation, Exec, Vec<(&'static str, String)>) {
    let r = root(name);
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    assert!(scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log).is_empty());
    let t = events(&a, "told");
    assert!(t.len() == 1 && t[0].detail == format!("to=P7 switch_in_s={NOTICE_S}"), "{t:?}");
    (r, a, x, log)
}

fn typed(at: i64) -> IdMap<u64, Hold> {
    IdMap::from_iter([(441, Hold { typed_at: Some(at), ..hold(false, false) })])
}

#[test]
fn allocation_exec_switches_a_minute_after_the_notice_over_a_turn_work_and_helpers() {
    let (r, mut a, mut x, mut log) = told("timed");
    let busy = snap(NOW + NOTICE_S - 1, &[(441, 3, false)]);
    assert!(scan(&mut x, &mut a, &busy, &working(), &[watch()], &mut log).is_empty(), "inside the minute");
    let o = scan(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, false)]), &working(), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW)], "mid-turn, with a process under claude and helpers");
    let running = "running=tasks=0/oldest_s=-/child=1/helpers=1/turn=1";
    let line = log.iter().find(|(t, _)| *t == "sched.switch.order").map(|(_, l)| l.clone()).unwrap_or_default();
    assert_eq!(line, format!("sid=441 P3 → P7 noticed_s={NOTICE_S} {running}"));
    let sw = events(&a, "switch");
    assert!(sw.len() == 1 && sw[0].detail == format!("to=P7 ordered noticed_s={NOTICE_S} {running}"), "{sw:?}");
    assert!(x.notices.iter().all(|n| n.1), "the order answers the notice");
    // the start lands: it counts toward d, and nothing rolls back
    started(441, NOW + NOTICE_S + 1);
    scan(&mut x, &mut a, &snap(NOW + NOTICE_S + 5, &[(441, 7, true)]), &quiet(false), &[], &mut log);
    assert_eq!((x.ladder.step, x.ladder.done, x.ladder.rolled), (Step::C, 1, None));
    assert_eq!(x.done.back().map(|d| d.noticed_at), Some(Some(NOW)));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_keystroke_at_the_deadline_holds_the_switch_five_seconds() {
    let (r, mut a, mut x, mut log) = told("typed");
    let due = NOW + NOTICE_S;
    let s = |t| snap(t, &[(441, 3, true)]);
    assert!(scan(&mut x, &mut a, &s(due), &typed(due - 1), &[watch()], &mut log).is_empty());
    assert!(scan(&mut x, &mut a, &s(due + 3), &typed(due - 1), &[watch()], &mut log).is_empty());
    let o = scan(&mut x, &mut a, &s(due - 1 + TYPED_QUIET_S), &typed(due - 1), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW)]);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_typing_without_a_pause_holds_the_switch_a_minute_at_most() {
    let (r, mut a, mut x, mut log) = told("typing");
    let due = NOW + NOTICE_S;
    for t in (due..due + TYPED_MAX_S).step_by(7) {
        assert!(scan(&mut x, &mut a, &snap(t, &[(441, 3, true)]), &typed(t), &[watch()], &mut log).is_empty(), "at {}", t - due);
    }
    let end = due + TYPED_MAX_S;
    assert_eq!(scan(&mut x, &mut a, &snap(end, &[(441, 3, true)]), &typed(end), &[watch()], &mut log), vec![order(NOW)]);
    // the notice was answered inside the minute and the typing grace
    assert!(x.ladder.rolled.is_none());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_window_shorter_than_the_notice_still_ends_in_its_switch_a_minute_later() {
    let r = root("short");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    let short = Watch { w: Watched { dead_at: NOW + 10, ..watch().w }, ..watch() };
    assert!(scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[short], &mut log).is_empty());
    // the plan is told not to call the window missed before the notice runs out
    assert_eq!(x.told_until(), vec![(441, 7, NOW + NOTICE_S + TYPED_MAX_S)]);
    assert!(scan(&mut x, &mut a, &snap(NOW + 30, &[(441, 3, true)]), &quiet(false), &[short], &mut log).is_empty());
    assert_eq!(scan(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[short], &mut log), vec![order(NOW)]);
    assert!(x.told_until().is_empty());
    let _ = fs::remove_dir_all(&r);
}

/// The plan holds a short window for a notice rehearsed at shadow just
/// as for one sent: the rehearsed switch comes where the live one would.
#[test]
fn allocation_exec_a_rehearsed_notice_holds_a_short_window_as_a_sent_one_does() {
    let short = Watch { w: Watched { dead_at: NOW + 10, ..watch().w }, ..watch() };
    let mut told = Vec::new();
    for (name, step) in [("hold-live", Step::C), ("hold-shadow", Step::Shadow)] {
        let r = root(name);
        let mut a = Allocation::new(events_dir(&r));
        let mut x = exec_at(&r, at(step), Step::E);
        let mut log = Vec::new();
        assert!(scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &[short], &mut log).is_empty());
        told.push(x.told_until());
        let _ = fs::remove_dir_all(&r);
    }
    assert_eq!(told[0], vec![(441, 7, NOW + NOTICE_S + TYPED_MAX_S)]);
    assert_eq!(told[1], told[0], "shadow holds what live holds");
}

/// At C with switching set off nothing is told or rehearsed: the plan
/// still holds a window that opens later, and holding it records no
/// notice and orders no move, before the window, as it opens or a
/// notice's minute after.
#[test]
fn allocation_exec_at_c_with_switching_off_a_held_window_records_and_moves_nothing() {
    use marspot_agent::sched::drive::notices;
    let r = root("hold-off");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    let later = Watch { w: Watched { open_at: NOW + 30, dead_at: NOW + 40, ..watch().w }, ..watch() };
    let ws = [later];
    let off = Scan { watches: &ws, lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: false, person: Person::default(), full: 0 };
    for t in [NOW, NOW + 30, NOW + 30 + NOTICE_S] {
        let o = x.step(&mut a, &snap(t, &[(441, 3, true)]), &quiet(false), &off, &mut log);
        assert!(o.is_empty() && !x.live(), "no move at +{}", t - NOW);
        assert!(x.told_until().is_empty(), "nothing told or rehearsed at +{}", t - NOW);
        let held = notices::holds(x.told_until(), &ws, t);
        let want = if t < NOW + 30 { vec![(441, 7, notices::until(NOW + 30))] } else { vec![] };
        assert_eq!(held, want, "the plan's hold at +{}", t - NOW);
    }
    for kind in ["told", "switch", "would_notify", "would_switch"] {
        assert!(events(&a, kind).is_empty(), "no {kind} record");
    }
    assert!(!log.iter().any(|(t, _)| *t == "sched.switch.order"), "no order logged");
    let _ = fs::remove_dir_all(&r);
}

fn taken(sid: u64, from: u8) -> Option<(u8, i64, bool)> {
    super::handed::take_over(sid, from, |_| 40).map(|t| (t.to, t.at, t.delivered.load(Ordering::Relaxed)))
}

#[test]
fn allocation_exec_a_pane_refused_after_its_notice_is_handed_to_the_refusal_path_with_no_second_word() {
    let (r, mut a, mut x, mut log) = told("handed");
    // published while on its way; the delivery is shared, so it reads as delivered now
    assert_eq!(taken(441, 7), None);
    assert_eq!(taken(441, 3), Some((7, NOW, true)), "the refusal path takes the notice over");
    assert!(!super::handed::untell(441), "taken over: the executor cannot call it off any more");
    let out = |t: i64| {
        let mut s = snap(t, &[(441, 3, true)]);
        s.panes[0].out = true;
        s
    };
    let o = scan(&mut x, &mut a, &out(NOW + 25), &quiet(false), &[watch()], &mut log);
    assert!(o.is_empty() && x.handed.now == vec![441] && x.noticed.is_empty());
    let sw = events(&a, "switch");
    assert!(sw.len() == 1 && sw[0].detail == "to=P7 handed why=refused late_s=40", "{sw:?}");
    assert!(x.notices.iter().all(|n| n.1), "answered");
    // the plan's window stays, but the switch is the refusal path's now
    for t in [NOTICE_S, NOTICE_S + 30, NOTICE_S + 130] {
        assert!(scan(&mut x, &mut a, &out(NOW + t), &quiet(false), &[watch()], &mut log).is_empty());
    }
    assert!(events(&a, "told").len() == 1 && events(&a, "switch").len() == 1, "no second notice, no carry-on");
    assert!(x.handed.now.is_empty() && taken(441, 3).is_none());
    assert!(x.ladder.rolled.is_none());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_on_its_way_is_taken_over_with_its_delivery() {
    let r = root("on-its-way");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    let sc = Scan { watches: &[watch()], lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    x.step(&mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &sc, &mut log);
    let t = super::handed::take_over(441, 3, |_| 0).expect("a notice not delivered yet is the refusal path's to take");
    assert!(!t.delivered.load(Ordering::Relaxed));
    deliver(&x);
    assert!(t.delivered.load(Ordering::Relaxed), "the inbox taking it later is seen by the refusal path");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_refused_pane_is_neither_told_nor_switched_by_the_executor() {
    let r = root("refused-pane");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    for t in [0, NOTICE_S, NOTICE_S + 61, 2 * NOTICE_S + 120] {
        let mut s = snap(NOW + t, &[(441, 3, true)]);
        s.panes[0].out = true;
        assert!(scan(&mut x, &mut a, &s, &quiet(false), &[watch()], &mut log).is_empty());
    }
    assert!(events(&a, "told").is_empty() && events(&a, "switch").is_empty(), "the refusal path's notice is the only one");
    assert!(x.noticed.is_empty() && x.cancelled.is_empty());
    // the refusal path's switch lands: the next plan pass has nothing to tell or call off
    let landed = snap(NOW + 2 * NOTICE_S + 130, &[(441, 7, true)]);
    assert!(scan(&mut x, &mut a, &landed, &quiet(false), &[watch()], &mut log).is_empty());
    assert!(events(&a, "told").is_empty() && events(&a, "switch").is_empty(), "no second notice, no carry-on");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_an_order_whose_pane_is_then_refused_is_the_refusal_paths_and_never_declined() {
    let (r, mut a, mut x, mut log) = told("ordered-refused");
    assert_eq!(scan(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log), vec![order(NOW)]);
    // the order is not followed: the pane was refused first, and the refusal path takes it over
    assert_eq!(taken(441, 3), Some((7, NOW, true)));
    let out = |t: i64| {
        let mut s = snap(t, &[(441, 3, true)]);
        s.panes[0].out = true;
        s
    };
    for t in [NOTICE_S + 5, NOTICE_S + 70, NOTICE_S + 200] {
        assert!(scan(&mut x, &mut a, &out(NOW + t), &quiet(false), &[watch()], &mut log).is_empty());
    }
    assert!(x.pending.is_empty() && x.cancelled.is_empty(), "never declined");
    let sw: Vec<String> = events(&a, "switch").into_iter().map(|e| e.detail).collect();
    assert_eq!(sw.len(), 2, "{sw:?}");
    assert!(sw[0].starts_with("to=P7 ordered") && sw[1].starts_with("to=P7 handed why=refused"), "{sw:?}");
    assert!(!log.iter().any(|(t, _)| *t == "sched.switch.declined" || *t == "sched.switch.cancelled"), "no carry-on");
    assert_eq!(events(&a, "told").len(), 1);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_is_the_refusal_paths_to_see_as_soon_as_it_is_sent() {
    let r = root("seen-at-once");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    let p = snap(NOW, &[(441, 3, true)]).panes[0].clone();
    assert!(x.act(&mut a, &p, &watch(), NOW, false, hold(false, false), exec::Would::Notify, 10, "", &mut log).is_none());
    // before the scan that sent it publishes anything
    assert_eq!(taken(441, 3).map(|t| (t.0, t.1)), Some((7, NOW)));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_the_inbox_never_took_is_called_off() {
    let r = root("undelivered");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    let sc = Scan { watches: &[watch()], lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    x.step(&mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &sc, &mut log);
    let o = x.step(&mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &quiet(false), &sc, &mut log);
    assert!(o.is_empty());
    assert!(events(&a, "switch").iter().any(|e| e.detail == "to=P7 cancelled why=undelivered told=0"), "the session never heard it: {:?}", events(&a, "switch"));
    assert!(x.cancelled.contains(&441) && x.ladder.rolled.is_none());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_pane_the_refusal_path_told_is_neither_told_nor_switched() {
    let r = root("refusal-told");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    // the refusal path read the pane out a scan before the executor did
    super::handed::refusal_told(441);
    for t in [0, NOTICE_S, 2 * NOTICE_S] {
        assert!(scan(&mut x, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log).is_empty());
    }
    assert!(events(&a, "told").is_empty() && events(&a, "switch").is_empty());
    // its pass no longer lists the pane: the plan's switch is the executor's again
    super::handed::refusing(std::iter::empty());
    scan(&mut x, &mut a, &snap(NOW + 2 * NOTICE_S + 1, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(events(&a, "told").len(), 1);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_taken_over_is_never_ordered() {
    let (r, mut a, mut x, mut log) = told("taken-order");
    deliver(&x);
    assert!(taken(441, 3).is_some());
    // the executor has not heard yet: its decision at the deadline orders nothing
    let p = snap(NOW + NOTICE_S, &[(441, 3, true)]).panes[0].clone();
    assert!(x.act(&mut a, &p, &watch(), NOW + NOTICE_S, false, hold(false, false), exec::Would::Switch, 10, "", &mut log).is_none());
    assert!(x.pending.is_empty() && events(&a, "switch").is_empty());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_no_longer_planned_on_an_out_pane_is_left_to_the_refusal_path() {
    let (r, mut a, mut x, mut log) = told("gone-out");
    let mut s = snap(NOW + 10, &[(441, 3, true)]);
    s.panes[0].out = true;
    assert!(scan(&mut x, &mut a, &s, &quiet(false), &[], &mut log).is_empty());
    assert!(events(&a, "switch").is_empty() && x.noticed.contains_key(&441), "kept for the refusal path to take over");
    // its account answers again and the plan holds nothing for it: carry on
    scan(&mut x, &mut a, &snap(NOW + 20, &[(441, 3, true)]), &quiet(false), &[], &mut log);
    assert!(events(&a, "switch").iter().any(|e| e.detail.starts_with("to=P7 cancelled why=no_longer_planned")), "{:?}", events(&a, "switch"));
    let _ = fs::remove_dir_all(&r);
}
