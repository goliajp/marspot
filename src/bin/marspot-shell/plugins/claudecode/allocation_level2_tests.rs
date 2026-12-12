use marspot_term::id_hash::IdMap;
use super::super::allocation_adapter::events_dir;
use super::super::allocation_inputs::{AccountIn, PaneIn};
use super::super::allocation_level1::ClassPlan;
use super::super::allocation_more::Hold;
use super::*;
use marspot_agent::sched::forecast::{self, Facts};
use marspot_agent::sched::level2::standing::Standing;
use std::fs;

const NOW: i64 = 1_795_716_000;

fn account(profile: u8, week_used: f64) -> AccountIn {
    AccountIn { profile, week_used, fable_used: Some(0.9), fable_known: true, week_renews: NOW + 60 * 3600, fable_renews: NOW + 60 * 3600, open: true, measured_at: NOW - 60, supply: Vec::new(), five: None }
}

fn pane(sid: u64, profile: u8) -> PaneIn {
    PaneIn { sid, profile, number: profile, class: Class::Plain, marked_at: None, refused_at: None, resting: true, helper: false, out: false, transcript: None, session: None, cwd: None }
}

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-level2-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

/// Three panes on P3, which empties in about three hours; P7 has room.
fn scene() -> (Snapshot, View, Forecast) {
    let accounts = vec![account(3, 0.95), account(7, 0.4)];
    let panes = vec![pane(441, 3), pane(481, 3), pane(430, 3)];
    let live: Vec<u64> = panes.iter().map(|p| p.sid).collect();
    let snap = Snapshot { now: NOW, feed_at: Some(NOW - 60), accounts, panes, live: live.clone(), refused_five: Vec::new() };
    let rates = [(0.0, 0.006), (0.0, 0.004), (0.0, 0.003)];
    let view = View::from_rates(&snap, &rates, 0.0);
    let mut facts = Facts::default();
    for (sid, (_, b)) in live.iter().zip(rates) {
        for k in 1..=10 {
            facts.used(NOW - k * 3600, *sid, Class::Plain, b);
        }
    }
    let fc = forecast::build(&facts, NOW, &live);
    (snap, view, fc)
}

