use std::path::PathBuf;

use super::super::{Limit, Pick, choose, no_account_text};
use super::*;
use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::quota::helper_pick::{Placed, rooms_scene};

const NOW: i64 = 1_795_000_000;
const FABLE: Option<&str> = Some("fable-5-2");
/// Fable renews in three days: one Fable pane at the usual speed is
/// expected to use more than half its window by then, so the default
/// stop is the lowest, 50%.
const FABLE_RENEWS_H: i64 = 72;

fn room(week: f64, fable: f64, status: &str) -> Room {
    Room::Known {
        status: status.into(),
        util_5h: Some(0.1),
        util_7d: Some(week),
        reset_7d: NOW + 4 * 86_400,
        models: vec![("fable".into(), Some(fable))],
        models_measured_at: NOW - 60,
        measured_at: NOW - 60,
    }
}

fn accounts(rooms: Vec<(u8, Room)>) -> Accounts {
    let renews = |n: u8| (n, Resets { five_hour: NOW + 600, week: NOW + 4 * 86_400, models: vec![("fable".into(), NOW + FABLE_RENEWS_H * 3600)] });
    let resets = rooms.iter().map(|(n, _)| renews(*n)).collect();
    Accounts { rooms, resets, feed_at: NOW - 60 }
}

/// `choose` on `a`, with one Fable pane at the usual speed on each of
/// `busy`.
fn pick(a: &Accounts, busy: &[u8], want: &Want) -> Pick {
    pick_with(a, busy, want, &mut Placed::default())
}

/// [`pick`], with what marspot already `placed`.
fn pick_with(a: &Accounts, busy: &[u8], want: &Want, placed: &mut Placed) -> Pick {
    let homes: Vec<(u8, PathBuf)> = a.rooms.iter().map(|(n, _)| (*n, PathBuf::from(format!("/h/.claude-profile-{n}")))).collect();
    let mut scene = rooms_scene(&a.rooms, &a.resets, FABLE, NOW);
    for (q, l) in scene.accounts.iter().zip(scene.loads.iter_mut()) {
        if busy.contains(&q.id) {
            l.add(Class::Restricted, RHO0);
        }
    }
    choose(Agent::Claude, &homes, a, &scene, FABLE, want, placed, NOW, None)
}

/// Work that needs 8.1 points of Fable at its speed, as the reported
/// helper did.
fn want() -> Want {
    Want::new(Credits::Held, 0.081 / RHO0, true)
}

/// P1 to P7 rejected; P8 and P9 each with a Fable pane, and 2.3 and 5.2
/// points of Fable left under their default stop of 50% after it, 8.1
/// needed: the reported refusals.
fn reported() -> Accounts {
    let mut rooms: Vec<(u8, Room)> = (1..=7).map(|n| (n, room(0.4, 0.3, "rejected"))).collect();
    rooms.push((8, room(0.3, 0.292, "allowed")));
    rooms.push((9, room(0.3, 0.234, "allowed")));
    accounts(rooms)
}

/// The reported fleet: under the default stop no account takes the
/// helper, so it goes past it, to P9, which has the most Fable left, and
/// the answer says so; with a stop of 90% asked, it fits as it did.
#[test]
fn helpers_past_the_default_stop_go_where_most_is_left() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = reported();
    let Pick::Account(acct) = pick(&a, &[8, 9], &want()) else { panic!("refused with Fable left") };
    assert_eq!((acct.number, acct.stop_at), (9, Some(allowance::STOP_MOST)));
    let note = acct.past_stop.expect("no word of the default stop");
    assert!(note.contains("past the default stop line") && note.contains("P9 has the most room for fable-5-2, 35.8 points of room under 95% at 23% now"), "{note}");
    assert!(note.contains("5.2 points of fable-5-2 left after the panes there, 8.1 needed"), "{note}");
    let asked = Want { stop_at: Some(0.9), ..want() };
    let Pick::Account(acct) = pick(&a, &[8, 9], &asked) else { panic!("a 90% stop was refused") };
    assert!([8, 9].contains(&acct.number) && acct.past_stop.is_none(), "{acct:?}");
}

