use std::path::PathBuf;

use super::super::{Limit, Pick, Recovery, choose};
use super::*;
use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::quota::helper_pick::{Placed, rooms_scene};

const NOW: i64 = 1_795_000_000;
const FABLE: Option<&str> = Some("fable-5-2");

fn room(week: f64, fable: f64, status: &str, age_s: i64) -> Room {
    Room::Known {
        status: status.into(),
        util_5h: Some(0.1),
        util_7d: Some(week),
        reset_7d: NOW + 86_400,
        models: vec![("fable".into(), Some(fable))],
        models_measured_at: NOW - age_s,
        measured_at: NOW - age_s,
    }
}

fn accounts(rooms: Vec<(u8, Room)>) -> Accounts {
    let resets = rooms.iter().map(|(n, _)| (*n, Resets { five_hour: NOW + 600, week: NOW + 86_400, models: vec![("fable".into(), NOW + 3600)] })).collect();
    Accounts { rooms, resets, feed_at: NOW - 60 }
}

fn homes(n: u8) -> Vec<(u8, PathBuf)> {
    (1..=n).map(|i| (i, PathBuf::from(format!("/h/.claude-profile-{i}")))).collect()
}

fn pick(a: &Accounts, want: &Want, placed: &mut Placed) -> Pick {
    choose(Agent::Claude, &homes(a.rooms.len() as u8), a, &rooms_scene(&a.rooms, &a.resets, FABLE, NOW), FABLE, want, placed, NOW, None)
}

fn number(p: &Pick) -> u8 {
    match p {
        Pick::Account(a) => a.number,
        Pick::NoAccount(r) => panic!("no account: {r:?}"),
    }
}

/// A Fable helper goes only where Fable is left by `min((1 − Fable)/2,
/// 1 − week)`: an account with most of its week but no Fable, or a
/// rejected one, or one read 20 minutes ago, is passed over.
#[test]
fn helpers_fable_goes_where_fable_is_left() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![
        (1, room(0.1, 0.99, "allowed", 60)),
        (2, room(0.2, 0.1, "rejected", 60)),
        (3, room(0.6, 0.2, "allowed", 20 * 60)),
        (4, room(0.7, 0.3, "allowed", 60)),
    ]);
    let p = pick(&a, &Want::new(Credits::Held, HELPER_HOURS, true), &mut Placed::default());
    assert_eq!(number(&p), 4);
    let Pick::Account(acct) = p else { unreachable!() };
    assert_eq!(acct.stop_at, Some(allowance::STOP_MOST), "no pane uses P4: the highest stop");
}

/// Two helpers asked for at once, on accounts with room for only one:
/// the second sees the first counted, so it goes past P1's default
/// stop, the only account with Fable left, and says so; once P1 is past
/// the highest stop it is turned away, with each account's reason, the
/// time it takes work again and a reset a person could claim.
#[test]
fn helpers_two_at_once_never_share_room_for_one() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    // P1's Fable is at 94% against a 95% stop: half a point left, one
    // helper's half hour is a third of a point
    let a = accounts(vec![(1, room(0.3, 0.94, "allowed", 60)), (2, room(0.2, 0.1, "rejected", 60))]);
    let mut want = Want::new(Credits::Held, HELPER_HOURS, true);
    let mut placed = Placed::default();
    let Pick::Account(first) = pick(&a, &want, &mut placed) else { panic!("the first helper was refused") };
    assert_eq!((first.number, first.past_stop.is_none()), (1, true));
    let Pick::Account(second) = pick(&a, &want, &mut placed) else { panic!("the second helper was refused with Fable left") };
    assert!(second.number == 1 && second.past_stop.as_deref().is_some_and(|w| w.contains("left after the panes there")), "{second:?}");
    let spent = accounts(vec![(1, room(0.3, 0.96, "allowed", 60)), (2, room(0.2, 0.1, "rejected", 60))]);
    want.claimable = vec![(2, "claude_fable".into())];
    let Pick::NoAccount(r) = pick(&spent, &want, &mut placed) else { panic!("a helper went past the highest stop") };
    assert_eq!(r.len(), 2);
    assert!(matches!(&r[0], Recovery { number: 1, why: Some(w), limit: Limit::UsedUp, .. } if w.contains("is used up")), "{r:?}");
    let Recovery { number: 2, why: Some(w), .. } = &r[1] else { panic!("{r:?}") };
    assert!(w.contains("refuses work now (rejected)") && w.contains("claimable claude_fable reset"), "{w}");
}

