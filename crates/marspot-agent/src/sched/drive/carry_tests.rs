//! Passes on inputs only the clock moved keep the standing windows: a
//! window planned at a cut that stays where it is arrives, a deadline
//! stays where it was placed, and a switch that stops averting a refusal
//! within `EXEMPT_H` between two events is seen at the same tick by a
//! driver passing every two seconds and by one passing at events and `due`.

use super::frames::{Frame, every, first_said_difference, sparse, watch_differs};
use super::{Obs, Planner};
use crate::sched::level2::tests::{acct, input, pane};
use crate::sched::level2::{Account, Pane};

const T0: i64 = 1_800_000_000;

/// The scan at `at` of `a` and `p`.
fn frame(at: i64, a: &[Account], p: &[Pane]) -> Frame {
    Frame::of(&Obs { now: at, input: &input(a, p), refused: false, offers: 0, outside: &[], digest: None, today: None })
}

/// `a` and `p` as at `dh` hours later, only the clock moved.
fn moved(a: &[Account], p: &[Pane], dh: f64) -> (Vec<Account>, Vec<Pane>) {
    let mut a = a.to_vec();
    for x in &mut a {
        (x.q.t, x.q.tf) = ((x.q.t - dh).max(0.0), (x.q.tf - dh).max(0.0));
    }
    let mut p = p.to_vec();
    for x in &mut p {
        x.earliest_h = (x.earliest_h - dh).max(0.0);
    }
    (a, p)
}

/// One account emptying within hours with a fast and a slow pane on it,
/// the fast one free to leave after `earliest` hours.
fn fleet(r: f64, earliest: f64) -> (Vec<Account>, Vec<Pane>) {
    let a = vec![acct(1, r, 0.0, 100.0), acct(2, 0.6, 0.0, 120.0)];
    let mut p = vec![pane(10, 1, false, 0.0, 0.004), pane(11, 1, false, 0.0, 0.001), pane(12, 2, false, 0.0, 0.002)];
    p[0].earliest_h = earliest;
    (a, p)
}

#[test]
fn sched_drive_an_exemption_that_ends_between_events_is_seen_at_the_same_tick() {
    let mut flipped = 0;
    for r in [0.015, 0.02, 0.03, 0.04] {
        for earliest in [0.5, 1.0, 1.5, 2.0, 2.5, 3.0] {
            let (a, p) = fleet(r, earliest);
            let (a2, p2) = moved(&a, &p, 3.0);
            let frames = [frame(T0, &a, &p), frame(T0 + 3 * 3600, &a2, &p2)];
            let (e, s) = (every(&frames, 2), sparse(&frames, 2));
            let mut ts: Vec<&i64> = e.watched.keys().collect();
            ts.sort();
            let ex: Vec<bool> = ts.iter().filter_map(|t| e.watched[*t].first().map(|w| w.w.exempt)).collect();
            let flips = ex.windows(2).filter(|w| w[0] != w[1]).count();
            let first = first_said_difference(&e, &s);
            println!("r {r} earliest {earliest}: {} watched passes, exemption flips {flips}, sparse {} passes, said differ at {first:?}, watch differs {:?}", ex.len(), s.watched.len(), watch_differs(&e, &s));
            assert!(first.is_none() && watch_differs(&e, &s) == [0, 0, 0, 0] && s.unheld == e.unheld, "r {r} earliest {earliest}");
            flipped += usize::from(flips > 0);
        }
    }
    assert!(flipped > 0, "no exemption ended between the events");
}

/// The planner after a full search at `T0` on `fleet(r, earliest)` that
/// moves pane 10 off account 1, and that switch.
fn planned(r: f64, earliest: f64) -> Option<(Planner, Vec<Account>, Vec<Pane>, crate::sched::level2::standing::Planned)> {
    let (a, p) = fleet(r, earliest);
    let mut pl = Planner::default();
    pl.pass(&Obs { now: T0, input: &input(&a, &p), refused: false, offers: 0, outside: &[], digest: Some(1), today: None });
    let s = pl.standing.switches.iter().copied().find(|s| s.sid == 10 && s.order == 0)?;
    Some((pl, a, p, s))
}

/// How a committed switch of pane 10 ended over passes a minute apart on
/// inputs only the clock moved, the pane left where it was: missed, and
/// how many windows opened on a re-time.
fn kept_until_ended(r: f64, earliest: f64) -> Option<(bool, usize)> {
    let (mut pl, a, p, _) = planned(r, earliest)?;
    let (mut t, mut arrived) = (T0, 0);
    while t < T0 + 12 * 3600 {
        t += 60;
        let before = *pl.standing.switches.iter().find(|x| x.sid == 10)?;
        let (a2, p2) = moved(&a, &p, (t - T0) as f64 / 3600.0);
        let ran = pl.pass(&Obs { now: t, input: &input(&a2, &p2), refused: false, offers: 0, outside: &[], digest: Some(1), today: None });
        if ran.done.as_ref().is_some_and(|d| d.ended.missed.contains(&10)) {
            assert!(before.dead_at <= t && before.dead_at > t - 60, "missed at {t}: {before:?}");
            return Some((true, arrived));
        }
        if ran.due.is_some() {
            continue;
        }
        let Some(after) = pl.standing.switches.iter().find(|x| x.sid == 10) else { return Some((false, arrived)) };
        assert_eq!((after.open_at, after.dead_at), (before.open_at, before.dead_at), "at {t}: a re-time moved the window");
        arrived += usize::from(before.open_at <= t && before.open_at > t - 60 && pl.standing.committed(t).any(|x| x.sid == 10));
    }
    Some((false, arrived))
}

/// Passed every minute on inputs only the clock moved, a re-time keeps
/// the window as the pass before left it (a full search, on a trigger's
/// moment, places it afresh): it opens where it was placed, and with the
/// pane left where it was the switch is missed at the first pass after
/// the deadline placed, which no re-time moves on.
#[test]
fn sched_drive_a_window_kept_over_clock_only_passes_arrives_and_its_deadline_stays() {
    let (mut missed, mut arrived) = (0, 0);
    for r in [0.02, 0.03, 0.04] {
        for earliest in [0.5, 1.5, 2.5] {
            let got = kept_until_ended(r, earliest);
            println!("r {r} earliest {earliest}: missed, windows opened on a re-time {got:?}");
            let (m, a) = got.unwrap_or_default();
            missed += usize::from(m);
            arrived += a;
        }
    }
    assert!(missed > 0 && arrived > 0, "missed {missed}, windows opened on a re-time {arrived}");
}

#[test]
fn sched_drive_a_held_deadline_stays_until_the_windows_are_placed_again() {
    let (mut pl, a, mut p, s) = planned(0.02, 1.5).expect("pane 10 moves");
    let until = s.dead_at + 1800;
    pl.standing.hold_until(10, s.to, until);
    let at = |pl: &mut Planner, p: &[Pane], t: i64| {
        let (a2, p2) = moved(&a, p, (t - T0) as f64 / 3600.0);
        pl.pass(&Obs { now: t, input: &input(&a2, &p2), refused: false, offers: 0, outside: &[], digest: Some(1), today: None });
        pl.standing.switches.iter().find(|x| x.sid == 10).map(|x| x.dead_at)
    };
    assert_eq!(at(&mut pl, &p, T0 + 60), Some(until), "a pass on inputs only the clock moved keeps it");
    // an input that does not move with the clock changes: the windows are placed afresh
    p[2].speed[1] *= 1.01;
    let placed = at(&mut pl, &p, T0 + 120);
    assert!(placed.is_some_and(|d| d < until), "{placed:?}");
}