/// Every account's Fable used up: no account, and the reason is that.
#[test]
fn helpers_with_every_quota_used_up_get_no_account_saying_so() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.3, 1.0, "allowed")), (2, room(0.3, 0.97, "allowed"))]);
    let Pick::NoAccount(r) = pick(&a, &[1, 2], &want()) else { panic!("placed with no Fable left") };
    assert!(r.iter().all(|x| x.limit == Limit::UsedUp), "{r:?}");
    let text = no_account_text("claude", FABLE, &r);
    assert!(text.contains("(quota used up on P1, P2)") && text.contains("past the 95% any helper runs to"), "{text}");
}

/// Fable left only on a logged-out and a rejected account: the refusal
/// says a login is needed or the API refuses, not that quota is gone.
#[test]
fn helpers_with_room_only_where_refused_say_login_or_refused() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.2, 0.1, "auth_error")), (2, room(0.2, 0.1, "rejected")), (3, room(0.3, 1.0, "allowed"))]);
    let Pick::NoAccount(r) = pick(&a, &[], &want()) else { panic!("placed on a refused account") };
    let limits: Vec<Limit> = r.iter().map(|x| x.limit).collect();
    assert_eq!(limits, [Limit::Login, Limit::Refused, Limit::UsedUp]);
    let text = no_account_text("claude", FABLE, &r);
    assert!(text.contains("(login needed on P1; refused by the API on P2; quota used up on P3)") && text.contains("it needs a login (auth_error)"), "{text}");
}

/// A stop the caller asked for is its own limit: nothing goes past it,
/// and the refusal names it.
#[test]
fn helpers_never_go_past_an_asked_stop() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.3, 0.6, "allowed")), (2, room(0.3, 0.7, "allowed"))]);
    let asked = Want { stop_at: Some(0.5), ..want() };
    let Pick::NoAccount(r) = pick(&a, &[], &asked) else { panic!("placed past the asked stop") };
    assert!(r.iter().all(|x| x.limit == Limit::AskedStop), "{r:?}");
    let text = no_account_text("claude", FABLE, &r);
    assert!(text.contains("(at the stop you asked for on P1, P2)") && text.contains("its stop is 50%, with the stop you asked for"), "{text}");
}

/// Fable at 60% on the only account: helpers go past the default stop
/// until the ones placed there book the room under 95% (17.5 points,
/// 8.1 each, the last one booked at a need of 0); then the refusal says
/// marspot's own helpers took it, not that the quota is used up.
#[test]
fn helpers_refused_for_room_marspot_booked_say_so() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.3, 0.6, "allowed"))]);
    let mut placed = Placed::default();
    let mut started = 0;
    let r = loop {
        match pick_with(&a, &[], &want(), &mut placed) {
            Pick::Account(acct) => assert_eq!(acct.number, 1),
            Pick::NoAccount(r) => break r,
        }
        started += 1;
        assert!(started < 10, "never refused");
    };
    assert_eq!(started, 3);
    assert_eq!(r.iter().map(|x| x.limit).collect::<Vec<_>>(), [Limit::Booked]);
    let text = no_account_text("claude", FABLE, &r);
    assert!(text.contains("(room under 95% taken by helpers/runs marspot placed on P1)") && text.contains("the room under 95% is taken by helpers/runs marspot placed there"), "{text}");
    assert!(!text.contains("used up"), "{text}");
}

/// A spent account says which window is spent: five hours, the week or
/// the model's own cap.
#[test]
fn helpers_on_a_spent_account_name_the_window() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let Room::Known { status, util_7d, reset_7d, models, models_measured_at, measured_at, .. } = room(0.3, 0.2, "allowed") else { unreachable!() };
    let five = Room::Known { status, util_5h: Some(0.99), util_7d, reset_7d, models, models_measured_at, measured_at };
    let week = room(1.0, 0.2, "allowed");
    let a = accounts(vec![(1, five), (2, week), (3, room(0.3, 1.0, "allowed"))]);
    let Pick::NoAccount(r) = pick(&a, &[], &want()) else { panic!("placed on a spent account") };
    assert!(r.iter().all(|x| x.limit == Limit::UsedUp), "{r:?}");
    let why = |n: u8| r.iter().find(|x| x.number == n).and_then(|x| x.why.clone()).unwrap_or_default();
    assert_eq!((why(1), why(2), why(3)), ("its 5-hour window is used up".into(), "its 7-day window is used up".into(), "its fable cap is used up".into()));
}
