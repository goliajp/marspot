use std::time::Duration;

use marspot_term::id_hash::IdMap;

use super::*;
use crate::sched::drive::burn::{self, Cap, Trends, Usage};
use crate::sched::drive::leave;

const T0: i64 = 1_795_000_000;
/// The five hours renew this long after the last reading.
const RENEWS_IN: i64 = 3 * 3600;

/// An account read at `at`: five hours and week used.
fn reading(email: &str, at: i64, five: Option<f64>, week: f64) -> Usage {
    Usage {
        email: email.into(),
        util_5h: five,
        util_7d: Some(week),
        reset_5h: five.map(|_| T0 + 1800 + RENEWS_IN),
        reset_7d: Some(T0 + 4 * 86_400),
        caps: vec![Cap { label: "Fable".into(), util: Some(0.6), reset: Some(T0 + 4 * 86_400) }],
        collected_at: at,
        ..Usage::default()
    }
}

fn room(u: &Usage) -> Room {
    let models = u.caps.iter().map(|c| (c.label.to_ascii_lowercase(), c.util)).collect();
    Room::Known { status: "allowed".into(), util_5h: u.util_5h, util_7d: u.util_7d, reset_7d: u.reset_7d.unwrap(), models, models_measured_at: u.collected_at, measured_at: u.collected_at }
}

/// Three panes on P10, read twice half an hour apart: the five hours
/// from `from` to `to`, the week from 0.90 to 0.92.
fn plan_of(from: f64, to: f64) -> (Vec<Usage>, leave::Plan<'static>) {
    plan_renewing(from, to, T0 + 1800 + RENEWS_IN)
}

/// The same, the five hours renewing at `renews`.
fn plan_renewing(from: f64, to: f64, renews: i64) -> (Vec<Usage>, leave::Plan<'static>) {
    plan_week(from, to, renews, [0.90, 0.92])
}

/// The same, the week read at `week` half an hour apart.
fn plan_week(from: f64, to: f64, renews: i64, week: [f64; 2]) -> (Vec<Usage>, leave::Plan<'static>) {
    let mut trends = Trends::default();
    let first = Usage { reset_5h: Some(renews), ..reading("p10", T0, Some(from), week[0]) };
    let last = Usage { reset_5h: Some(renews), ..reading("p10", T0 + 1800, Some(to), week[1]) };
    trends.note(std::slice::from_ref(&first), T0);
    trends.note(std::slice::from_ref(&last), T0 + 1800);
    let speeds: &'static _ = Box::leak(Box::new(trends.speeds(T0 + 1800)));
    let rooms = vec![(10u8, room(&last))];
    let profiles = vec![(10u8, Some("p10".to_string()))];
    let taking = vec![(1u64, 10u8, Some("opus-5-5")), (2, 10, Some("opus-5-5")), (3, 10, Some("fable-5-2"))];
    let tokens: IdMap<u64, f64> = [(1, 3.0), (2, 1.0), (3, 2.0)].into_iter().collect();
    let feed = vec![last];
    let plan = leave::plan(speeds, &rooms, &feed, &profiles, &taking, &tokens, &IdMap::default(), T0 + 1800);
    (feed, plan)
}

/// The five hours go from 78% to 94% in half an hour: 0.04 left at 0.32
/// an hour is under ten minutes, so every pane on it is closing and none
/// stays to use the rest.
#[test]
fn sched_closing_five_hours_fill_within_minutes_every_pane_leaves() {
    let (_, plan) = plan_of(0.78, 0.94);
    for sid in 1..=3 {
        let part = plan.part(sid);
        assert!(part.short && part.closing && !part.stays, "{sid}: {part:?}");
    }
}

/// From 63% to 79%: 0.19 left at 0.32 an hour is over half an hour.
/// Not closing, and the five hours alone do not make the account short:
/// every pane stays and uses them.  A week with 0.06 left at 0.08 an
/// hour, under an hour, does: the slowest stays and the rest wait for
/// rest.
#[test]
fn sched_closing_not_while_the_five_hours_last_past_the_lead() {
    let renews = T0 + 1800 + RENEWS_IN;
    let (_, plan) = plan_week(0.63, 0.79, renews, [0.50, 0.52]);
    let parts: Vec<_> = (1..=3).map(|s| plan.part(s)).collect();
    assert!(parts.iter().all(|p| !p.short && !p.closing && !p.stays), "{parts:?}");
    let (_, plan) = plan_week(0.63, 0.79, renews, [0.90, 0.94]);
    let parts: Vec<_> = (1..=3).map(|s| plan.part(s)).collect();
    assert!(parts.iter().all(|p| p.short && !p.closing), "{parts:?}");
    assert_eq!(parts.iter().filter(|p| p.stays).count(), 1, "{parts:?}");
}

