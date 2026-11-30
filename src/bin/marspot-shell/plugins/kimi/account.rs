//! Kimi's accounts in the account model, from the kimi feed: the five
//! hours, the week and the month over the whole account, and the
//! wallet's balance.  No real account's wallet has been seen yet, so
//! what it counts, when kimi takes from it and whether it ends are not
//! known, and neither are stored resets.

use marspot_agent::types::account::{Account, Expiry, ExpirySource, Scope, Span, Spend, Unit, Wallet, Window};

use super::extra::{Extras, Reading};

pub(in crate::plugins::kimi) const AGENT: &str = "kimi";

fn window(span: Span, r: Option<Reading>, at: i64, now: i64) -> Option<Window> {
    let (used, renews) = r?;
    let renewed = renews.is_some_and(|t| t > 0 && t <= now);
    Some(Window {
        span,
        scope: Scope::All,
        used: Some(if renewed { 0.0 } else { used }),
        renews_at: renews.filter(|t| *t > now),
        observed_at: at,
        inside: None,
    })
}

/// Every account of `extras`, a feed written at `feed_at`, by number.
pub(in crate::plugins::kimi) fn accounts(extras: &Extras, feed_at: i64, now: i64) -> Vec<Account> {
    let mut out: Vec<Account> = extras
        .iter()
        .map(|(&profile, e)| {
            let windows = [(Span::FiveHour, e.five_hour), (Span::Week, e.week), (Span::Month, e.month)].into_iter().filter_map(|(s, r)| window(s, r, feed_at, now)).collect();
            let wallet = e.wallet_left.map(|left| Wallet {
                enabled: None,
                unlimited: None,
                balance: Some(left),
                unit: Unit::Unknown,
                spend: Spend::Unknown,
                lots: Expiry::Unknown,
                expiry_source: ExpirySource::None,
                cap: None,
                per_point: None,
                observed_at: feed_at,
            });
            Account { agent: AGENT, profile, billing_group: None, windows, grants: None, wallet, refusing: Some(e.rejected) }
        })
        .collect();
    marspot_sort::by_key(&mut out, |a| a.profile);
    out
}

#[cfg(test)]
mod tests {
    use super::super::extra::parse;
    use super::*;

    /// A kimi feed as marspot writes it from the usage endpoint's reply
    /// (the recorded reply in `fixtures/usages-month-spent.json`: month
    /// spent, half the booster wallet left), beside an account with no
    /// wallet and one whose wallet is empty.
    const FEED: &str = r#"{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[
      {"name":"Kimi 2","status":"allowed","utilization_5h":0.12,"reset_5h":1794297600,"utilization_7d":0.4,"reset_7d":1794614400,"utilization_month":1,"reset_month":1796083200,"credits":{"balance":2500000}},
      {"name":"Kimi","status":"rejected","utilization_5h":1,"reset_5h":1794200000,"utilization_7d":0.25,"reset_7d":null,"credits":null},
      {"name":"Kimi 3","status":"allowed","utilization_7d":0.1,"reset_7d":1794614400,"credits":{"balance":0}}]}"#;
    const AT: i64 = 1_794_290_114;
    const NOW: i64 = AT + 60;

    fn w(span: Span, used: f64, renews_at: Option<i64>) -> Window {
        Window { span, scope: Scope::All, used: Some(used), renews_at, observed_at: AT, inside: None }
    }

    fn wallet(left: f64) -> Wallet {
        Wallet { enabled: None, unlimited: None, balance: Some(left), unit: Unit::Unknown, spend: Spend::Unknown, lots: Expiry::Unknown, expiry_source: ExpirySource::None, cap: None, per_point: None, observed_at: AT }
    }

    #[test]
    fn each_account_reads_field_by_field() {
        let got = accounts(&parse(FEED), AT, NOW);
        // (profile, windows, wallet, refusing)
        let table: [(u8, Vec<Window>, Option<Wallet>, bool); 3] = [
            // the five hours renewed before now: nothing used, renewal unknown
            (0, vec![w(Span::FiveHour, 0.0, None), w(Span::Week, 0.25, None)], None, true),
            (2, vec![w(Span::FiveHour, 0.12, Some(1_794_297_600)), w(Span::Week, 0.4, Some(1_794_614_400)), w(Span::Month, 1.0, Some(1_796_083_200))], Some(wallet(2_500_000.0)), false),
            (3, vec![w(Span::Week, 0.1, Some(1_794_614_400))], Some(wallet(0.0)), false),
        ];
        assert_eq!(got.len(), table.len());
        for ((p, windows, wallet, refusing), a) in table.into_iter().zip(&got) {
            assert_eq!((a.agent, a.profile, &a.billing_group, &a.grants), ("kimi", p, &None, &None), "P{p}");
            assert_eq!(a.windows, windows, "P{p}");
            assert_eq!(a.wallet, wallet, "P{p}");
            assert_eq!(a.refusing, Some(refusing), "P{p}");
        }
    }
}
