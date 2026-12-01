//! The fixtures are what `codex app-server` 0.172.0 answered for two
//! accounts on 2026-11-26 around 18:57Z, with ids and addresses
//! replaced.

use super::*;
use marspot::agent_resets::AccountResets;

const RL_1: &str = include_str!("fixtures/codex-1-rate-limits.json");
const RL_2: &str = include_str!("fixtures/codex-2-rate-limits.json");
/// 2026-11-26T18:57:09Z, when the answers were read.
const NOW: i64 = 1_795_719_429;

fn replies(rl: &str) -> Replies {
    let mut r = Replies::default();
    r.take(r#"{"id":"acct","result":{"account":{"type":"chatgpt","email":"ada@example.jp","planType":"pro"}}}"#);
    r.take(rl.trim());
    r
}

fn own(name: &str, rl: &str) -> AccountResets {
    let profile = name.rsplit(' ').next().unwrap().parse().unwrap();
    AccountResets { agent: "codex".into(), profile, name: name.into(), resets: of_replies(&replies(rl), NOW).expect("a credit list") }
}

#[test]
fn every_available_credit_is_a_grant_ending_when_the_answer_says() {
    let r = of_replies(&replies(RL_1), NOW).expect("a credit list");
    assert_eq!((r.source.as_str(), r.left_total(), r.next_expiry()), ("app_server", 4, Some(1_796_070_363)));
    let ends: Vec<_> = r.grants.iter().map(|g| g.ends_at).collect();
    assert_eq!(ends, [Some(1_796_070_363), Some(1_796_165_597), Some(1_797_115_642), Some(1_798_266_047)]);
    let g = &r.grants[0];
    assert_eq!((g.kind.as_str(), g.restores.as_slice()), ("codex_full", ["seven_day".to_string()].as_slice()), "a Pro credit brings the week back");
    assert!(g.moves_weekly_reset && g.use_requires_limit == Some(false));
    assert_eq!((g.left, g.total, g.starts_at), (Some(1), Some(1), Some(1_793_478_363)));
    let body = marspot::agent_resets::render(&[own("Codex 1", RL_1)], NOW);
    assert!(!body.contains("redacted") && !body.contains('@'), "no credit id, no address: {body}");
}

#[test]
fn a_plus_plan_restores_both_windows_and_used_or_spent_credits_count_nothing() {
    let rl = RL_2.replace(r#""status":"available","grantedAt":1793572310"#, r#""status":"redeemed","grantedAt":1793572310"#);
    let rl = rl.replace(r#""status":"available","grantedAt":1794522412"#, r#""status":"redeeming","grantedAt":1794522412"#);
    let rl = rl.replace(r#""availableCount":3"#, r#""availableCount":1"#);
    let mut rp = replies(&rl);
    rp.account = None;
    let rl_plus = rl.replace(r#""planType":"pro""#, r#""planType":"plus""#);
    rp.take(rl_plus.trim());
    let r = of_replies(&rp, NOW).expect("a list");
    assert_eq!(r.grants.len(), 2, "the redeemed one is gone");
    assert_eq!((r.grants[0].left, r.grants[0].unavailable_reason.as_deref()), (Some(0), Some("redeeming")));
    assert_eq!(r.left_total(), 1);
    assert_eq!(r.grants[1].restores, ["five_hour", "seven_day"]);
}

#[test]
fn no_credit_list_is_no_reading_and_a_bare_count_is_credits_with_no_end() {
    let mut r = Replies::default();
    r.take(r#"{"id":"rl","result":{"rateLimits":{"planType":"pro"}}}"#);
    assert_eq!(of_replies(&r, NOW), None);
    let mut r = Replies::default();
    r.take(r#"{"id":"rl","result":{"rateLimits":{"planType":"pro"},"rateLimitResetCredits":{"availableCount":2,"credits":[]}}}"#);
    let got = of_replies(&r, NOW).unwrap();
    assert_eq!((got.left_total(), got.next_expiry()), (2, None));
}

#[test]
fn a_block_nobody_read_is_no_reading_not_an_empty_list() {
    let block = marspot_peer::json::parse(r#"{"observed_at":1795719400,"source":"not_read","grants":[]}"#).unwrap();
    assert_eq!(Resets::from_value(&block), None);
}
