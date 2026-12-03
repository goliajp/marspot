//! The run's pricing: each unit of short demand charged once, refusals
//! with the fixed disturbance, the stall not counted as a wait.

use super::acct::{Credited, KAPPA, Left};
use super::price::Price;
use super::script::{PaneScript, Quota, Script, Turn, WindowInit};
use super::*;
use crate::sched::level2::objective::Params;

/// One account, one week: Fable demand short 0.3 while the account held
/// both week and window, which then lapse at the renewal.  Both lapses
/// could take the same shortfall; it is charged once.
#[test]
fn sched_sim_a_fable_shortfall_is_charged_once_against_both_lapses() {
    let mut p = Price::new(Params::STEADY, None, 1, 7 * 86_400);
    p.short(3600, 7200, [0.3, 0.0], 0.0);
    p.renew(0, 86_400, Left { w: 0.5, v: 0.4, ..Left::default() });
    p.finish();
    let t = p.weeks[0];
    assert!((t.lapse_w_charged + t.lapse_f_charged - 0.3).abs() < 1e-9, "{t:?}");
}

#[test]
fn sched_sim_credit_lots_pay_by_expiry_not_by_storage_order() {
    let mut c = Credited { id: 1, w: 0.0, renew: 0, lots: vec![(1000.0, 500), (100.0, 50)], chi: 209.0 };
    c.take(0.01, 10);
    assert_eq!(c.lots, vec![(891.0, 500)], "the lot ending first is spent first");
}

/// One windowed pane busy from the first second on an account that runs
/// out an hour in, the only account: refused, then waiting.
fn refused(attended: bool) -> Outcome {
    let end = 4 * 3600;
    let windowed = vec![WindowInit { id: 1, w: 0.01, v: KAPPA, renew: vec![30 * 86_400] }];
    let turns = vec![Turn { at: 1, until: end - 1, rate: [0.0, 0.01], attended, rest: false }];
    let panes = vec![PaneScript { sid: 1, quota: Quota::Window, on: 1, fable_main: false, born: 0, end, ctx: 100_000, ctx_per_week: 0.0, turns }];
    let s = Script { end, windowed, credited: Vec::new(), panes, resets: Vec::new(), resets_per_day: [0.0; 2], samples: Vec::new(), hours: vec![[0.0; 2]; 4], origin: 0, desks: Default::default(), states: Default::default(), helpers: Default::default() };
    let mut c = Config::new(&s, Kind::Today, "unit", 1);
    c.warmup = 0;
    run(&c)
}

#[test]
fn sched_sim_a_refusal_costs_its_disturbance_and_its_stall_is_no_wait() {
    let q = Params::STEADY;
    let (alone, with) = (refused(false), refused(true));
    assert_eq!((alone.sum.refusals, with.sum.refusals), (1, 1));
    assert!(alone.sum.refusal_cost >= q.tau_ref_h * 0.01 + q.kappa0 - 1e-12, "{:?}", alone.sum);
    assert!((with.sum.refusal_cost - alone.sum.refusal_cost - q.rho_att).abs() < 1e-9);
    // refused at 3601, stalled to 3601 + τ_ref, waiting to the turn's end
    let back = 3601 + (q.tau_ref_h * 3600.0) as i64;
    let waited = 0.01 * (4 * 3600 - 1 - back) as f64 / 3600.0;
    assert!((with.sum.unmet_att - waited).abs() < 1e-9, "{} vs {waited}", with.sum.unmet_att);
    assert_eq!(alone.sum.unmet_att, 0.0);
}
