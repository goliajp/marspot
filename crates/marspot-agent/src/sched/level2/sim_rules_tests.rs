//! The run's rules for a pane that cannot go on where it is: on an
//! account whose five-hour window is spent it waits for the renewal; one
//! refused goes where the live rule puts a pane that has to move.

use super::ctx::Ctx;
use super::shadow::{Prices, Span};
use super::sim::Sim;
use super::tests::KAPPA;
use super::{Account, Grid, H2, Input, Limits, Pane, Sched, evaluate};
use crate::quota::{FiveHour, Quant};

/// Points to weeks.
pub(super) fn w(points: f64) -> f64 {
    points / 100.0
}

pub(super) fn account(id: u8, used: f64, fable_used: f64, t: f64, spare: f64) -> Account {
    let open = used < 1.0;
    let q = Quant { id, r: 1.0 - used, f: KAPPA * (1.0 - fable_used), t, tf: t, open, stale: false, window_unread: false, five: None };
    Account { q, spare, price: if open { [1.0, 1.0] } else { [0.0, 0.0] }, renewed: false }
}

/// A pane at `[Fable, other]` points an hour.  What a switch costs it
/// is the re-read of its conversation on the new account (`rewrite`);
/// the work a notice throws away is taken as that re-read too, nothing
/// for background work that outlives the switch.
pub(super) fn pane(sid: u64, on: u8, a: f64, b: f64) -> Pane {
    let speed = [w(a), w(b)];
    Pane {
        sid,
        on,
        restricted: a > 0.0,
        speed,
        high: [speed[0] * 2.59, speed[1] * 2.28],
        low: [0.0, 0.0],
        mean: speed,
        rewrite: w(0.35),
        lost_work: w(0.35),
        clean_per_h: 0.14,
        long_background: true,
        earliest_h: 0.0,
        left: None,
        barred: Default::default(),
        switches_left: 14,
        disturb_left: 4,
        attended: false,
    }
}

pub(super) fn input<'a>(accounts: &'a [Account], panes: &'a [Pane]) -> Input<'a> {
    let l = Limits::BALANCED;
    Input { accounts, panes, young: [0.0; 2], window_full: KAPPA, pi: 1.0, fleet_left: l.fleet_per_day, notices_left: l.notices_per_hour, stale_feed: false, limits: l }
}

/// A pane on an account whose five-hour window is spent waits for the
/// renewal: no refusal, its work meanwhile not done.  Here the window
/// renews in an hour and a full one holds two hours of the pane, so over
/// the day it waits the first hour, then three of every five, then the
/// last hour: fourteen hours waited, ten served, and only the use served
/// is priced.
#[test]
fn sched_level2_a_spent_five_hour_window_makes_its_pane_wait() {
    let mut a = vec![account(1, 0.5, 0.0, 100.0, 0.5)];
    let p = vec![pane(1, 1, 0.5, 0.5)];
    let rate = p[0].speed[0] + p[0].speed[1];
    a[0].q.five = Some(FiveHour { left: 0.0, renews_h: 1.0, full: 2.0 * rate });
    let t = evaluate(&input(&a, &p), &[Sched::STAY]).totals;
    assert_eq!(t.refusals, 0, "{t:?}");
    assert!((t.unserved - 14.0 * rate).abs() < 1e-9, "{t:?}");
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let prices = Prices { spans: vec![vec![Span { from: 0.0, to: H2, fable: 1.0, plain: 1.0, room: [1.0; 3] }]], served: 0.0 };
    let mut c = Ctx::new(&i, &g);
    c.prices = Some(&prices);
    let mut s = Sim::new(&c);
    s.run(&c, &[Sched::STAY], 0);
    assert!((s.j.class_cost - 10.0 * rate).abs() < 1e-9, "{:?}", s.j);
    let mut none = a.clone();
    none[0].q.five = None;
    assert_eq!(evaluate(&input(&none, &p), &[Sched::STAY]).totals.unserved, 0.0);
}

/// Week left past the horizon lapses at a renewal soon after it, but an
/// account is used no faster there than its five-hour window refills:
/// a pane at five points an hour on a window of five points lapses what
/// one point an hour leaves of the week by the renewal at 48 hours.
#[test]
fn sched_level2_week_lapsing_after_the_horizon_is_used_no_faster_than_the_five_hour_window() {
    let mut a = vec![account(1, 0.0, 0.0, 48.0, 1.0)];
    a[0].q.five = Some(FiveHour { left: w(5.0), renews_h: 5.0, full: w(5.0) });
    let p = vec![pane(1, 1, 0.0, 5.0)];
    let t = evaluate(&input(&a, &p), &[Sched::STAY]).totals;
    // five windows of five points used in the day, one point an hour after
    let left = 1.0 - 5.0 * w(5.0);
    assert!((t.lapse_after - (left - w(1.0) * (48.0 - H2))).abs() < 1e-9, "{t:?}");
}

