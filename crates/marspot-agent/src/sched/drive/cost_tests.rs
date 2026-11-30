//! What one re-time pass costs as the shell's two-second scan runs it,
//! at the fleet of today and at the pane cap: printed, not gated (the
//! runner's load moves it).

use std::time::Instant;

use super::{Obs, Planner};
use crate::sched::level2::tests::{acct, input, pane};
use crate::sched::level2::{Account, Pane};

/// A fleet of `accounts` accounts and `panes` panes, some of them on
/// accounts that empty inside the day.
fn fleet(accounts: usize, panes: usize) -> (Vec<Account>, Vec<Pane>) {
    let a: Vec<Account> = (0..accounts).map(|j| acct(j as u8 + 1, 0.04 + 0.16 * j as f64, 0.03 * j as f64, 30.0 + 23.0 * j as f64)).collect();
    let p = (0..panes).map(|k| pane(100 + k as u64, (k % accounts) as u8 + 1, k % 3 == 0, if k % 3 == 0 { 0.003 } else { 0.0 }, 12.0 / panes as f64 * (0.002 + 0.0007 * (k % 5) as f64))).collect();
    (a, p)
}

/// Mean seconds of a re-time pass over `n` passes two seconds apart,
/// after the first pass's search; how many of them searched, and the
/// standing plan's switches after them.
fn per_pass(accounts: usize, panes: usize, n: usize, predict: bool) -> (f64, usize, usize) {
    let (a, mut p) = fleet(accounts, panes);
    let mut planner = Planner::default();
    planner.predict = predict;
    let t0 = 1_800_000_000;
    let at = |pl: &mut Planner, p: &[Pane], now: i64| pl.pass(&Obs { now, input: &input(&a, p), refused: false, offers: 0, outside: &[], digest: Some(1), today: None }).due.is_some();
    at(&mut planner, &p, t0);
    let mut searched = 0;
    let start = Instant::now();
    for k in 1..=n {
        for x in &mut p {
            x.earliest_h = (x.earliest_h - 2.0 / 3600.0).max(0.0);
        }
        searched += usize::from(at(&mut planner, &p, t0 + 2 * k as i64));
    }
    (start.elapsed().as_secs_f64() / n as f64, searched, planner.standing.switches.len())
}

#[test]
fn sched_drive_pass_cost_at_today_and_at_the_pane_cap() {
    for (accounts, panes, n) in [(6, 12, 40), (6, 64, 10)] {
        for predict in [false, true] {
            let (s, searched, switches) = per_pass(accounts, panes, n, predict);
            println!("pass cost {accounts} accounts {panes} panes predict={predict}: {:.3} ms a pass over {n} ({searched} searched, {switches} standing switches)", s * 1e3);
        }
    }
}