/// P11 after the owner put fifteen panes on it, 2026-12-09 23:11Z: its
/// week renews in 12.8 h, its five hours in 4.1 h and fill at the speed
/// they are used before that.  They count as filling only once a last
/// step or a closing reading says so: until then every pane stays, and
/// the leave plan sees the five hours bound it.
#[test]
fn sched_closing_a_full_p11_keeps_its_panes_until_its_five_hours_are_nearly_spent() {
    let now = T0 + 1800;
    let renews = now + 4 * 3600 + 360;
    let p11 = |five: [f64; 2]| {
        let mut trends = Trends::default();
        let at = |t, f, w| Usage { reset_5h: Some(renews), reset_7d: Some(now + 46_000), ..reading("p11", t, Some(f), w) };
        let (first, last) = (at(T0, five[0], 0.02), at(now, five[1], 0.12));
        trends.note(std::slice::from_ref(&first), T0);
        trends.note(std::slice::from_ref(&last), now);
        let speeds: &'static _ = Box::leak(Box::new(trends.speeds(now)));
        let rooms = vec![(11u8, room(&last))];
        let profiles = vec![(11u8, Some("p11".to_string()))];
        let taking: Vec<leave::Taking> = (1..=15u64).map(|s| (s, 11u8, Some("opus-5-5"))).collect();
        let tokens: IdMap<u64, f64> = (1..=15u64).map(|s| (s, 1.0 + s as f64)).collect();
        let feed = vec![last];
        let plan = leave::plan(speeds, &rooms, &feed, &profiles, &taking, &tokens, &IdMap::default(), now);
        (feed, plan)
    };
    // 8% to 40% in half an hour: spent in about 54 minutes, hours before
    // the renewal; the week lasts
    let (feed, plan) = p11([0.08, 0.40]);
    assert!((1..=15).all(|s| !plan.part(s).short), "{:?}", plan.part(1));
    let hours = plan.part(1).hours.unwrap();
    assert!(hours < 1.0, "the five hours bound the plan's hours: {hours}");
    let o = Outlook { speeds: &Trends::default().speeds(now), account: &feed[0], room: &room(&feed[0]), now };
    assert!(o.hours_left(None, burn::Load { week: 0.05, fable: 0.0 }, Some(burn::Load::default())).is_some_and(|h| h < 4.1), "a target's five hours count the load sent there");
    // 80%: still past the lead
    let (_, plan) = p11([0.50, 0.80]);
    assert!((1..=15).all(|s| !plan.part(s).short), "{:?}", plan.part(1));
    // at the last step, or closing before the next reading: they leave
    let (_, plan) = p11([0.66, 0.96]);
    assert!((1..=15).all(|s| plan.part(s).short), "{:?}", plan.part(1));
    assert_eq!((1..=15).filter(|s| plan.part(*s).stays).count(), 0, "{:?}", plan.part(1));
}

/// A window that renews before it fills does not close; an account with
/// no five-hour window never does.
#[test]
fn sched_closing_not_when_the_window_renews_first_or_there_is_none() {
    let now = T0 + 1800;
    let mut trends = Trends::default();
    let renewing = |at, five| Usage { reset_5h: Some(now + 300), ..reading("a", at, Some(five), 0.5) };
    trends.note(&[renewing(T0, 0.78), reading("b", T0, None, 0.90)], T0);
    trends.note(&[renewing(now, 0.94), reading("b", now, None, 0.99)], now);
    let speeds = trends.speeds(now);
    let a = renewing(now, 0.94);
    let o = Outlook { speeds: &speeds, account: &a, room: &room(&a), now };
    assert_eq!(shut(&o), None);
    assert_eq!(closing(&o), None);
    let b = reading("b", now, None, 0.99);
    let o = Outlook { speeds: &speeds, account: &b, room: &room(&b), now };
    assert!(o.short(None), "the week is short");
    assert_eq!(closing(&o), None, "but that is not the five hours");
}

