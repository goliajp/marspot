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

/// Kimi homes 1 and those of `targets` under a new user home, each
/// signed in by an API key with `config` added; pane SID of `k` on home
/// 1 in a session recording `wire`, and its account out.
fn out_of_quota(name: &str, targets: &[(u8, &str)], wire: &str, k: &mut KimiPlugin) -> (PathBuf, marspot_term::test_env::EnvGuard) {
    let home = crate::plugins::handoff::history::tmp(name);
    for (n, config) in std::iter::once((1, "")).chain(targets.iter().copied()) {
        let dir = home.join(format!(".kimi-code-profile-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), format!("{config}[providers.\"own\"]\napi_key = \"k\"\n")).unwrap();
    }
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", home.join("state"));
    let one = home.join(".kimi-code-profile-1");
    crate::plugins::kimi::fixture::session(&one, crate::plugins::kimi::fixture::ID, wire, None);
    let now = unix_now();
    let pane = k.panes.get_mut(&SID).unwrap();
    pane.home = one;
    pane.session = Some(crate::plugins::kimi::fixture::ID.into());
    pane.facts.as_mut().unwrap().failure =
        Some(Failure { code: "provider.api_error".into(), name: Some("APIProviderQuotaExhaustedError".into()), at: now - 5, turn: 1 });
    let body = r#"{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{"name":"Kimi 1","email":"","status":"","model_limits":[],"credits":null,"tier":"","login":{"logged_in":false}}]}"#;
    let mut usage = marspot::cc_usage::parse(body).unwrap();
    usage.generated_at = now;
    assert!(accounts::login_lapsed(Some(&usage), 1, now), "the feed reads it as signed out");
    k.balance.usage = Some(usage);
    (home, env)
}

/// A home on an API key has no login file, so the feed reads it as
/// signed out.  A quota refusal there is one all the same: the account
/// is out and the pane leaves it.
#[test]
fn a_quota_refusal_on_a_home_without_a_login_file_moves_the_pane() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-key-home", &[(2, "")], crate::plugins::kimi::fixture::TOOL_CALL, &mut k);
    k.keep_on_usable_accounts(&host);
    assert!(accounts::refused(None, &k.balance.refused, 1, unix_now()), "the account is out");
    assert_eq!(k.guard.running_row(SID), Some(Row::D1), "and the pane's move counts down");
    std::fs::remove_dir_all(&home).unwrap();
}

/// A pane in manual is not moved where kimi would start in auto: that
/// account is not weighed, so the move goes to one that starts in
/// manual, and with none such the pane stays, with no countdown, no
/// card and no move made.
#[test]
fn a_move_goes_only_where_the_pane_keeps_its_mode() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let auto = "default_permission_mode = \"auto\"\n";
    let shown = |host: &Host| host.said("svc.switch.countdown.shown");

    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, env) = out_of_quota("kimi-keep-mode-two", &[(2, auto), (3, "")], &manual, &mut k);
    k.keep_on_usable_accounts(&host);
    assert_eq!(k.guard.running_row(SID), Some(Row::D1));
    assert!(shown(&host).iter().all(|l| l.contains("to=P3")) && !shown(&host).is_empty(), "{:?}", shown(&host));
    assert!(host.said("quota.mode_kept").iter().any(|l| l.contains("profile 2") && l.contains("in auto mode")));
    k.keep_on_usable_accounts(&host);
    assert_eq!(host.said("quota.mode_kept").len(), 1, "weighed once while nothing changed");
    drop(env);
    std::fs::remove_dir_all(&home).unwrap();

    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-mode-one", &[(2, auto)], &manual, &mut k);
    k.keep_on_usable_accounts(&host);
    assert_eq!(k.guard.running_row(SID), None, "no countdown");
    assert!(shown(&host).is_empty() && host.said("handoff.mode_kept").is_empty() && host.said("quota.move").is_empty());
    assert!(host.said("quota.stay").iter().any(|l| l.contains(super::super::keep::HOLD)), "{:?}", host.said("quota.stay"));
    // the account's config naming manual later: the move is weighed again
    let two = home.join(".kimi-code-profile-2");
    std::fs::write(two.join("config.toml"), "default_permission_mode = \"manual\"\n[providers.\"own\"]\napi_key = \"k\"\n").unwrap();
    k.keep_on_usable_accounts(&host);
    assert_eq!(k.guard.running_row(SID), Some(Row::D1));
    assert!(shown(&host).iter().any(|l| l.contains("to=P2")));
    std::fs::remove_dir_all(&home).unwrap();
}

