use marspot_term::id_hash::IdMap;
use std::fs;
use std::sync::atomic::Ordering;

use marspot_agent::sched::level2::Limits;
use marspot_agent::sched::level2::exec::{NOTICE_S, TYPED_MAX_S, TYPED_QUIET_S, Watched};
use marspot_agent::sched::level2::ladder::{Step, Why};

use super::super::allocation_adapter::events_dir;
use super::super::allocation_inputs::{AccountIn, PaneIn};
use super::*;
use crate::plugins::allocation::Class;

#[path = "allocation_exec_number_tests.rs"]
mod number_tests;
#[path = "allocation_exec_person_tests.rs"]
mod person_tests;
#[path = "allocation_exec_rollback_tests.rs"]
mod rollback;
#[path = "allocation_exec_restart_tests.rs"]
mod restart;
#[path = "allocation_exec_route_tests.rs"]
mod route_tests;
#[path = "allocation_exec_timed_tests.rs"]
mod timed_tests;

const NOW: i64 = 1_795_716_000;

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-exec-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn snap(now: i64, panes: &[(u64, u8, bool)]) -> Snapshot {
    let account = |profile| AccountIn { profile, week_used: 0.5, fable_used: Some(0.5), fable_known: true, week_renews: now + 60 * 3600, fable_renews: now + 60 * 3600, open: true, measured_at: now - 60, supply: Vec::new(), five: None };
    let panes: Vec<PaneIn> = panes.iter().map(|(sid, profile, resting)| PaneIn { sid: *sid, profile: *profile, number: *profile, class: Class::Plain, marked_at: None, refused_at: None, resting: *resting, helper: false, out: false, transcript: None, session: None, cwd: None }).collect();
    Snapshot { now, feed_at: Some(now - 60), accounts: vec![account(3), account(7)], live: vec![441], panes, refused_five: Vec::new() }
}

fn watch_of(sid: u64) -> Watch {
    let w = Watched { open_at: NOW, dead_at: NOW + 4 * 3600, exempt: false, clean_per_h: 0.09, long_background: false, lost_work: 0.0, gain: 0.01, noticed_at: None };
    Watch { sid, from: 3, to: 7, w }
}

fn watch() -> Watch { watch_of(441) }

fn hold(focus: bool, child: bool) -> Hold { Hold { child: Some(child), timer: Some(false), helpers: false, focus, claude_pid: 0, typed_at: None } }

fn quiet(focus: bool) -> IdMap<u64, Hold> { IdMap::from_iter([(441, hold(focus, false))]) }

fn working() -> IdMap<u64, Hold> { IdMap::from_iter([(441, Hold { helpers: true, ..hold(false, true) })]) }

fn at(step: Step) -> Ladder { Ladder { step, ..Ladder::default() } }

/// An executor whose ladder may go as high as `top`, with `ladder`.
fn exec_at(r: &Path, ladder: Ladder, top: Step) -> Exec {
    let mut x = Exec::load(r, NOW);
    x.ladder = ladder;
    x.top = top;
    x
}

/// The inbox took every notice sent so far (a test pane has no inbox).
fn deliver(x: &Exec) {
    for n in x.noticed.values() {
        n.delivered.store(true, Ordering::Relaxed);
    }
}

