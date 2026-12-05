use marspot_term::id_hash::IdMap;

use super::*;
use crate::sched::drive::burn::{Cap, Trends};
use crate::sched::drive::leave;

const T0: i64 = 1_795_000_000;

/// An account read at `at`: five hours, week and Fable used.
fn reading(at: i64, five: f64, week: f64, fable: f64) -> Usage {
    Usage {
        email: "P9".into(),
        util_5h: Some(five),
        util_7d: Some(week),
        reset_5h: Some(T0 + 5 * 3600),
        reset_7d: Some(T0 + 4 * 86_400),
        caps: vec![Cap { label: "Fable".into(), util: Some(fable), reset: Some(T0 + 4 * 86_400) }],
        collected_at: at,
        ..Usage::default()
    }
}

fn room(u: &Usage) -> Room {
    let models = u.caps.iter().map(|c| (c.label.to_ascii_lowercase(), c.util)).collect();
    Room::Known { status: "allowed".into(), util_5h: u.util_5h, util_7d: u.util_7d, reset_7d: u.reset_7d.unwrap(), models, models_measured_at: u.collected_at, measured_at: u.collected_at }
}

/// The plan says of an account how long it lasts each kind of pane, the
/// speeds it read and each pane's speed, and a line of that reads back
/// as the same account.
#[test]
fn sched_leave_record_says_what_the_plan_read_and_reads_back() {
    // five hours from nothing to 26 points in 38 minutes, the week 30 to 36
    let mut trends = Trends::default();
    let first = reading(T0, 0.0, 0.30, 0.32);
    let last = reading(T0 + 2280, 0.26, 0.36, 0.45);
    trends.note(std::slice::from_ref(&first), T0);
    trends.note(std::slice::from_ref(&last), T0 + 2280);
    let speeds = trends.speeds(T0 + 2280);
    let rooms = vec![(9u8, room(&last))];
    let profiles = vec![(9u8, Some("P9".to_string()))];
    let taking = vec![(432u64, 9u8, Some("fable-5-2")), (441, 9, Some("opus-5-5"))];
    let tokens: IdMap<u64, f64> = [(432, 3.0), (441, 1.0)].into_iter().collect();
    let plan = leave::plan(&speeds, &rooms, std::slice::from_ref(&last), &profiles, &taking, &tokens, &IdMap::default(), T0 + 2280);
    let got = plan.record();
    assert_eq!(got.len(), 1);
    let a = &got[0];
    // (0.98 - 0.26) / (0.26 / 2280 s), as the shell said: 1.8 h
    let h = a.hours.unwrap();
    assert!((h - 0.72 / (0.26 * 3600.0 / 2280.0)).abs() < 1e-9, "{h}");
    assert!(a.fable_h.unwrap() <= h);
    assert_eq!(a.speeds.map(|s| s.is_some()), [true, true, true]);
    assert_eq!(a.panes.iter().map(|p| p.0).collect::<Vec<_>>(), [432, 441]);
    assert!((a.panes[0].1 - 3.0 * a.panes[1].1).abs() < 1e-12, "speeds shared by tokens");
    let back = Account::parse(9, &a.detail()).unwrap();
    assert_eq!(back.panes.iter().map(|p| p.0).collect::<Vec<_>>(), [432, 441]);
    for (x, y) in back.speeds.iter().zip(&a.speeds) {
        assert!((x.unwrap() - y.unwrap()).abs() < 1e-5);
    }
    assert!((back.hours.unwrap() - h).abs() < 1e-3);
}

fn acct(profile: u8, hours: f64, panes: &[u64]) -> Account {
    Account { profile, hours: Some(hours), fable_h: Some(hours * 0.8), speeds: [Some(0.01); 3], panes: panes.iter().map(|p| (*p, 0.002)).collect() }
}