/// The answer for a pane is weighed again once its own record changed:
/// a `permission.set_mode` written later in the same session moves it
/// where its earlier mode held it.
#[test]
fn a_mode_set_later_in_the_session_is_weighed_again() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-mode-later", &[(2, "default_permission_mode = \"auto\"\n")], &manual, &mut k);
    k.keep_on_usable_accounts(&host);
    assert_eq!(k.guard.running_row(SID), None, "held in manual");
    let one = home.join(".kimi-code-profile-1");
    crate::plugins::kimi::fixture::session(&one, crate::plugins::kimi::fixture::ID, crate::plugins::kimi::fixture::TOOL_CALL, None);
    k.keep_on_usable_accounts(&host);
    assert_eq!(k.guard.running_row(SID), Some(Row::D1), "in auto it keeps its mode there");
    assert!(host.said("svc.switch.countdown.shown").iter().any(|l| l.contains("to=P2")));
    std::fs::remove_dir_all(&home).unwrap();
}

/// A move let through and then refused when it was made is not counted,
/// and the pane is weighed afresh: on the next pass it holds.
#[test]
fn a_refused_move_is_not_counted() {
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-mode-refused", &[(2, "default_permission_mode = \"manual\"\n")], &manual, &mut k);
    // the first pass weighs P2 as keeping the mode, and the guard holds it
    k.guard.picked(&host, SID, 1);
    k.keep_on_usable_accounts(&host);
    assert!(host.said("quota.move").is_empty() && host.said("quota.mode_kept").is_empty());
    auto_unseen(&home, &mut k);
    k.keep_on_usable_accounts(&host);
    assert_eq!(host.said("quota.move").len(), 1, "the move was tried");
    assert_eq!(host.said("handoff.mode_kept").len(), 1, "and refused when made");
    assert_eq!(k.balance.tally_of(SID), Some((0, None)), "not counted");
    k.keep_on_usable_accounts(&host);
    assert_eq!(host.said("handoff.mode_kept").len(), 1, "not tried again");
    assert!(host.said("quota.mode_kept").iter().any(|l| l.contains("profile 2") && l.contains("in auto mode")));
    assert!(host.said("quota.stay").iter().any(|l| l.contains(super::super::keep::HOLD)), "{:?}", host.said("quota.stay"));
    std::fs::remove_dir_all(&home).unwrap();
}

/// P2 starting in auto, its config.toml looking as it did when it was
/// weighed as starting in manual; the guard forgets the pick that held
/// the pane.
fn auto_unseen(home: &std::path::Path, k: &mut KimiPlugin) {
    let config = home.join(".kimi-code-profile-2/config.toml");
    let was = std::fs::metadata(&config).unwrap().modified().unwrap();
    std::fs::write(&config, "default_permission_mode = \"auto\"  \n[providers.\"own\"]\napi_key = \"k\"\n").unwrap();
    std::fs::File::options().write(true).open(&config).unwrap().set_modified(was).unwrap();
    k.guard = crate::plugins::switch_guard::Guard::new("kimi");
    k.guard.screen = |_| None;
}

/// The session a move of pane SID to profile 2 resumes, its record
/// `wire`, as the pane's handoff ledger names it.
fn resumes_on_two(home: &std::path::Path, wire: &str) -> PathBuf {
    let dir = marspot::paths::state_root().join("handoff");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{SID}.ledger")), format!("kimi {TARGET} 0\n")).unwrap();
    crate::plugins::kimi::fixture::session(&home.join(".kimi-code-profile-2"), TARGET, wire, None)
}

