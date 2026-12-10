//! The run's rules for a pane that cannot go on where it is: on an
//! account whose five-hour window is spent it waits for the renewal; one
//! refused goes where the live rule puts a pane that has to move.

use super::tests::KAPPA;
use super::{Account, Input, Limits, Pane, Sched, evaluate};
use crate::quota::{FIVE_FULL, FiveHour, Quant};

/// Points to weeks.
pub(super) fn w(points: f64) -> f64 {
    points / 100.0
}

pub(super) fn account(id: u8, used: f64, fable_used: f64, t: f64, spare: f64) -> Account {
    let open = used < 1.0;
    let q = Quant { id, r: 1.0 - used, f: KAPPA * (1.0 - fable_used), t, tf: t, open, stale: false, five: None };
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
/// renewal: no refusal, its work meanwhile not done.
#[test]
fn sched_level2_a_spent_five_hour_window_makes_its_pane_wait() {
    let mut a = vec![account(1, 0.5, 0.0, 100.0, 0.5)];
    a[0].q.five = Some(FiveHour { left: 0.0, renews_h: 1.0, full: FIVE_FULL });
    let p = vec![pane(1, 1, 0.5, 0.5)];
    let t = evaluate(&input(&a, &p), &[Sched::STAY]).totals;
    let rate = p[0].speed[0] + p[0].speed[1];
    assert_eq!(t.refusals, 0, "{t:?}");
    assert!(t.unserved >= rate - 1e-9, "it waits the first hour at least: {t:?}");
    let mut none = a.clone();
    none[0].q.five = None;
    assert_eq!(evaluate(&input(&none, &p), &[Sched::STAY]).totals.unserved, 0.0);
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