/// P12 at 2026-12-11 19:00Z: its five hours read 0.21 to 0.24 over the
/// ninety minutes before they renewed at 1797015599, the week 0.68, Fable
/// 0.49.  Six seconds past the renewal the row still carries the old end
/// and the room reads the five hours as unused; at about 0.02 an hour the
/// fresh window lasts days, far past the five hours it can run.  Read as
/// a window with no end, it closed (its lead at that speed is some eighty
/// hours) and sent every pane the lapse rules had just put on P12 away
/// with `leave_early`.
/// P12 six seconds past its five hours renewing, as `last` reads it:
/// the row with the old end, the speeds and the room as the scan has
/// them, and the time.
fn p12_just_renewed() -> (&'static burn::Speeds, Usage, Room, i64) {
    let (renewed, now) = (1_797_015_599, 1_797_015_605);
    let at = |t: i64, five: f64| Usage {
        email: "p12".into(),
        util_5h: Some(five),
        util_7d: Some(0.68),
        reset_5h: Some(renewed),
        reset_7d: Some(1_797_472_799),
        caps: vec![Cap { label: "Fable".into(), util: Some(0.49), reset: Some(1_797_472_799) }],
        collected_at: t,
        ..Usage::default()
    };
    let mut trends = Trends::default();
    for (t, five) in [(1_797_010_475, 0.21), (1_797_012_325, 0.23), (1_797_015_398, 0.24)] {
        trends.note(&[at(t, five)], t);
    }
    let last = at(1_797_015_398, 0.24);
    trends.note(std::slice::from_ref(&last), now);
    let speeds: &'static _ = Box::leak(Box::new(trends.speeds(now)));
    let h5 = speeds.per_hour("p12", "5h").unwrap();
    assert!((0.02..0.023).contains(&h5), "{h5}");
    // the room as the scan reads it past the renewal: nothing used
    let room = room(&Usage { util_5h: Some(0.0), ..last.clone() });
    (speeds, last, room, now)
}

#[test]
fn sched_closing_not_for_a_five_hour_window_that_has_just_renewed() {
    let (speeds, last, room, now) = p12_just_renewed();
    let o = Outlook { speeds, account: &last, room: &room, now };
    assert_eq!(closing(&o), None, "{:?}", shut(&o));
    let taking = vec![(429u64, 12u8, Some("opus-5-5")), (441, 12, Some("opus-5-5")), (479, 12, Some("fable-5-2")), (487, 12, Some("opus-5-5"))];
    let tokens: IdMap<u64, f64> = taking.iter().map(|(s, _, _)| (*s, 1.0)).collect();
    let plan = leave::plan(speeds, &[(12, room)], std::slice::from_ref(&last), &[(12, Some("p12".into()))], &taking, &tokens, &IdMap::default(), now);
    for (sid, _, _) in &taking {
        let part = plan.part(*sid);
        assert!(!part.closing && !part.short, "{sid}: {part:?}");
    }
}

/// The same P12 as a target: its week read 0.68 throughout, no speed
/// over these readings.  A pane using 0.05 of a week an hour adds 0.17
/// an hour to its five hours, 0.19 with the 0.02 they run at, so at
/// that speed the fresh window would fill in 5.1 hours; but it renews
/// within five, so only the week bounds P12, 0.32 left at 0.05 an hour,
/// 6.4 hours, and it lasts the six hours a target must.  Read as a
/// window that never renews, P12 was no target and the hours given for
/// it were the five hours' 5.1.
#[test]
fn sched_lasting_counts_a_five_hour_window_that_has_just_renewed_as_renewing() {
    let (speeds, last, room, now) = p12_just_renewed();
    let o = Outlook { speeds, account: &last, room: &room, now };
    let week = 0.32 / (speeds.per_hour("p12", "7d").unwrap_or(0.0) + 0.05);
    assert!((6.0..6.5).contains(&week), "{week}");
    let plan = leave::plan(speeds, &[(12, room.clone())], std::slice::from_ref(&last), &[(12, Some("p12".into()))], &[], &IdMap::default(), &IdMap::default(), now);
    assert!(plan.lasting(6, Some("opus-5-5"), 0.05).iter().any(|(p, _)| *p == 12), "lasts {}", plan.lasts(12, Some("opus-5-5"), 0.05));
    let h = o.hours_left(Some("opus-5-5"), burn::Load { week: 0.05, fable: 0.0 }, None).unwrap();
    assert!((h - week).abs() < 1e-9, "{h} against the week's {week}");
}