/// A day of plans every 30 seconds whose hours waver by a tenth about
/// three hours, and about the two hours the plan leaves at, writes the
/// first line of each account and nothing more.
#[test]
fn sched_leave_record_a_day_of_wavering_speeds_writes_one_line_an_account() {
    let mut r = Recorder::default();
    let mut lines = 0;
    for k in 0..2880i64 {
        let w = if k % 2 == 0 { 1.05 } else { 0.95 };
        let plan = vec![acct(1, 3.0 * w, &[7, 8]), acct(2, 2.0 * w, &[9])];
        lines += r.due(plan, T0 + 30 * k).len();
    }
    assert_eq!(lines, 2);
}

/// A real change writes a second line: hours falling past the two
/// hours the plan leaves at, a pane joining, the hours moving by a
/// fifth; not within the gaps.
#[test]
fn sched_leave_record_a_real_change_writes_a_line() {
    let mut r = Recorder::default();
    let due = |r: &mut Recorder, h: f64, panes: &[u64], t: i64| r.due(vec![acct(1, h, panes)], T0 + t).len();
    assert_eq!(due(&mut r, 3.0, &[7], 0), 1);
    assert_eq!(due(&mut r, 1.5, &[7], 60), 0, "within the gap");
    let c = CHANGE_GAP_S;
    assert_eq!(due(&mut r, 1.5, &[7], c), 1, "crossed the two hours");
    assert_eq!(due(&mut r, 1.5, &[7, 8], 2 * c), 0, "a pane joining waits for the longer gap");
    assert_eq!(due(&mut r, 1.5, &[7, 8], c + GAP_S), 1, "a pane joined");
    assert_eq!(due(&mut r, 1.1, &[7, 8], 2 * c + GAP_S), 0, "a fifth before the gap");
    assert_eq!(due(&mut r, 1.1, &[7, 8], c + 2 * GAP_S), 1, "a fifth after it");
    assert_eq!(due(&mut r, 1.1, &[7, 8], 9 * GAP_S), 0, "nothing changed");
}

/// An account the plan leaves out for a pass (its room unread) and has
/// again within the gap writes nothing new: the gap still holds.
#[test]
fn sched_leave_record_an_account_back_within_the_gap_writes_nothing() {
    let mut r = Recorder::default();
    assert_eq!(r.due(vec![acct(1, 3.0, &[7]), acct(2, 3.0, &[8])], T0).len(), 2);
    assert_eq!(r.due(vec![acct(1, 3.0, &[7])], T0 + 30).len(), 0);
    assert_eq!(r.due(vec![acct(1, 3.0, &[7]), acct(2, 3.0, &[8])], T0 + 60).len(), 0, "back within the gap");
    assert_eq!(r.due(vec![acct(1, 3.0, &[7]), acct(2, 1.5, &[8])], T0 + 120).len(), 0, "a crossing still waits for its gap");
}

/// An account the plan has not had for `GAP_S` is forgotten: when it
/// comes back its line is written at once.
#[test]
fn sched_leave_record_a_pruned_account_is_forgotten() {
    let mut r = Recorder::default();
    assert_eq!(r.due(vec![acct(1, 3.0, &[7]), acct(2, 3.0, &[8])], T0).len(), 2);
    assert_eq!(r.due(vec![acct(1, 3.0, &[7])], T0 + GAP_S).len(), 0);
    assert_eq!(r.len(), 1);
    assert_eq!(r.due(vec![acct(1, 3.0, &[7]), acct(2, 3.0, &[8])], T0 + GAP_S + 60).len(), 1);
}

#[test]
fn sched_leave_record_detail_reads_back() {
    let empty = Account { profile: 2, ..Account::default() };
    assert_eq!(empty.detail(), "hours=- fable_h=- w=- h5=- f=- panes=-");
    assert_eq!(Account::parse(2, &empty.detail()), Some(empty));
    assert_eq!(Account::parse(2, "to=P3 why=waste"), None);
}