/// One scan under balanced with switching live; every notice it sends
/// is delivered.
fn scan(x: &mut Exec, a: &mut Allocation, s: &Snapshot, holds: &IdMap<u64, Hold>, w: &[Watch], log: &mut Vec<(&'static str, String)>) -> Vec<Order> {
    let sc = Scan { watches: w, lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    let o = x.step(a, s, holds, &sc, log);
    deliver(x);
    o
}

fn events(a: &Allocation, kind: &str) -> Vec<super::super::allocation_events::Event> {
    a.events.read_since(NOW - 10, NOW + 7 * 86_400).into_iter().filter(|e| e.kind == kind).collect()
}

fn order(noticed_at: i64) -> Order { Order { sid: 441, from: 3, to: 7, noticed_at: Some(noticed_at), exempt: false } }

#[test]
fn allocation_exec_shadow_a_and_b_rehearse_a_notice_then_a_switch_and_count_the_pair() {
    let r = root("dry");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder::default(), LADDER_MAX);
    let mut log = Vec::new();
    assert!(scan(&mut x, &mut a, &snap(NOW, &[(441, 3, false)]), &working(), &[watch()], &mut log).is_empty());
    assert!(log.iter().any(|(t, l)| *t == "sched.gate" && l.starts_with("step=shadow ")), "{log:?}");
    for t in [1, 30, NOTICE_S, NOTICE_S + 10] {
        assert!(scan(&mut x, &mut a, &snap(NOW + t, &[(441, 3, false)]), &working(), &[watch()], &mut log).is_empty(), "a dry run orders nothing");
    }
    let rec: Vec<_> = a.events.read_since(NOW - 10, NOW + 100).into_iter().filter(|e| e.kind.starts_with("would_")).collect();
    assert_eq!(rec.len(), 2, "one record per decision: {rec:?}");
    assert!(rec[0].kind == "would_notify" && rec[0].at == NOW && rec[0].detail.starts_with("to=P7 decided=notify "), "{rec:?}");
    // the switch a minute after the notice, over a turn, work and helpers
    assert!(rec[1].kind == "would_switch" && rec[1].at == NOW + NOTICE_S && rec[1].detail.starts_with("to=P7 decided=switch "), "{rec:?}");
    assert!(rec[1].detail.ends_with(" running=tasks=0/oldest_s=-/child=1/helpers=1/turn=1"), "{rec:?}");
    assert!(rec.iter().all(|e| exec::replay(&e.detail) == Some(true)));
    assert_eq!((x.ladder.dry, x.ladder.dry_notices, x.ladder.dry_mismatch, x.ladder.route_run, x.ladder.ev_dry), (1, 1, 0, 1, 1), "the pair counts once toward c and once toward a");
    assert!(log.iter().any(|(t, l)| *t == "sched.gate.evidence" && l.starts_with("kind=dry verdict=good why=delivered run=1/20 sid=441 to=P7 decided=switch")), "{log:?}");
    // the ladder is kept across a restart, and the same switch, still
    // watched, is neither written nor counted again
    let mut again = Exec::load(&r, NOW);
    assert_eq!(again.ladder, x.ladder);
    let mut a = Allocation::new(events_dir(&r));
    for t in [NOTICE_S + 30, NOTICE_S + 40] {
        assert!(scan(&mut again, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log).is_empty());
    }
    assert_eq!(a.events.read_since(NOW - 10, NOW + 700).into_iter().filter(|e| e.kind.starts_with("would_")).count(), 2);
    assert_eq!((again.ladder.dry, again.ladder.route_run, again.ladder.ev_dry), (1, 1, 1));
    let _ = fs::remove_dir_all(&r);
    for step in [Step::A, Step::B] {
        let r = root(&format!("dry-{}", step.word()));
        let mut a = Allocation::new(events_dir(&r));
        let mut y = exec_at(&r, at(step), LADDER_MAX);
        for t in [0, 10, NOTICE_S] {
            assert!(scan(&mut y, &mut a, &snap(NOW + t, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log).is_empty(), "{step:?} orders nothing");
        }
        assert_eq!((y.ladder.dry, y.ladder.dry_notices), (1, 1), "{step:?}");
        let _ = fs::remove_dir_all(&r);
    }
}

#[test]
fn allocation_exec_judges_a_held_decision_from_the_readings_after_it() {
    use marspot_agent::sched::level2::evidence::{Added, Decision, Source};
    let r = root("held");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder { route_run: 5, ..Ladder::default() }, LADDER_MAX);
    let mut log = Vec::new();
    // the table put pane 441 on P3 where today's rule chose P7
    let d = Decision { kind: Source::Refused, at: NOW, sid: Some(441), class: Class::Plain, table: 3, today: Some(7), wrong: false };
    assert_eq!(x.held.add(d, None), Added::Held);
    let mut spent = snap(NOW + 600, &[]);
    spent.accounts[0].week_used = 1.0;
    spent.accounts[0].measured_at = NOW + 590;
    scan(&mut x, &mut a, &spent, &quiet(false), &[], &mut log);
    assert_eq!((x.ladder.route_run, x.held.len()), (5, 1), "held for its hour");
    scan(&mut x, &mut a, &snap(NOW + 3600, &[]), &quiet(false), &[], &mut log);
    assert!(x.held.is_empty());
    assert_eq!((x.ladder.route_run, x.ladder.route_bad), (0, 1));
    let line = log.iter().find(|(t, _)| *t == "sched.gate.evidence").map(|(_, l)| l.as_str());
    assert_eq!(line, Some(format!("kind=refused verdict=bad why=held_less run=0/20 sid=441 table=P3 today=P7 at={NOW}").as_str()));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_with_switching_not_live_neither_advances_nor_orders() {
    let r = root("off");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::A), Step::E);
    let mut log = Vec::new();
    fn off(w: &[Watch]) -> Scan<'_> {
        Scan { watches: w, lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: false, person: Person::default(), full: 0 }
    }
    x.step(&mut a, &snap(NOW, &[(441, 3, true)]), &quiet(false), &off(&[]), &mut log);
    assert_eq!(x.ladder.step, Step::A, "no advance while switching is off");
    x.ladder = at(Step::C);
    let o = x.step(&mut a, &snap(NOW + 4 * 3600, &[(441, 3, true)]), &quiet(false), &off(&[watch()]), &mut log);
    assert!(o.is_empty() && !x.live() && events(&a, "told").is_empty(), "no notice, no order, and today's rule keeps its moves");
    scan(&mut x, &mut a, &snap(NOW + 4 * 3600 + 10, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(events(&a, "told").len(), 1);
    let o = scan(&mut x, &mut a, &snap(NOW + 4 * 3600 + 10 + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW + 4 * 3600 + 10)]);
    assert!(x.live());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_c_switches_only_unattended_panes_up_to_the_profiles_fleet_day() {
    let r = root("scope");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    // someone is at the pane: at C it is not even told
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &quiet(true), &[watch()], &mut log);
    assert!(events(&a, "told").is_empty());
    scan(&mut x, &mut a, &snap(NOW + 10, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    let o = scan(&mut x, &mut a, &snap(NOW + 10 + NOTICE_S, &[(441, 3, true)]), &quiet(false), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW + 10)]);
    // five panes: five notices and orders under balanced, four where the
    // fleet takes four a day, the fifth not even told
    let sids = [1u64, 2, 3, 4, 5];
    let panes: Vec<(u64, u8, bool)> = sids.iter().map(|s| (*s, 3, true)).collect();
    let holds: IdMap<u64, Hold> = sids.iter().map(|s| (*s, hold(false, false))).collect();
    let ws: Vec<Watch> = sids.iter().map(|s| watch_of(*s)).collect();
    for (lim, n) in [(Limits::BALANCED, 5), (Limits { fleet_per_day: 4, ..Limits::BALANCED }, 4)] {
        let (mut y, mut b) = (exec_at(&r, at(Step::C), Step::E), Allocation::new(events_dir(&r.join(format!("cap{n}")))));
        let sc = Scan { watches: &ws, lim: &lim, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
        y.step(&mut b, &snap(NOW + 60, &panes), &holds, &sc, &mut log);
        assert_eq!(events(&b, "told").len(), n);
        deliver(&y);
        assert_eq!(y.step(&mut b, &snap(NOW + 60 + NOTICE_S, &panes), &holds, &sc, &mut log).len(), n);
    }
    let _ = fs::remove_dir_all(&r);
}

/// The fleet's day counts and holds only the switches that do not avert
/// a refusal: with two a day, two counted panes and the two exempt ones
/// are told and ordered, the third counted one waits; an order made
/// counts for the next scan only when it is not exempt.
#[test]
fn allocation_exec_c_neither_counts_nor_holds_an_exempt_switch_by_the_fleet_day() {
    let r = root("exempt-day");
    let sids = [1u64, 2, 3, 4, 5];
    let exempt = |sid: u64| sid == 3 || sid == 4;
    let panes: Vec<(u64, u8, bool)> = sids.iter().map(|s| (*s, 3, true)).collect();
    let holds: IdMap<u64, Hold> = sids.iter().map(|s| (*s, hold(false, false))).collect();
    let ws: Vec<Watch> = sids.iter().map(|s| Watch { w: Watched { exempt: exempt(*s), ..watch_of(*s).w }, ..watch_of(*s) }).collect();
    let lim = Limits { fleet_per_day: 2, ..Limits::BALANCED };
    let (mut x, mut a) = (exec_at(&r, at(Step::C), Step::E), Allocation::new(events_dir(&r)));
    let mut log = Vec::new();
    let sc = Scan { watches: &ws, lim: &lim, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    x.step(&mut a, &snap(NOW + 60, &panes), &holds, &sc, &mut log);
    let told: Vec<u64> = events(&a, "told").iter().map(|e| e.sid).collect();
    assert_eq!(told, [1, 2, 3, 4], "the third counted pane waits for the day: {log:?}");
    deliver(&x);
    let orders = x.step(&mut a, &snap(NOW + 60 + NOTICE_S, &panes), &holds, &sc, &mut log);
    let got: Vec<(u64, bool)> = orders.iter().map(|o| (o.sid, o.exempt)).collect();
    assert_eq!(got, [(1, false), (2, false), (3, true), (4, true)]);
    assert_eq!(x.today(5, NOW + 60 + NOTICE_S), 2, "the exempt orders on their way take none of the day");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_notice_rehearsed_at_b_is_not_taken_for_one_sent_at_c() {
    let r = root("leftover");
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, Ladder { dry: 9, dry_notices: 9, ..at(Step::B) }, Step::E);
    let mut log = Vec::new();
    scan(&mut x, &mut a, &snap(NOW, &[(441, 3, true)]), &working(), &[watch()], &mut log);
    assert!(x.noticed.get(&441).is_some_and(|n| !n.sent), "rehearsed only");
    // a tenth pair elsewhere opens c
    x.ladder.dry = 10;
    x.ladder.dry_notices = 10;
    let o = scan(&mut x, &mut a, &snap(NOW + NOTICE_S, &[(441, 3, true)]), &working(), &[watch()], &mut log);
    assert_eq!(x.ladder.step, Step::C);
    assert!(o.is_empty(), "no switch on a notice never sent: {o:?}");
    assert!(x.noticed.get(&441).is_some_and(|n| n.sent && n.at == NOW + NOTICE_S), "the notice is sent now");
    assert_eq!(events(&a, "told").len(), 1);
    let o = scan(&mut x, &mut a, &snap(NOW + 2 * NOTICE_S, &[(441, 3, true)]), &working(), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW + NOTICE_S)]);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_an_unreadable_gate_holds_until_reset_and_strict_waits_are_rehearsed() {
    let r = root("gate");
    fs::create_dir_all(r.join("sched")).unwrap();
    fs::write(r.join("sched").join("gate.txt"), "step=z\n").unwrap();
    let mut x = Exec::load(&r, NOW);
    assert_eq!(x.ladder.rolled.map(|w| w.1), Some(Why::Unreadable));
    let mut a = Allocation::new(events_dir(&r));
    let mut log = Vec::new();
    let reset = |stamp| Scan { watches: &[], lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person { reset: stamp, ..Person::default() }, full: 0 };
    // a stamp left in the settings from before the file was lost does not release it
    x.step(&mut a, &snap(NOW, &[]), &quiet(false), &reset(Some(NOW - 5)), &mut log);
    assert_eq!((x.ladder.rolled.map(|w| w.1), x.ladder.reset_at), (Some(Why::Unreadable), NOW));
    assert!(!log.iter().any(|(t, _)| *t == "sched.gate.reset"), "{log:?}");
    x.step(&mut a, &snap(NOW + 1, &[]), &quiet(false), &reset(Some(NOW + 1)), &mut log);
    assert_eq!((x.ladder.rolled, x.ladder.reset_at), (None, NOW + 1));
    assert!(log.iter().any(|(t, _)| *t == "sched.gate.reset"), "{log:?}");
    x.ladder.rolled = Some((Step::C, Why::Unreadable));
    x.step(&mut a, &snap(NOW + 2, &[]), &quiet(false), &reset(Some(NOW + 1)), &mut log);
    assert!(x.ladder.rolled.is_some(), "a stamp applies once");
    // at e under strict protection a wait on an attended pane is recorded
    let mut y = exec_at(&r, at(Step::E), Step::E);
    let waits = Scan { watches: &[], lim: &Limits::FULL, unforeseen: 0, refused: &[], waits: &[441], setting_live: true, person: Person::default(), full: 0 };
    y.step(&mut a, &snap(NOW + 3, &[(441, 3, false)]), &quiet(true), &waits, &mut log);
    assert!(y.ladder.attended_wait);
    assert_eq!(events(&a, "would_wait").len(), 1);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_notice_texts_name_both_accounts_and_the_minute() {
    let n = say::notice_body(3, 7);
    assert!(n.contains("P3") && n.contains("P7") && n.contains("60 秒") && n.contains("保存进度"), "{n}");
    assert!(say::after_switch(3, 7).contains("P7"));
    assert!(!say::carry_on_body().is_empty());
}

#[test]
fn allocation_exec_logs_the_ladder_when_its_counters_change_at_most_once_a_full_pass() {
    let r = root("said");
    let mut x = exec_at(&r, Ladder::default(), LADDER_MAX);
    let mut log = Vec::new();
    let gate = |log: &[(&'static str, String)]| log.iter().filter(|(t, _)| *t == "sched.gate").count();
    x.ladder.route_run = 1;
    x.save(0, &mut log);
    assert_eq!(gate(&log), 0, "no full pass since the last line");
    assert!(fs::read_to_string(r.join("sched").join("gate.txt")).is_ok_and(|t| t.contains("route_run=1")), "kept at once all the same");
    x.save(1, &mut log);
    assert_eq!(gate(&log), 1);
    x.ladder.route_run = 2;
    x.save(1, &mut log);
    x.ladder.route_run = 3;
    x.save(1, &mut log);
    assert_eq!(gate(&log), 1, "once per full pass");
    x.save(2, &mut log);
    x.save(3, &mut log);
    assert_eq!(gate(&log), 2, "a pass with nothing new logs nothing");
    assert!(log.last().is_some_and(|(_, l)| l.contains(" route=3/20 ")), "{log:?}");
    let _ = fs::remove_dir_all(&r);
}