const TARGET: &str = "session_5f0c2a8e-7d1b-4c39-9e6a-0b8d2f4c1a77";

fn set_mode(mode: &str) -> String {
    format!("{{\"type\":\"permission.set_mode\",\"agentId\":\"main\",\"mode\":\"{mode}\",\"time\":1}}\n")
}

/// The answer for an account is weighed again once the record of the
/// session a move there would resume changed, its `config.toml` not.
#[test]
fn a_mode_set_later_in_the_session_a_move_resumes_is_weighed_again() {
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-target-record", &[(2, "default_permission_mode = \"auto\"\n")], &manual, &mut k);
    let wire = resumes_on_two(&home, &set_mode("manual"));
    // the first pass weighs P2 as keeping the mode, and the guard holds it
    k.guard.picked(&host, SID, 1);
    k.keep_on_usable_accounts(&host);
    assert!(host.said("quota.move").is_empty() && host.said("quota.mode_kept").is_empty());
    // the resumed session set auto since; P2's config.toml is as it was
    std::fs::write(&wire, format!("{}{}", set_mode("manual"), set_mode("auto"))).unwrap();
    k.guard = crate::plugins::switch_guard::Guard::new("kimi");
    k.guard.screen = |_| None;
    k.keep_on_usable_accounts(&host);
    assert!(host.said("quota.move").is_empty(), "not tried: {:?}", host.said("quota.move"));
    assert!(host.said("quota.mode_kept").iter().any(|l| l.contains("profile 2") && l.contains("in auto mode")), "{:?}", host.said("quota.mode_kept"));
    assert!(host.said("quota.stay").iter().any(|l| l.contains(super::super::keep::HOLD)), "{:?}", host.said("quota.stay"));
    std::fs::remove_dir_all(&home).unwrap();
}

/// A remembered answer with nothing changed does not look up again the
/// session a move would resume (the handoff ledger and the session
/// index read on every pass while a pane is held); a ledger written
/// since is looked at again.
#[test]
fn a_remembered_answer_does_not_look_up_the_resumed_session_again() {
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-target-cached", &[(2, "default_permission_mode = \"auto\"\n")], &manual, &mut k);
    // held: the session a move to P2 resumes is in auto
    resumes_on_two(&home, &set_mode("auto"));
    let again = |k: &mut KimiPlugin| {
        k.guard = crate::plugins::switch_guard::Guard::new("kimi");
        k.guard.screen = |_| None;
        k.keep_on_usable_accounts(&host);
    };
    again(&mut k);
    let first = k.balance.keeps.resolutions;
    assert!(first > 0, "looked up on the first pass");
    again(&mut k);
    again(&mut k);
    assert_eq!(k.balance.keeps.resolutions, first, "not again while nothing changed");
    let ledger_file = crate::plugins::handoff::kimi_resume_ledger(SID);
    assert_eq!(host.said("quota.mode_kept").len(), 1, "the remembered answer is used: {:?}", host.said("quota.mode_kept"));
    let ledger = std::fs::read_to_string(&ledger_file).unwrap();
    std::fs::remove_file(&ledger_file).unwrap();
    std::fs::write(&ledger_file, ledger).unwrap();
    again(&mut k);
    assert_eq!(k.balance.keeps.resolutions, first + 1, "looked up again once the ledger changed");
    assert!(host.said("quota.move").is_empty(), "{:?}", host.said("quota.move"));
    assert!(host.said("quota.stay").iter().any(|l| l.contains(super::super::keep::HOLD)), "{:?}", host.said("quota.stay"));
    std::fs::remove_dir_all(&home).unwrap();
}