fn working() -> Pane {
    Pane {
        awaiting_user: false,
        user_here: false,
        work_in_flight: true,
        own_timer: true,
        idle_for: Duration::from_secs(2),
        since_last: Some(Duration::from_secs(60)),
        move_in_flight: false,
        host_load: Some(4.0),
        helper_bound: true,
    }
}

const BUSY: f64 = 16.0;

/// A working pane on a closing account may go, settling, helper-bound
/// and moved within the half hour as well; the person in it and a move
/// on its way still hold it.
#[test]
fn sched_closing_holds_only_for_the_person_and_a_move_on_its_way() {
    let pane = Pane { idle_for: Duration::ZERO, since_last: Some(Duration::from_secs(60)), ..working() };
    assert_eq!(not_now(&pane, BUSY, false), None);
    assert_eq!(not_now(&Pane { user_here: true, ..working() }, BUSY, false), Some(Veto::UserHere));
    assert_eq!(not_now(&Pane { move_in_flight: true, user_here: true, ..working() }, BUSY, false), Some(Veto::MoveOnItsWay));
}

/// From 78% to 94% the five hours fill in 0.04 / 0.32 h = 450 s, and
/// they renew a minute after that.  Waiting out that minute and the
/// refusal's stall costs each pane less than a move, so the refusal
/// path would keep it there (`v5::waits`), and nobody leaves early for
/// the five hours.
#[test]
fn sched_closing_not_when_the_window_renews_a_minute_after_it_fills() {
    let now = T0 + 1800;
    let (_, plan) = plan_renewing(0.78, 0.94, now + 450 + 60);
    for sid in 1..=3 {
        let part = plan.part(sid);
        assert!(part.short && !part.closing, "{sid}: {part:?}");
    }
    let fastest = plan.part(1).speed;
    let switch = crate::sched::level2::v5::switch(crate::quota::waste::switch_cost(crate::quota::Class::Plain, None), fastest);
    assert!(crate::sched::level2::v5::waits(fastest, 60.0 / 3600.0, switch), "the refusal path waits the minute out");
}

/// The machine overloaded holds a leave from a closing account as it
/// holds any other move: several restarts at once on a saturated machine
/// stall.
#[test]
fn sched_closing_held_while_the_machine_is_overloaded() {
    assert_eq!(not_now(&Pane { host_load: Some(BUSY + 0.5), ..working() }, BUSY, false), Some(Veto::Overloaded));
    assert_eq!(not_now(&Pane { host_load: Some(BUSY), ..working() }, BUSY, false), None);
}

/// One such leave a pass: the account's panes restart one after another.
#[test]
fn sched_closing_one_leave_a_pass() {
    assert_eq!(not_now(&working(), BUSY, true), Some(Veto::AnotherMoved));
}

/// The lead at the speed of the 0.78 to 0.94 readings: a feed pass, the
/// landing, a step of the last reading and of the speed's span.
#[test]
fn sched_closing_lead_is_a_pass_a_landing_and_the_reading_error() {
    let lead = lead_h(0.32, 0.04);
    let want = (300.0 + 120.0) / 3600.0 + 0.01 / 0.32 + 0.04 * 0.04 / (0.32 * 0.32);
    assert!((lead - want).abs() < 1e-12, "{lead}");
    assert!(lead > 0.125, "the 450 s fill is inside it");
    assert!(lead_h(0.32, 0.19) < 0.19 / 0.32, "the 0.19 left is not");
}

/// The window shut for hours sends even the slowest pane; shut for a
/// minute it keeps the fastest; with no renewal read the pane goes.
#[test]
fn sched_closing_worth_weighs_the_shut_hours_against_the_move() {
    let rewrite = crate::quota::waste::switch_cost(crate::quota::Class::Plain, None);
    assert!(worth(Some(2.9), 0.0067, rewrite));
    assert!(!worth(Some(60.0 / 3600.0), 0.02, rewrite));
    assert!(worth(None, 0.0001, rewrite));
}
