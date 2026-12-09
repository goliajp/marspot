//! The five-hour window in v5, on made-up fleets.

use super::super::super::tests::{acct, input, pane};
use super::super::super::v5::{j, layout, moves, place};
use super::super::{Spread, run};
use super::*;
use crate::quota::RHO0;

const SP: Spread = Spread { lo: [0.3, 0.6], hi: [1.5, 1.5], resets: [0.0; 2], fives: Fives::NONE };

fn five(id: u8, left: f64, renews_h: f64, only: bool) -> Five {
    Five { id, left, renews_h, full: FIVE_FULL, only }
}

#[test]
fn sched_v5_5h_windows_run_from_the_renewal_every_five_hours() {
    let e = epochs(&five(1, 0.1, 2.0, false));
    let got: Vec<(f64, f64, f64)> = e.iter().map(|x| (x.from, x.to, x.cap)).collect();
    let f = FIVE_FULL;
    assert_eq!(got, vec![(0.0, 2.0, 0.1), (2.0, 7.0, f), (7.0, 12.0, f), (12.0, 17.0, f), (17.0, 22.0, f), (22.0, 24.0, f)]);
    // renewed already: a full window from now
    assert_eq!(epochs(&five(1, 0.0, -1.0, false))[0].cap, f);
}

#[test]
fn sched_v5_5h_other_work_is_served_window_by_window() {
    // a whole week, the window spent for the first hour and 0.05 a window
    // after: 0.02 an hour of other work for a day is served 0.05 in each of
    // the four whole windows and 0.05 of the last three hours' 0.06
    let a = [acct(1, 1.0, 0.5, 200.0)];
    let fives = Fives::of(vec![Five { full: 0.05, ..five(1, 0.0, 1.0, false) }]);
    let o = run(&a, 0.5, &[], [0.0, 0.02], [0.0; 2], &fives);
    assert!((o.served - 0.25).abs() < 1e-9, "{o:?}");
    // with no window the week serves the whole day
    let o = run(&a, 0.5, &[], [0.0, 0.02], [0.0; 2], &Fives::NONE);
    assert!((o.served - 0.48).abs() < 1e-9, "{o:?}");
}

#[test]
fn sched_v5_5h_a_pinned_pane_waits_for_the_window_and_is_not_refused() {
    // Fable work on an account whose window is spent for two hours: not
    // refused, two hours of its work undone, the rest served there
    let a = [acct(1, 0.8, 0.4, 100.0)];
    let fives = Fives::of(vec![five(1, 0.0, 2.0, true)]);
    let mut closed = a.clone();
    closed[0].q.open = false;
    let o = run(&closed, 0.5, &[(1, [0.01, 0.0])], [0.0; 2], [0.0; 2], &fives);
    assert!(o.refused.is_empty(), "{o:?}");
    assert!((o.demand - o.served - 0.02).abs() < 1e-9, "{o:?}");
    // closed with no window read: no room the whole day, refused at once
    let o = run(&closed, 0.5, &[(1, [0.01, 0.0])], [0.0; 2], [0.0; 2], &Fives::NONE);
    assert_eq!(o.refused, vec![(0, 0.0)]);
}

/// A spent account, and two alike but for the minutes between their
/// renewals; 3 renews first.
fn fleet() -> [crate::sched::level2::Account; 3] {
    [acct(1, 0.0, 0.0, 10.0), acct(2, 0.8, 0.4, 100.0), acct(3, 0.8, 0.4, 99.9)]
}