#[test]
fn allocation_level2_with_no_pane_runs_no_plan() {
    let r = root("none");
    let mut a = Allocation::new(events_dir(&r));
    let (mut snap, _, fc) = scene();
    snap.panes.clear();
    let view = View::from_rates(&snap, &[], 0.0);
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let mut pp = PanePlan::new(&r);
    assert!(pp.scan(&mut a, &snap, &view, Some(&fc), cp.last()).is_empty());
    // nor without a class plan
    let (snap, view, fc) = scene();
    assert!(pp.scan(&mut a, &snap, &view, Some(&fc), None).is_empty());
    assert_eq!((pp.passes, pp.full), (0, 0), "the planner ran");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_level2_logs_a_plan_records_its_fact_and_writes_the_status() {
    let r = root("plan");
    let mut a = Allocation::new(events_dir(&r));
    let (snap, view, fc) = scene();
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let mut pp = PanePlan::new(&r);
    let log = pp.scan(&mut a, &snap, &view, Some(&fc), cp.last());
    let line = log.iter().find(|l| l.0 == "sched.plan").map(|l| l.1.clone()).unwrap_or_else(|| panic!("no plan line: {log:?}"));
    assert!(line.starts_with("trigger=first mode="), "{line}");
    assert!(line.contains(">P7@"), "a pane leaves P3 for P7: {line}");
    assert!(line.len() < 400, "{} bytes", line.len());
    let j = log.iter().find(|l| l.0 == "sched.plan.j").map(|l| l.1.clone()).unwrap_or_else(|| panic!("no objective line: {log:?}"));
    assert!(j.starts_with("plan=") && j.contains(" money=") && j.contains(" J=") && j.contains(" Jg="), "{j}");
    let facts = a.events.read_since(NOW - 10, NOW + 10);
    let plan = facts.iter().find(|e| e.kind == "plan").expect("a plan fact");
    assert_eq!(plan.sid, 0);
    assert!(plan.detail.contains(" prev=0000000000000000 ") && plan.detail.contains(">P7#0"), "{}", plan.detail);
    let status = fs::read_to_string(r.join("sched").join("status.json")).expect("the status file");
    assert!(status.starts_with("{\"gate\":\"step=shadow ") && status.contains("\"at\":") && status.contains("\"panes\":[") && status.ends_with("]}\n"), "{status}");
    // the next scan a second later re-times only: no line, no fact
    let mut later = snap.clone();
    later.now = NOW + 2;
    let log = pp.scan(&mut a, &later, &view, Some(&fc), cp.last());
    assert!(log.iter().all(|l| l.0 != "sched.plan"), "{log:?}");
    assert_eq!((pp.passes, pp.full), (2, 1));
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_level2_plans_a_pane_at_its_three_hour_speed_when_that_is_off_the_band() {
    let r = root("short");
    let a = Allocation::new(events_dir(&r));
    let (snap, view, _) = scene();
    // 441 ran at its level for seven hours, then five times faster
    let mut facts = Facts::default();
    for k in 1..=10 {
        let rate = if k <= 3 { 0.03 } else { 0.006 };
        facts.used(NOW - k * 3600, 441, Class::Plain, rate);
        facts.used(NOW - k * 3600, 481, Class::Plain, 0.004);
        facts.used(NOW - k * 3600, 430, Class::Plain, 0.003);
    }
    let fc = forecast::build(&facts, NOW, &snap.live);
    let fp = fc.panes.iter().find(|p| p.sid == 441).expect("441 in the forecast");
    assert!(fp.short[1] > fp.day[1] * fc.pane_band[1].hi, "441's recent speed {} is inside the band of {}", fp.short[1], fp.day[1]);
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let b = super::super::allocation_level2_input::build(&a, &snap, &view, Some(&fc), cp.last().expect("a class plan"), &Standing::default(), &marspot_agent::sched::level2::Limits::STEADY, None);
    let p = b.panes.iter().find(|p| p.sid == 441).expect("441 planned");
    assert_eq!(p.speed[1], fp.short[1]);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_level2_checks_the_pane_speeds_against_the_account_readings() {
    let r = root("calib");
    let mut a = Allocation::new(events_dir(&r));
    let (mut snap, view, fc) = scene();
    snap.accounts[0].week_used = 0.5;
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let b = super::super::allocation_level2_input::build(&a, &snap, &view, Some(&fc), cp.last().expect("a class plan"), &Standing::default(), &marspot_agent::sched::level2::Limits::STEADY, None);
    let asked: f64 = b.panes.iter().filter(|p| p.on == b.accounts[0].q.id).map(|p| p.speed[0] + p.speed[1]).sum();
    let mut pp = PanePlan::new(&r);
    pp.scan(&mut a, &snap, &view, Some(&fc), cp.last());
    // read every ten minutes for six hours, P3 losing three times what
    // its panes' speeds put on it: under ten points asked, but the loss
    // is over ten
    let mut lines = Vec::new();
    let mut later = snap.clone();
    for k in 1..=36 {
        later.now = NOW + k * 600;
        later.feed_at = Some(later.now - 60);
        later.accounts[0].week_used = 0.5 + asked * (k * 600) as f64 / 3600.0 * 3.0;
        for acc in &mut later.accounts {
            acc.measured_at = later.now - 60;
        }
        cp.scan(&later.accounts, &view, Some(&fc), 0.0, later.now);
        lines.extend(pp.scan(&mut a, &later, &view, Some(&fc), cp.last()).into_iter().filter(|l| l.0 == "sched.calib").map(|l| l.1));
    }
    let want = 100.0 * asked * 6.0;
    assert_eq!(lines, vec![format!("ratio=3.000 factor=3.000 used={:.1} want={want:.1} P3={:.1}/{want:.1}", want * 3.0, want * 3.0)]);
    // with the feed stale for the next six hours no window closes
    for k in 37..=72 {
        later.now = NOW + k * 600;
        later.feed_at = Some(NOW + 36 * 600);
        cp.scan(&later.accounts, &view, Some(&fc), 0.0, later.now);
        let log = pp.scan(&mut a, &later, &view, Some(&fc), cp.last());
        assert!(log.iter().all(|l| l.0 != "sched.calib"), "{log:?}");
    }
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_level2_plans_a_pane_idle_for_three_hours_at_the_bottom_of_its_band() {
    let r = root("idle");
    let a = Allocation::new(events_dir(&r));
    let (snap, view, _) = scene();
    // 441 ran at its level for seven hours, then used nothing
    let mut facts = Facts::default();
    for k in 1..=10 {
        if k > 3 {
            facts.used(NOW - k * 3600, 441, Class::Plain, 0.006);
        }
        facts.used(NOW - k * 3600, 481, Class::Plain, 0.004);
        facts.used(NOW - k * 3600, 430, Class::Plain, 0.003);
    }
    let fc = forecast::build(&facts, NOW, &snap.live);
    let fp = fc.panes.iter().find(|p| p.sid == 441 && p.counts).expect("441 counts in the forecast");
    assert_eq!(fp.short[1], 0.0);
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let b = super::super::allocation_level2_input::build(&a, &snap, &view, Some(&fc), cp.last().expect("a class plan"), &Standing::default(), &marspot_agent::sched::level2::Limits::STEADY, None);
    let p = b.panes.iter().find(|p| p.sid == 441).expect("441 planned");
    assert!(p.speed[1] > 0.0 && (p.speed[1] - fp.day[1] * fc.pane_band[1].lo).abs() < 1e-15, "{} against a level of {}", p.speed[1], fp.day[1]);
    assert!(b.outside.contains(&441));
    let _ = fs::remove_dir_all(&r);
}

/// A notice to P5 that the executor sent and saw delivered just before a
/// restart, while the plan rebuilt after it sends the pane elsewhere:
/// the first full pass, then the executor, as the worker runs them.
#[test]
fn allocation_level2_a_notice_read_back_after_a_restart_is_called_off_when_the_rebuilt_plan_moves_the_pane_elsewhere() {
    use marspot_agent::sched::level2::ladder::{Ladder, Step};
    let r = root("readback");
    let gate = r.join("sched").join("gate.txt");
    fs::create_dir_all(gate.parent().unwrap()).unwrap();
    fs::write(&gate, Ladder { step: Step::C, ..Ladder::default() }.encode()).unwrap();
    let mut a = Allocation::new(events_dir(&r));
    let (snap, view, fc) = scene();
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let mut pp = PanePlan::new(&r);
    pp.scan(&mut a, &snap, &view, Some(&fc), cp.last());
    let w = *pp.run.watch.first().unwrap_or_else(|| panic!("the plan holds no switch: {:?}", pp.run.watch));
    assert_ne!(w.to, 5);
    let mut log = Vec::new();
    a.event(NOW - 20, w.sid, "told", Some(w.from), Class::Plain, "to=P5 switch_in_s=60".into(), &mut log);
    a.event(NOW - 18, w.sid, "delivered", Some(w.from), Class::Plain, format!("to=P5 told_at={}", NOW - 20), &mut log);
    let holds: IdMap<u64, Hold> = snap.panes.iter().map(|p| (p.sid, Hold::default())).collect();
    let (orders, live, _) = pp.execute(&mut a, &snap, &holds, true, crate::plugins::claudecode::allocation_exec::Person::default());
    assert!(live && orders.is_empty());
    let sw: Vec<_> = a.events.read_since(NOW - 30, NOW + 10).into_iter().filter(|e| e.kind == "switch" && e.sid == w.sid).collect();
    assert!(sw.iter().any(|e| e.detail == "to=P5 cancelled why=no_longer_planned told=1"), "{sw:?}");
    assert!(pp.run.exec.told_until().iter().all(|t| t.1 != 5), "nothing waits on the P5 notice");
    let _ = fs::remove_dir_all(&r);
}

/// The pass that ends a committed switch pins its pane, yet plans the
/// pane again from an input built before the pin: a switch to another
/// account opening at once, which the next pass moves past the pin.  The
/// executor is handed no window for that pane, so no session is told of
/// a switch that would not come in its minute.
#[test]
fn allocation_level2_a_pane_whose_switch_the_pass_ended_is_not_watched() {
    use marspot_agent::quota::Quant;
    use marspot_agent::sched::level2::exec::Deadlines;
    use marspot_agent::sched::level2::{self as l2, Account, Pane};
    let acct = |id: u8, r: f64, f: f64, t: f64, open: bool| Account { q: Quant { id, r, f, t, tf: t, open, stale: false, window_unread: false, five: None }, spare: (r - f.min(r)).max(0.0), price: [1.0, 1.0], renewed: false };
    let pane = Pane { sid: 10, on: 1, restricted: false, speed: [0.0, 0.004], high: [0.0, 0.006], low: [0.0, 0.0024], mean: [0.0, 0.004], rewrite: 0.001, lost_work: 0.0, clean_per_h: 4.0, long_background: false, earliest_h: 0.0, left: None, barred: Default::default(), switches_left: 6, disturb_left: 4, attended: false };
    let input = |accounts| Input { accounts, panes: std::slice::from_ref(&pane), young: [0.0; 2], window_full: marspot_agent::quota::KAPPA_FABLE, pi: 0.5, fleet_left: l2::FLEET_PER_DAY, notices_left: l2::NOTICES_PER_HOUR, stale_feed: false, limits: Limits::STEADY };
    let mut a = [acct(1, 0.4, 0.4, 100.0, true), acct(2, 0.6, 0.0, 120.0, true), acct(3, 0.6, 0.0, 120.0, false)];
    a[0].spare = 0.0;
    // then P2 closes and P3 opens: the switch to P2 is ended
    let mut b = a.clone();
    b[1].q.open = false;
    b[2].q.open = true;
    let mut st = Standing::default();
    l2::pass::full(&mut st, &input(&a), 1, NOW);
    assert_eq!(st.committed(NOW).map(|s| s.to).collect::<Vec<_>>(), vec![2]);
    let a = b;
    let at = NOW + 100;
    let r = l2::pass::full(&mut st, &input(&a), 2, at);
    assert_eq!(r.ended.cancelled, vec![(10, "target fails a filter")]);
    assert!(st.pinned_h(10, at).is_some());
    assert!(r.plan.switches.iter().any(|s| s.sid == 10 && s.order == 0 && s.t_open == 0.0), "the pass plans 10 again at once: {:?}", r.plan.switches);
    let mut log = Vec::new();
    let w = marspot_agent::sched::drive::watches(&r.plan, &input(&a), &r.ended, at, 64, &mut Deadlines::default(), &mut log);
    assert!(w.iter().all(|w| w.sid != 10), "{w:?}");
}

/// Searches that find the standing structure again write no plan line;
/// the first is said at once, the rest an hour later with their count
/// and how many ran because the standing plan stopped holding.
#[test]
fn allocation_level2_searches_finding_the_standing_structure_again_are_said_once_an_hour() {
    let mut again = Again::default();
    assert_eq!(again.note("unheld", 0xab, NOW).as_deref(), Some(&*format!("plan=000000ab searches=1 unheld=1 since={NOW}")));
    for k in 1..=1000 {
        assert_eq!(again.note(if k % 100 == 0 { "reading" } else { "unheld" }, 0xab, NOW + 2 * k), None, "pass {k}");
    }
    let line = again.note("unheld", 0xab, NOW + 3600).expect("an hour on");
    assert_eq!(line, format!("plan=000000ab searches=1001 unheld=991 since={}", NOW + 2));
    assert_eq!(again.note("unheld", 0xab, NOW + 3602), None);
}

#[path = "allocation_level2_hold_tests.rs"]
mod hold;
