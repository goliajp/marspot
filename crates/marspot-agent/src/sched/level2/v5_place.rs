//! Where a newcomer goes under v5, and the room's prices that order
//! accounts its `J` cannot tell apart.

use super::super::v5_run;
use super::super::{Account, Input, Pane, TIE};
use super::{Spread, j, layout, scenarios, takes};
use crate::quota::{EPS, Quant};

/// The room taken away to read a price, weeks (a hundredth of a point).
const DELTA: f64 = 1e-4;

/// What the layout serves, weighted over the scenarios, on `accounts`.
fn served(input: &Input, sp: &Spread, accounts: &[Account], extra: &[Pane]) -> f64 {
    let all: Vec<&Pane> = input.panes.iter().chain(extra).collect();
    scenarios()
        .map(|(b, w)| {
            let m = sp.at(b);
            let panes: Vec<(u8, [f64; 2])> = all.iter().map(|p| (p.on, v5_run::rates(p, m))).collect();
            w * v5_run::run(accounts, input.window_full, &panes, [input.young[0] * m[0], input.young[1] * m[1]], sp.resets, &sp.fives).served
        })
        .sum()
}

/// Per account, by input order, what a point of its room now costs the
/// served demand, `[Fable work, other work]`, weighted over the
/// scenarios: room the layout leaves unused costs nothing, room every
/// scenario uses up costs a point a point.  A closed account's room
/// reads free; the callers keep work off it by `takes`.
pub fn prices(input: &Input, sp: &Spread, extra: &[Pane]) -> Vec<[f64; 2]> {
    let base = served(input, sp, input.accounts, extra);
    let mut acc = input.accounts.to_vec();
    (0..acc.len())
        .map(|k| {
            let q: Quant = acc[k].q.clone();
            let mut out = [0.0; 2];
            for (c, room) in [(0, q.phi()), (1, q.r.max(0.0))] {
                let d = DELTA.min(0.5 * room);
                if !q.open || d <= EPS {
                    continue;
                }
                acc[k].q.r = q.r - d;
                if c == 0 {
                    acc[k].q.f = q.f - d;
                }
                let less = served(input, sp, &acc, extra);
                acc[k].q = q.clone();
                // the flow's float noise, so equal prices compare equal
                out[c] = (((base - less) / d).clamp(0.0, 1.0) * 1e3).round() / 1e3;
            }
            out
        })
        .collect()
}

/// A newcomer's account (by input order), how much it raises `J`, and
/// the price of its class there, worked out only when the rises tie.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub j: usize,
    pub rise: f64,
    pub price: Option<f64>,
}

/// The account `newcomer` raises `J` least on, among those `open`
/// admits that take its class; ties as the module says.
pub fn place(input: &Input, sp: &Spread, extra: &[Pane], newcomer: &Pane, open: impl Fn(usize) -> bool) -> Option<Placed> {
    let on = layout(input);
    let mut with: Vec<Pane> = extra.to_vec();
    with.push(newcomer.clone());
    let base = j(input, sp, &on, extra).total;
    let c = if newcomer.restricted { 0 } else { 1 };
    let mut cands: Vec<Placed> = (0..input.accounts.len())
        .filter(|&k| open(k) && takes(input, k, newcomer.restricted))
        .map(|k| {
            with.last_mut().expect("pushed").on = input.accounts[k].q.id;
            Placed { j: k, rise: j(input, sp, &on, &with).total - base, price: None }
        })
        .collect();
    let least = cands.iter().map(|p| p.rise).fold(f64::INFINITY, f64::min);
    cands.retain(|p| p.rise <= least + TIE);
    if cands.len() > 1 {
        let pr = prices(input, sp, extra);
        cands.iter_mut().for_each(|p| p.price = Some(pr[p.j][c]));
    }
    let q = |k: usize| &input.accounts[k].q;
    let lapse = |k: usize| super::spare(input, sp, k, c == 0, if c == 0 && q(k).tf > 0.0 { q(k).tf.min(q(k).t) } else { q(k).t });
    cands.into_iter().min_by(|a, b| {
        let (x, y) = (q(a.j).n(), q(b.j).n());
        let only = if c == 1 { y.total_cmp(&x) } else { x.total_cmp(&y) };
        a.price.unwrap_or(0.0).total_cmp(&b.price.unwrap_or(0.0)).then(lapse(a.j).total_cmp(&lapse(b.j))).then(only).then(a.j.cmp(&b.j))
    })
}
