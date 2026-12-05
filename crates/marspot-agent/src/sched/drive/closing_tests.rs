use std::time::Duration;

use marspot_term::id_hash::IdMap;

use super::*;
use crate::sched::drive::burn::{Cap, Trends, Usage};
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
    let mut trends = Trends::default();
    let first = Usage { reset_5h: Some(renews), ..reading("p10", T0, Some(from), 0.90) };
    let last = Usage { reset_5h: Some(renews), ..reading("p10", T0 + 1800, Some(to), 0.92) };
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
/// Short, not closing: the slowest stays and the rest wait for rest.
#[test]
fn sched_closing_not_while_the_five_hours_last_past_the_lead() {
    let (_, plan) = plan_of(0.63, 0.79);
    let parts: Vec<_> = (1..=3).map(|s| plan.part(s)).collect();
    assert!(parts.iter().all(|p| p.short && !p.closing), "{parts:?}");
    assert_eq!(parts.iter().filter(|p| p.stays).count(), 1, "{parts:?}");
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