/// A refused pane goes, as the live rule places it, first where it
/// lasts six hours or the account renews before it empties: here to the
/// account renewing in two hours rather than the one that lasts five,
/// which would refuse it again.
#[test]
fn sched_level2_a_refused_pane_goes_first_where_it_lasts_six_hours() {
    let p = vec![pane(1, 1, 0.0, 1.0)];
    let rate = p[0].speed[1];
    let a = vec![account(1, 1.0 - rate, 0.0, 100.0, 1.0), account(2, 1.0 - 3.0 * rate, 0.0, 2.0, 1.0), account(3, 1.0 - 5.0 * rate, 0.0, 100.0, 1.0)];
    let pl = evaluate(&input(&a, &p), &[Sched::STAY]);
    assert_eq!(pl.totals.refusals, 1, "{:?}", pl.refusals);
}

/// Not to an account at its last percent while another takes it, though
/// that one lasts longer: the pane is refused again on the other within
/// hours, not after ten.
#[test]
fn sched_level2_a_refused_pane_does_not_go_to_an_account_at_its_last_percent() {
    let mut p = vec![pane(1, 1, 0.0, 0.1), pane(2, 3, 0.0, 1.0)];
    p[1].switches_left = 0;
    let rate = p[0].speed[1];
    let a = vec![account(1, 1.0 - rate, 0.0, 100.0, 1.0), account(2, 0.99, 0.0, 100.0, 1.0), account(3, 0.97, 0.0, 100.0, 1.0)];
    let pl = evaluate(&input(&a, &p), &[Sched::STAY, Sched::STAY]);
    let again: Vec<f64> = pl.refusals.iter().filter(|r| r.0 == 1).map(|r| r.1).collect();
    assert!(again.len() >= 2 && again[1] < 5.0, "{:?}", pl.refusals);
}

/// A restricted pane counts the renewal of the window it uses, as the
/// live rule does: refused at one hour, it goes to the account whose
/// window empties an hour after its renewal rather than the one lasting
/// five hours on a window that renews in four days, which would refuse
/// it again.
#[test]
fn sched_level2_a_refused_restricted_pane_counts_its_window_renewing() {
    let p = vec![pane(1, 1, 1.0, 0.0)];
    let rate = p[0].speed[0];
    let fable_used = |hours: f64| 1.0 - hours * rate / KAPPA;
    let mut a = vec![account(1, 1.0 - rate, 0.0, 100.0, 1.0), account(2, 0.0, fable_used(2.0), 100.0, 1.0), account(3, 0.0, fable_used(5.0), 100.0, 1.0)];
    a[1].q.tf = 2.0;
    let pl = evaluate(&input(&a, &p), &[Sched::STAY]);
    assert!(pl.refusals.len() == 1 && (pl.refusals[0].1 - 1.0).abs() < 1e-9, "{:?}", pl.refusals);
}

/// Once an account's restricted window has renewed inside the run, a
/// restricted pane refused onto it waits only for the week: refused at
/// five hours, the pane goes to account 2 (window renewed at two, week
/// at eight, four hours left on it: renews in 8 - 5 = 3 <= 4, not short)
/// rather than account 3 (five hours, week in four days, short), and
/// is refused once.  Counting the window's renewal again (2 - 5 <= 0)
/// would make account 2 short too, send the pane to account 3 for its
/// longer five hours, and refuse it there again at ten.
#[test]
fn sched_level2_a_refused_restricted_pane_counts_the_week_once_its_window_renewed() {
    let p = vec![pane(1, 1, 1.0, 0.0)];
    let rate = p[0].speed[0];
    let mut a = vec![account(1, 1.0 - 5.0 * rate, 0.0, 100.0, 1.0), account(2, 1.0 - 4.0 * rate, 0.0, 8.0, 1.0), account(3, 1.0 - 5.0 * rate, 0.0, 100.0, 1.0)];
    a[1].q.tf = 2.0;
    let pl = evaluate(&input(&a, &p), &[Sched::STAY]);
    assert_eq!(pl.totals.refusals, 1, "{:?}", pl.refusals);
}

/// A window read as renewing past five hours renews within five: spent,
/// with `renews_h` 8 and a full window holding two hours of the pane,
/// the pane waits 0-5, serves 5-7, then waits three of every five
/// (7-10, 12-15, 17-20) and the last two (22-24): sixteen hours, not
/// the seventeen that waiting until eight would give.
#[test]
fn sched_level2_a_spent_five_hour_window_renews_within_five_hours() {
    let mut a = vec![account(1, 0.5, 0.0, 100.0, 0.5)];
    let p = vec![pane(1, 1, 0.5, 0.5)];
    let rate = p[0].speed[0] + p[0].speed[1];
    a[0].q.five = Some(FiveHour { left: 0.0, renews_h: 8.0, full: 2.0 * rate });
    let t = evaluate(&input(&a, &p), &[Sched::STAY]).totals;
    assert_eq!(t.refusals, 0, "{t:?}");
    assert!((t.unserved - 16.0 * rate).abs() < 1e-9, "{t:?}");
}
