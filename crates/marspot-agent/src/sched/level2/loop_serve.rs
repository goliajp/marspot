//! A step of the closed loop's fleet: the renewals due, then each pane
//! taking its use from its account.

use super::loop_gauge::Gauge;
use super::loop_price::{self, Pricing};
use super::loop_world::{P, SHARE, STEP, WEEK, Week};
use super::tests::KAPPA;
use crate::quota::{Class, Quant};

/// Accounts whose renewal is due renew; the old measure counts a lapse
/// when demand went unmet in the week before it.  Renewals from `from`
/// on are counted, the week left at each at `price`, level 1's price of
/// a point on each account (`loop_plan::lapse_prices`): the part the
/// Fable window could have used at the price of a point every class
/// uses, the rest at the plain class's.
pub(super) fn renewals(acc: &mut [(Quant, i64)], now: i64, (last_unmet, from): (Option<i64>, i64), price: &[[f64; 2]], gauge: &mut Gauge, w: &mut Week) {
    for (j, (q, renew)) in acc.iter_mut().enumerate() {
        q.t = (*renew - now) as f64 / 3600.0;
        q.tf = q.t;
        if now >= *renew {
            let unmet_week = last_unmet.is_some_and(|t| t > now - WEEK);
            if unmet_week {
                w.money += q.r.max(0.0);
                w.lapsed += q.r.max(0.0);
            }
            w.fable_lapsed += q.f.max(0.0).min(q.r.max(0.0));
            if now >= from {
                let (r, phi) = (q.r.max(0.0), q.f.min(q.r).max(0.0));
                w.lapse_w += r;
                w.lapse_priced += phi * price[j][0] + (r - phi) * price[j][1];
            }
            gauge.renew(j, q, now >= from);
            q.r = 1.0;
            q.f = KAPPA;
            *renew += WEEK;
        }
    }
}

/// Each pane takes its step's use from its account: `demand` is the
/// fleet's, `[restricted, plain]`, split by the panes' shares.  Returns
/// whether a pane was newly refused and the use left short.
pub(super) fn serve(acc: &mut [(Quant, i64)], panes: &mut [P], demand: [f64; 2], now: i64, pricing: Pricing, w: &mut Week) -> (bool, [f64; 2]) {
    let mut refused = false;
    let mut short_all = [0.0; 2];
    let restricted_share: f64 = panes.iter().enumerate().filter(|(_, p)| p.restricted).map(|(k, _)| SHARE[k]).fold(0.0, |s, x| s + x);
    for (k, p) in panes.iter_mut().enumerate() {
        let class = if p.restricted { 0 } else { 1 };
        // the restricted use is the restricted panes', by their shares
        let a = if p.restricted { demand[0] * SHARE[k] / restricted_share } else { 0.0 };
        let b = if p.fable_only { 0.0 } else { demand[1] * SHARE[k] };
        let (a, b) = (a * STEP as f64 / 3600.0, b * STEP as f64 / 3600.0);
        let (q, _) = acc.iter_mut().find(|x| x.0.id == p.on).expect("its account");
        let served_a = a.min(q.f.max(0.0)).min(q.r.max(0.0));
        q.r -= served_a;
        q.f -= served_a;
        let served_b = b.min(q.r.max(0.0));
        q.r -= served_b;
        super::loop_wrong::used(now, k, p.on, served_a, served_b);
        p.used.add(now, Class::Restricted, served_a);
        p.used.add(now, Class::Plain, served_b);
        p.ctx = loop_price::grown(p.ctx, served_a + served_b, pricing);
        w.steps += 1;
        w.long_steps += usize::from(p.ctx >= loop_price::LONG);
        let short_a = if class == 0 { a - served_a } else { 0.0 };
        let short = short_a + b - served_b;
        if short > 1e-12 {
            w.unmet += short;
            short_all[0] += short_a.max(0.0);
            short_all[1] += (b - served_b).max(0.0);
            if p.attended {
                w.unmet_att += short;
            }
            if !p.stalled {
                super::loop_diag::refused(now, k, p.on);
                super::loop_wrong::out(now, k, q.r > 1e-12);
                p.stalled = true;
                w.refusals += 1;
                w.refusals_r += usize::from(p.restricted);
                refused = true;
            }
        } else {
            p.stalled = false;
        }
    }
    (refused, short_all)
}