/// A record with no `permission.set_mode` line resumes in its home's
/// default (kimi sets the configured default on a session that never
/// recorded a mode), so a manual pane does not go back to such a session
/// under a home that starts in auto; under one starting in manual it does.
#[test]
fn a_resumed_record_with_no_mode_line_is_in_its_homes_default() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    for (config, kept) in [("default_permission_mode = \"auto\"\n", false), ("default_permission_mode = \"yolo\"\n", false), ("default_permission_mode = \"manual\"\n", true), ("", true)] {
        let host = Host::default();
        let mut k = plugin(Status::Idle);
        let (home, env) = out_of_quota("kimi-keep-target-unset", &[(2, config)], &manual, &mut k);
        resumes_on_two(&home, &manual);
        k.keep_on_usable_accounts(&host);
        assert_eq!(k.guard.running_row(SID).is_some(), kept, "{config:?}");
        assert_eq!(host.said("quota.mode_kept").iter().any(|l| l.contains("profile 2")), !kept, "{config:?}: {:?}", host.said("quota.mode_kept"));
        drop(env);
        std::fs::remove_dir_all(&home).unwrap();
    }
}

/// A pane whose own record has no mode line is taken as manual even
/// where its home starts in auto: the home's file may have changed since
/// the session started, and manual asks most, so no move widens it.
#[test]
fn a_pane_with_no_mode_line_is_taken_as_manual_whatever_its_home_says() {
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-source-unset", &[(2, "default_permission_mode = \"auto\"\n")], &manual, &mut k);
    let one = home.join(".kimi-code-profile-1/config.toml");
    std::fs::write(&one, "default_permission_mode = \"auto\"\n[providers.\"own\"]\napi_key = \"k\"\n").unwrap();
    k.keep_on_usable_accounts(&host);
    assert_eq!(k.guard.running_row(SID), None, "no countdown");
    assert!(host.said("quota.mode_kept").iter().any(|l| l.contains("profile 2") && l.contains("manual (none recorded)")), "{:?}", host.said("quota.mode_kept"));
    std::fs::remove_dir_all(&home).unwrap();
}

/// A resting move the allocation decided, refused when it was made, is
/// not noted to the allocation as made.
#[test]
fn a_refused_resting_move_is_not_noted() {
    use crate::plugins::allocation::replay::{Inputs, Kind, Why};
    let manual: String = crate::plugins::kimi::fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect();
    let host = Host::default();
    let mut k = plugin(Status::Idle);
    let (home, _env) = out_of_quota("kimi-keep-mode-resting", &[(2, "default_permission_mode = \"manual\"\n")], &manual, &mut k);
    k.guard.picked(&host, SID, 1);
    k.keep_on_usable_accounts(&host);
    auto_unseen(&home, &mut k);
    let events = home.join("alloc-events");
    k.balance.alloc = Some(super::super::alloc::KimiAlloc::new(events.clone(), true));
    let mover = crate::plugins::allocation::choose::Mover { class: crate::plugins::allocation::Class::Plain, rate: 0.0, tokens: None, fable: None };
    let inputs = Inputs { accounts: Vec::new(), b_f: 0.0, b_n: 0.0, kappa: None, loads: Vec::new(), mover, here: 1, kind: Kind::Out { horizon_h: 6.0 } };
    let d = super::super::alloc::Decision { sid: SID, to: 2, why: Why::Plan, inputs };
    let pane = k.panes[&SID].clone();
    k.move_resting(&host, &pane, unix_now(), 1, &d);
    assert_eq!(host.said("kimi.alloc.moving").len(), 1, "the move was tried");
    assert_eq!(host.said("handoff.mode_kept").len(), 1, "and refused when made");
    let a = k.balance.alloc.as_ref().unwrap();
    assert_eq!(a.last.get(&SID).and_then(|l| l.moved_at), None, "not noted as moved");
    let files = std::fs::read_dir(&events).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file());
    let text: String = files.map(|p| String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned()).collect();
    assert!(!text.lines().any(|l| l.split('\t').nth(3) == Some("moved")), "{text}");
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