#[test]
fn sched_v5_5h_a_full_window_takes_no_pane_until_it_renews() {
    let p = [pane(1, 1, false, 0.0, RHO0)];
    let newcomer = pane(900, 0, true, RHO0, 0.0);
    let a = fleet();
    assert_eq!(moves(&input(&a, &p), &SP, &[], |_| true, |_, _| true)[0].to, 3);
    // 3 has its week and its Fable window but its five hours are spent
    let mut shut = fleet();
    shut[2].q.open = false;
    let sp = SP.with_fives(Fives::of(vec![five(3, 0.0, 2.0, true)]));
    let m = moves(&input(&shut, &p), &sp, &[], |_| true, |_, _| true);
    assert_eq!(m.iter().map(|m| m.to).collect::<Vec<_>>(), vec![2], "{m:?}");
    let x = place(&input(&shut, &p), &sp, &[], &newcomer, |_| true).unwrap();
    assert_eq!(shut[x.j].q.id, 2);
    // renewed: a whole window, open again, first again
    let sp = SP.with_fives(Fives::of(vec![five(3, FIVE_FULL, 5.0, false)]));
    assert_eq!(moves(&input(&a, &p), &sp, &[], |_| true, |_, _| true)[0].to, 3);
    let x = place(&input(&a, &p), &sp, &[], &newcomer, |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 3);
}

#[test]
fn sched_v5_5h_a_pane_its_window_shut_out_waits_when_the_renewal_is_near() {
    // the pane is on 3, its five hours spent: far from the renewal its
    // undone work is worth a switch, a few minutes from it it is not
    let mut a = fleet();
    a[2].q.open = false;
    let p = [pane(1, 3, false, 0.0, RHO0)];
    let at = |h: f64| SP.with_fives(Fives::of(vec![five(3, 0.0, h, true)]));
    let far = moves(&input(&a, &p), &at(3.0), &[], |_| true, |_, _| true);
    assert!(far.first().is_some_and(|m| m.to == 2 && m.worth()), "{far:?}");
    let near = moves(&input(&a, &p), &at(0.05), &[], |_| true, |_, _| true);
    assert!(near.iter().all(|m| !m.worth()), "{near:?}");
    // the closed form the refusal path uses agrees
    let s = switch(p[0].rewrite, RHO0);
    assert!(!waits(RHO0, 3.0, s) && waits(RHO0, 0.05, s));
}

#[test]
fn sched_v5_5h_an_account_with_no_window_is_planned_as_before() {
    // windows read for accounts the fleet does not hold change nothing
    let a = fleet();
    let p = [pane(1, 1, false, 0.0, RHO0), pane(2, 2, true, RHO0, 0.0)];
    let i = input(&a, &p);
    let other = SP.with_fives(Fives::of(vec![five(9, 0.0, 1.0, true)]));
    assert_eq!(j(&i, &SP, &layout(&i), &[]), j(&i, &other, &layout(&i), &[]));
}

#[test]
fn sched_v5_5h_every_account_s_window_is_held_whatever_its_number() {
    let list: Vec<Five> = (0..=u8::MAX).map(|id| five(id, 0.1, 1.0, false)).collect();
    let f = Fives::of(list.clone());
    assert_eq!((f.get(9).is_some(), f.get(10).is_some(), f.get(u8::MAX).is_some(), f.dropped()), (true, true, true, 0));
    // read twice, the second is counted past the cap, not lost silently
    let twice: Vec<Five> = list.iter().chain(&list[..2]).copied().collect();
    assert_eq!(Fives::of(twice).dropped(), 2);
}

/// Two accounts alike, their weeks lapsing at the same hour, one of them
/// rationed by a five-hour window (P11's shape): a pane leaving a spent
/// account and a newcomer both go to the rationed one, which loses a
/// window's fill every hour nobody uses it.
#[test]
fn sched_v5_5h_a_rationed_stock_goes_first_among_equals() {
    let a = [acct(1, 0.0, 0.0, 10.0), acct(2, 0.8, 0.4, 100.0), acct(3, 0.8, 0.4, 100.0)];
    let p = [pane(1, 1, false, 0.0, RHO0)];
    let newcomer = pane(900, 0, false, 0.0, RHO0);
    assert_eq!(moves(&input(&a, &p), &SP, &[], |_| true, |_, _| true)[0].to, 2, "no window: the lower id");
    let sp = SP.with_fives(Fives::of(vec![five(3, FIVE_FULL, 5.0, false)]));
    let m = moves(&input(&a, &p), &sp, &[], |_| true, |_, _| true);
    assert_eq!(m[0].to, 3, "{m:?}");
    let x = place(&input(&a, &p), &sp, &[], &newcomer, |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 3, "{x:?}");
}
