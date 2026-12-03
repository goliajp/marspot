//! A kimi pane's moves judged by the switch rules: started by hand or
//! switched from the menu it stays (D1, D2 × P1, P2); a running turn
//! holds a resting move (D2 × P3) but not a move off a spent account
//! (D1 × P3), which counts down when counting.

use std::path::PathBuf;

use marspot_peer::envelope::Mode;

use super::*;
use crate::plugins::switch_guard::tests::Host;
use super::super::session::{Facts, Failure};
use super::super::Shown;

const SID: u64 = 51;
const KIMI: marspot_proc::ProcId = marspot_proc::ProcId { pid: i32::MAX, start_us: 9 };

fn plugin(status: Status) -> KimiPlugin {
    let mut k = KimiPlugin::new();
    k.guard.screen = |_| None;
    let facts = Facts { alias: None, model: None, thinking: None, status, class: Mode::Prompting, failure: None, ended: None };
    let pane = PaneKimi {
        proc: KIMI,
        shell_pid: i32::MAX,
        home: PathBuf::from("/nonexistent/.kimi-code-profile-1"),
        profile: Some(1),
        cwd: None,
        session: Some("s-1".into()),
        facts: Some(facts),
        shown: Shown::default(),
    };
    k.panes.insert(SID, pane);
    k
}

fn rule(host: &Host, what: &str) -> bool {
    host.said("svc.switch.rule").iter().any(|l| l.contains(what))
}

#[test]
fn a_kimi_started_by_hand_or_switched_from_the_menu_is_not_moved() {
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    k.guard.saw(&host, SID, KIMI, Some(1), Some("shell".into()), None);
    assert!(k.may_go(&host, SID, Row::D1, (1, 2)).is_none() && k.may_go(&host, SID, Row::D2, (1, 2)).is_none());
    assert!(rule(&host, "agent=kimi row=D1 col=P1 verdict=hold why=started_by_hand"));
    let mut k = plugin(Status::Idle);
    k.guard.picked(&host, SID, 1);
    assert!(k.may_go(&host, SID, Row::D1, (1, 2)).is_none());
    assert!(rule(&host, "row=D1 col=P2 verdict=hold why=picked"));
    assert!(plugin(Status::Idle).may_go(&host, SID, Row::D1, (1, 2)).is_some(), "a pane nobody placed");
}

#[test]
fn a_running_turn_holds_a_resting_move_only() {
    let host = Host::default();
    let mut k = plugin(Status::Busy);
    assert!(k.may_go(&host, SID, Row::D2, (1, 2)).is_none());
    assert!(rule(&host, "row=D2 col=P3 verdict=hold why=at_work"));
    assert!(k.may_go(&host, SID, Row::D1, (1, 2)).is_some(), "the spent account's move counts down when counting");
    assert!(rule(&host, "row=D1 col=P3 verdict=countdown"));
}

/// A home on an API key has no login file, so the feed reads it as
/// signed out.  A quota refusal there is one all the same: the account
/// is out and the pane leaves it.
#[test]
fn a_quota_refusal_on_a_home_without_a_login_file_moves_the_pane() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let home = crate::plugins::handoff::history::tmp("kimi-key-home");
    for n in [1, 2] {
        let dir = home.join(format!(".kimi-code-profile-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "[providers.\"own\"]\napi_key = \"k\"\n").unwrap();
    }
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", home.join("state"));
    let now = unix_now();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    k.panes.get_mut(&SID).unwrap().facts.as_mut().unwrap().failure =
        Some(Failure { code: "provider.api_error".into(), name: Some("APIProviderQuotaExhaustedError".into()), at: now - 5, turn: 1 });
    let body = r#"{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{"name":"Kimi 1","email":"","status":"","model_limits":[],"credits":null,"tier":"","login":{"logged_in":false}}]}"#;
    let mut usage = marspot::cc_usage::parse(body).unwrap();
    usage.generated_at = now;
    assert!(accounts::login_lapsed(Some(&usage), 1, now), "the feed reads it as signed out");
    k.balance.usage = Some(usage);
    k.keep_on_usable_accounts(&host);
    assert!(accounts::refused(None, &k.balance.refused, 1, now), "the account is out");
    assert_eq!(k.guard.running_row(SID), Some(Row::D1), "and the pane's move counts down");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_kimi_move_counts_down_first() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    assert!(k.may_go(&host, SID, Row::D1, (1, 2)).is_none(), "not before the count ran out");
    assert_eq!(k.guard.running_row(SID), Some(Row::D1));
}
