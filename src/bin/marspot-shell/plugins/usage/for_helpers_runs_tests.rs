//! Batch commands (`marspot-peer run`) against the gate: a run holds its
//! account for its own length, stops counting when it ends, and the
//! answer where no account takes it names every account.

use std::path::PathBuf;

use super::super::{Pick, choose, no_account_text};
use super::*;
use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::quota::helper_pick::{Placed, rooms_scene};

const NOW: i64 = 1_795_000_000;
/// A model with no window of its own: the week is its reading.
const PLAIN: Option<&str> = Some("opus-5-5");
const RUN_H: f64 = 0.5;

/// The week at `week`, renewing 39 hours from now.
fn room(week: f64) -> Room {
    Room::Known {
        status: "allowed".into(),
        util_5h: Some(0.1),
        util_7d: Some(week),
        reset_7d: NOW + 39 * 3600,
        models: vec![("fable".into(), Some(0.1))],
        models_measured_at: NOW - 60,
        measured_at: NOW - 60,
    }
}

fn accounts(rooms: Vec<(u8, Room)>) -> Accounts {
    let resets = rooms.iter().map(|(n, _)| (*n, Resets { five_hour: NOW + 600, week: NOW + 39 * 3600, models: Vec::new() })).collect();
    Accounts { rooms, resets, feed_at: NOW - 60 }
}

fn homes(a: &Accounts) -> Vec<(u8, PathBuf)> {
    a.rooms.iter().map(|(n, _)| (*n, PathBuf::from(format!("/h/.claude-profile-{n}")))).collect()
}

fn pick(a: &Accounts, want: &Want, placed: &mut Placed) -> Pick {
    choose(Agent::Claude, &homes(a), a, &rooms_scene(&a.rooms, &a.resets, PLAIN, NOW), PLAIN, want, placed, NOW, None)
}

fn run(id: u64) -> Want {
    Want { run: Some(id), ..Want::new(Credits::Held, RUN_H, true) }
}

/// How the gate judges P5 with `placed` counted.
fn p5(a: &Accounts, placed: &Placed) -> Result<allowance::Fit, Out> {
    let g = judge(Agent::Claude, &homes(a), a, &rooms_scene(&a.rooms, &a.resets, PLAIN, NOW), PLAIN, RHO0, placed, &run(0), NOW);
    match g.fits.iter().find(|(n, _)| *n == 5) {
        Some((_, f)) => Ok(*f),
        None => Err(g.outs.into_iter().find(|(n, _)| *n == 5).map(|(_, o)| o).expect("P5 judged")),
    }
}

/// P5 at 91% of a week that renews in 39 hours takes one run after
/// another: each holds half an hour of a pane's use, not a pane's use
/// until the renewal, which would put the stop at 74%.
#[test]
fn runs_one_run_does_not_hold_back_the_next_on_its_account() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(5, room(0.91))]);
    let mut placed = Placed::default();
    for id in [1, 2] {
        match pick(&a, &run(id), &mut placed) {
            Pick::Account(acct) => assert_eq!((acct.number, acct.stop_at), (5, Some(allowance::STOP_MOST))),
            other => panic!("run {id}: {other:?}"),
        }
    }
    assert_eq!(placed.runs().len(), 2);
    assert!(placed.runs().iter().all(|r| r.account == 5 && r.hours == RUN_H));
}

/// A helper placed there still counts as a pane until the renewal: the
/// next one finds P5's stop below its reading, and goes past it, saying
/// so, while P5 has the week left.
#[test]
fn runs_helpers_keep_the_pane_horizon() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(5, room(0.91))]);
    let mut placed = Placed::default();
    assert!(matches!(pick(&a, &Want::new(Credits::Held, RUN_H, true), &mut placed), Pick::Account(_)));
    match pick(&a, &Want::new(Credits::Held, RUN_H, true), &mut placed) {
        Pick::Account(acct) => assert!(acct.past_stop.as_deref().is_some_and(|w| w.contains("its stop is 74%")), "{acct:?}"),
        other => panic!("{other:?}"),
    }
}

/// Once the run says it ended, P5 is judged as before it was placed.
#[test]
fn runs_an_ended_run_stops_counting() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts(vec![(5, room(0.91))]);
    let mut placed = Placed::default();
    let before = p5(&a, &placed).expect("P5 fits");
    assert!(matches!(pick(&a, &run(7), &mut placed), Pick::Account(_)));
    let during = p5(&a, &placed).expect("P5 fits");
    // P5's stop is clamped at its highest, which leaves the run's held use room above it
    assert!(during.spare <= before.spare, "{during:?} {before:?}");
    assert_eq!(placed.runs().len(), 1);
    assert!(!placed.run_done(8), "another run's end clears nothing");
    assert!(placed.run_done(7));
    assert_eq!(p5(&a, &placed), Ok(before));
    assert!(!placed.run_done(7), "already cleared");
}

/// Eight accounts at their stops: the answer names each one with its
/// reason, all of it, and carries whole through the reply.
#[test]
fn runs_no_account_names_all_eight_accounts() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let a = accounts((1..=8).map(|n| (n, room(0.96))).collect());
    let Pick::NoAccount(r) = pick(&a, &run(1), &mut Placed::default()) else { panic!("an account took it") };
    assert_eq!(r.iter().map(|x| x.number).collect::<Vec<_>>(), (1..=8).collect::<Vec<_>>());
    let text = no_account_text("claude", PLAIN, &r);
    for n in 1..=8 {
        assert!(text.contains(&format!("P{n} at ")), "P{n}: {text}");
    }
    assert_eq!(text.matches("opus-5-5 is at 96%, its stop is 95%").count(), 8, "{text}");
    assert!(text.len() > 480, "longer than a log line holds: {}", text.len());
    use marspot_peer::control::{ErrorCode, Reject, Response};
    let line = Response::Err(Reject::new(ErrorCode::NoAccount, text.clone())).to_json();
    let Ok(Response::Err(back)) = Response::parse(&line) else { panic!("{line}") };
    assert_eq!(back.message, text);
}
