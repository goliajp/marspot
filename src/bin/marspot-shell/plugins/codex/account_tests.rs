use super::*;
use marspot_agent::types::account::{Brings, Expiry, ExpirySource};
use marspot_agent::types::reset::WeekCut;
use marspot_agent::types::wallet::Lot;

/// A Codex feed, in the shape the feed is written.
const FEED: &str = include_str!("../usage/fixtures/codex-feed.json");
const FEED_AT: i64 = 1_795_719_338;
const NOW: i64 = FEED_AT + 60;

fn read_all(numbers: &[u8], body: &str, grants: &[(u8, Option<Vec<Grant>>)]) -> Vec<Account> {
    let usage = marspot::cc_usage::parse_codex(body).expect("the feed parses");
    let rows = usage.accounts.clone();
    let rooms = crate::plugins::usage::for_helpers::codex_accounts(numbers, Some(usage), NOW).rooms;
    let refused: Vec<(u8, bool)> = rooms.iter().map(|(n, r)| (*n, r.refused_for(None))).collect();
    accounts(&Read { numbers, rows: &rows, feed_at: FEED_AT, body: Some(body), refused: &refused, grants }, NOW)
}

fn week(used: f64, renews_at: i64) -> Window {
    Window { span: Span::Week, scope: Scope::All, used: Some(used), renews_at: Some(renews_at), observed_at: FEED_AT, inside: None }
}

fn feed_wallet() -> Wallet {
    Wallet {
        enabled: Some(true),
        unlimited: Some(false),
        balance: Some(60_000.0),
        unit: Unit::Credits,
        spend: Spend::Auto,
        lots: Expiry::Unknown,
        expiry_source: ExpirySource::None,
        cap: None,
        per_point: None,
        observed_at: FEED_AT,
    }
}

fn reset() -> Grant {
    Grant {
        kind: "codex_full".into(),
        brings: Brings { week: true, window: false, gives_back_week: false, week_cut: WeekCut::Nothing },
        moves_week: true,
        requires_limit: None,
        starts_at: None,
        ends_at: Some(1_796_070_363),
        left: Some(4),
    }
}

#[test]
fn each_account_reads_field_by_field() {
    let got = read_all(&[1, 2, 3], FEED, &[(1, Some(vec![reset()])), (2, Some(Vec::new()))]);
    // (profile, windows, grants, wallet, refusing)
    let table: [(u8, Vec<Window>, Option<Vec<Grant>>, Option<Wallet>, Option<bool>); 3] = [
        (1, vec![week(0.02, 1_796_309_547)], Some(vec![reset()]), Some(feed_wallet()), Some(false)),
        (2, vec![week(0.01, 1_796_051_701)], Some(Vec::new()), Some(feed_wallet()), Some(false)),
        // an account the feed does not cover: nothing read, nothing zero
        (3, Vec::new(), None, None, None),
    ];
    assert_eq!(got.len(), table.len());
    for ((p, windows, grants, wallet, refusing), a) in table.into_iter().zip(&got) {
        assert_eq!((a.agent, a.profile, &a.billing_group), ("codex", p, &None));
        assert_eq!(a.windows, windows, "P{p}");
        assert_eq!(a.grants, grants, "P{p}");
        assert_eq!(a.wallet, wallet, "P{p}");
        assert_eq!(a.refusing, refusing, "P{p}");
    }
}

#[test]
fn a_stored_reset_becomes_a_grant_by_what_it_restores() {
    use marspot::agent_resets::{AccountResets, Grant as Read, Resets};
    let read = Read { kind: "codex_full".into(), restores: vec!["seven_day".into()], moves_weekly_reset: true, left: Some(4), ends_at: Some(1_796_070_363), ..Read::default() };
    let all = vec![
        AccountResets { agent: AGENT.into(), profile: 1, name: "Codex 1".into(), resets: Resets { grants: vec![read.clone()], ..Resets::none(NOW, "app_server") } },
        AccountResets { agent: "claude".into(), profile: 2, name: "Claude 2".into(), resets: Resets { grants: vec![read], ..Resets::none(NOW, "app_server") } },
    ];
    assert_eq!(grants(&all, 1), Some(vec![reset()]));
    assert_eq!(grants(&all, 2), None, "another agent's resets are not codex's");
    let supply = reset().supply(Some(0.8), NOW).expect("brings back the week");
    assert_eq!((supply.week, supply.window, supply.left, supply.usable_below_left), (true, false, 4, Some(0.8)));
}

#[test]
fn no_balance_a_balance_of_nothing_and_paying_switched_off_stay_apart() {
    // marspot's own feed for the same accounts, as its usage pass writes
    // the balance the rollouts read: Codex 1 spent to nothing, Codex 2
    // with paying switched off and no balance read
    let own = FEED.replacen(r#""balance": 60000.0"#, r#""balance": 0.0, "unit": "credits", "lots": [{"amount": 62500, "expires_at": 1790726400, "bound": "latest", "seen_by": "rollout"}], "expiry_source": "inferred""#, 1);
    let own = {
        let (head, tail) = own.split_at(own.find("Codex 2").expect("two rows"));
        format!("{head}{}", tail.replacen(r#""enabled": true"#, r#""enabled": false"#, 1).replacen(r#""balance": 60000.0"#, r#""balance": null"#, 1))
    };
    let got = read_all(&[1, 2], &own, &[]);
    let one = got[0].wallet.as_ref().expect("read");
    let two = got[1].wallet.as_ref().expect("read");
    assert_eq!((one.enabled, one.balance, one.expiry_source), (Some(true), Some(0.0), ExpirySource::Inferred));
    assert_eq!(one.lots, Expiry::Known(vec![Lot { amount: 62_500.0, expires_at: 1_790_726_400, bound: "latest".into(), seen_by: Some("rollout".into()) }]));
    assert_eq!((two.enabled, two.balance), (Some(false), None));
}

#[test]
fn the_spark_windows_are_its_own_and_a_passed_renewal_reads_as_nothing_used() {
    let five = CcWindow { label: "5h".into(), util: Some(0.4), reset: Some(NOW - 1), span_secs: Some(18_000) };
    let spark = CcWindow { label: "spark".into(), util: None, reset: None, span_secs: Some(604_800) };
    assert_eq!(window(&five, FEED_AT, NOW), Some(Window { span: Span::FiveHour, scope: Scope::Model("spark".into()), used: Some(0.0), renews_at: None, observed_at: FEED_AT, inside: None }));
    assert_eq!(window(&spark, FEED_AT, NOW), Some(Window { span: Span::Week, scope: Scope::Model("spark".into()), used: None, renews_at: None, observed_at: FEED_AT, inside: None }));
    // a window of unknown length is not counted as one of a guessed length
    assert_eq!(window(&CcWindow { span_secs: None, ..spark }, FEED_AT, NOW), None);
}