/// An asked stop is kept (never above 95%), and an account whose
/// reading has reached it takes no more.
#[test]
fn helpers_an_account_at_the_asked_stop_takes_nothing() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.3, 0.6, "allowed", 60)), (2, room(0.3, 0.2, "allowed", 60))]);
    let want = Want { stop_at: Some(0.5), ..Want::new(Credits::Held, HELPER_HOURS, true) };
    let p = pick(&a, &want, &mut Placed::default());
    assert_eq!(number(&p), 2);
    let Pick::Account(acct) = p else { unreachable!() };
    assert_eq!(acct.stop_at, Some(0.5));
}

/// The runs of one batch stay on the account the batch is on while it
/// can take them, whichever the rule would rank first, and leave it
/// once it cannot.
#[test]
fn runs_of_one_batch_stay_on_one_account_while_it_can_take_them() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.5, 0.3, "allowed", 60)), (2, room(0.3, 0.2, "allowed", 60))]);
    for n in [1, 2] {
        let want = Want { prefer: Some(n), ..Want::new(Credits::Held, HELPER_HOURS, true) };
        assert_eq!(number(&pick(&a, &want, &mut Placed::default())), n);
    }
    let spent = accounts(vec![(1, room(0.5, 0.97, "allowed", 60)), (2, room(0.3, 0.2, "allowed", 60))]);
    let want = Want { prefer: Some(1), ..Want::new(Credits::Held, HELPER_HOURS, true) };
    assert_eq!(number(&pick(&spent, &want, &mut Placed::default())), 2);
}

/// Fable filled in for a helper that asked for no model gives way to
/// the ordinary pick where no account has Fable left; a Fable the
/// caller named is never given up.
#[test]
fn helpers_a_filled_in_fable_falls_back_where_none_is_left() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.3, 0.99, "allowed", 60)), (2, room(0.2, 0.98, "allowed", 60))]);
    let named = pick(&a, &Want::new(Credits::Held, HELPER_HOURS, true), &mut Placed::default());
    assert!(matches!(&named, Pick::NoAccount(r) if r.iter().all(|x| x.why.is_some())), "{named:?}");
    let filled = pick(&a, &Want::new(Credits::Held, HELPER_HOURS, false), &mut Placed::default());
    let Pick::Account(acct) = filled else { panic!("the filled-in model did not fall back: {filled:?}") };
    assert!([1, 2].contains(&acct.number));
    assert_eq!(acct.stop_at, None, "the ordinary pick weighs no stop");
}

/// Every account read more than 15 minutes ago: the refusal says the
/// readings are too old, not that the model is spent.
#[test]
fn helpers_every_account_stale_says_so() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(1, room(0.1, 0.1, "allowed", 20 * 60)), (2, room(0.2, 0.2, "allowed", 30 * 60))]);
    let Pick::NoAccount(r) = pick(&a, &Want::new(Credits::Held, HELPER_HOURS, true), &mut Placed::default()) else { panic!("a stale account was taken") };
    assert!(r.len() == 2 && r.iter().all(|x| x.limit == Limit::Stale), "{r:?}");
    let text = super::super::no_account_text("claude", FABLE, &r);
    assert!(text.contains("every account was skipped, usage readings older than 15 min"), "{text}");
    let one_short = accounts(vec![(1, room(0.1, 0.1, "allowed", 20 * 60)), (2, room(0.2, 0.99, "allowed", 60))]);
    let Pick::NoAccount(r) = pick(&one_short, &Want::new(Credits::Held, HELPER_HOURS, true), &mut Placed::default()) else { panic!("an account was taken") };
    assert!(!super::super::no_account_text("claude", FABLE, &r).contains("older than"), "{r:?}");
}
