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
    let mut trends = Trends::default();
    let first = reading("p10", T0, Some(from), 0.90);
    let last = reading("p10", T0 + 1800, Some(to), 0.92);
    trends.note(std::slice::from_ref(&first), T0);
    trends.note(std::slice::from_ref(&last), T0 + 1800);
    let speeds: &'static _ = Box::leak(Box::new(trends.speeds(T0 + 1800)));
    let rooms = vec![(10u8, room(&last))];
    let profiles = vec![(10u8, Some("p10".to_string()))];
    let taking = vec![(1u64, 10u8, Some("opus-5-5")), (2, 10, Some("opus-5-5")), (3, 10, Some("fable-5-2"))];
    let tokens: IdMap<u64, f64> = [(1, 3.0), (2, 1.0), (3, 2.0)].into_iter().collect();
    let feed = vec![last];
    let plan = leave::plan(speeds, &rooms, &feed, &profiles, &taking, &tokens, T0 + 1800);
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
    assert_eq!(five_hours_left(&o), None);
    assert!(!closing(&o));
    let b = reading("b", now, None, 0.99);
    let o = Outlook { speeds: &speeds, account: &b, room: &room(&b), now };
    assert!(o.short(None), "the week is short");
    assert!(!closing(&o), "but that is not the five hours");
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
        host_load: Some(100.0),
        helper_bound: true,
    }
}

/// A working pane on a closing account may go; the person in it and a
/// move on its way still hold it.
#[test]
fn sched_closing_holds_only_for_the_person_and_a_move_on_its_way() {
    assert_eq!(not_now(&working()), None);
    assert_eq!(not_now(&Pane { user_here: true, ..working() }), Some(Veto::UserHere));
    assert_eq!(not_now(&Pane { move_in_flight: true, user_here: true, ..working() }), Some(Veto::MoveOnItsWay));
}
