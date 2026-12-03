//! One refused login in a pass, and what the second look at it finds:
//! for Claude over stand-in curl and keychain, for Codex over a
//! stand-in app-server.

use std::path::{Path, PathBuf};
use std::time::Duration;

use marspot_term::test_env::{sandbox_state_dir, TempDir};
use marspot_usage_claude::auth::LOOK_AGAIN_S;

use super::super::auth_replay::Passes;
use super::super::{claude, codex, login_read, PASS_EVERY};
use super::*;

const NOW: i64 = 1_794_290_114;
const ENDS: i64 = NOW + 1_800;

/// One account, no login stored for it.
fn unread(tmp: &TempDir) -> Passes {
    let home = tmp.join("home");
    let profile = home.join(".claude-profile-1");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"one@example"}}"#).unwrap();
    Passes::new(&home, &tmp.join("stand-ins"), &tmp.join("feed.json"))
}

/// One account, read once at `NOW`.
fn read_once(tmp: &TempDir) -> Passes {
    let mut p = unread(tmp);
    p.login(1, "tok-a", ENDS);
    p.answer("tok-a", 16, 9, 30, NOW);
    p.pass(NOW, |_| panic!("nothing is in doubt"));
    assert_eq!((p.held[0].status(), p.held[0].auth), ("allowed", Auth::Ok));
    p
}

#[path = "auth_stored_tests.rs"]
mod stored;

/// The `usage.auth.*` events logged so far, with their fields.
fn said() -> Vec<(String, String)> {
    let text = crate::test_log::text();
    let of = |l: &str| {
        let tag = l.split('\t').find(|f| f.starts_with("usage.auth."))?.to_string();
        Some((tag, l.to_string()))
    };
    text.lines().filter_map(of).collect()
}

#[test]
fn one_refusal_followed_by_an_answer_changes_nothing_but_two_log_lines() {
    let _state = sandbox_state_dir();
    crate::test_log::open();
    let tmp = TempDir::new("auth-blip");
    let mut p = read_once(&tmp);
    let week = p.held[0].seven_day.clone();

    // refused, and the second look gets no answer: in doubt, as it was
    p.refuse("tok-a", 401);
    p.pass(NOW + 300, |p| std::fs::remove_file(tmp.join("stand-ins/answer-tok-a")).unwrap_or_else(|e| panic!("{e}: {:?}", p.asked())));
    let a = &p.held[0];
    assert!(matches!(a.auth, Auth::Doubted { since, missed: None } if (NOW + 300..NOW + 310).contains(&since)), "{:?}", a.auth);
    assert_eq!((a.status(), a.read.clone()), ("allowed", ReadState::Unreachable));
    assert_eq!((a.last_read, &a.seven_day), (NOW, &week), "the last numbers and their age");

    p.answer("tok-a", 17, 9, 31, NOW);
    p.pass(NOW + 600, |_| panic!("nothing new is in doubt"));
    let a = &p.held[0];
    assert_eq!((a.status(), a.auth, a.read.clone(), a.last_read), ("allowed", Auth::Ok, ReadState::Ok, NOW + 600));

    let said = said();
    assert_eq!(said.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["usage.auth.failed", "usage.auth.recovered"]);
    for (_, line) in &said {
        assert!(line.contains("account=Claude_1") && line.contains(&format!("token_ends={}", iso_utc(ENDS))), "{line}");
    }
    assert!(said[0].1.contains("http=401") && said[1].1.contains("http=200"), "{said:?}");
    assert!(!crate::test_log::text().contains("tok-a"), "the token is never logged");
}

#[test]
fn a_token_renewed_between_the_two_looks_is_taken() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-renewed");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 401);
    p.pass(NOW + 300, |p| {
        p.login(1, "tok-b", ENDS + 28_800);
        p.answer("tok-b", 17, 9, 31, NOW);
    });
    let a = &p.held[0];
    assert_eq!((a.status(), a.auth, a.read.clone()), ("allowed", Auth::Ok, ReadState::Ok));
    assert_eq!(a.login.access_expires_at, Some(ENDS + 28_800));
    assert_eq!(p.asked(), ["tok-a", "tok-a", "tok-b"], "the login was read again before the second look");
}

#[test]
fn a_second_refusal_of_the_stored_login_is_a_logout_in_the_same_pass() {
    let _state = sandbox_state_dir();
    crate::test_log::open();
    let tmp = TempDir::new("auth-out");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 403);
    p.pass(NOW + 300, |_| {});
    let a = &p.held[0];
    assert_eq!((a.status(), a.auth, a.read.clone()), ("auth_error", Auth::LoggedOut, ReadState::AuthFailed));
    assert_eq!((a.last_read, a.seven_day.as_ref().map(|w| w.util)), (NOW, Some(0.16)), "its numbers stay");
    assert_eq!(p.asked().len(), 3, "one second look");

    // later passes ask once each and say nothing more
    p.pass(NOW + 600, |_| panic!("no second look at a known logout"));
    p.pass(NOW + 900, |_| panic!("no second look at a known logout"));
    assert_eq!((p.held[0].status(), p.asked().len()), ("auth_error", 5));
    p.login(1, "tok-c", ENDS + 28_800);
    p.answer("tok-c", 17, 9, 31, NOW);
    p.pass(NOW + 1_200, |_| panic!("it was taken"));
    assert_eq!((p.held[0].status(), p.held[0].auth), ("allowed", Auth::Ok));
    let tags: Vec<String> = said().into_iter().map(|(t, _)| t).collect();
    assert_eq!(tags, ["usage.auth.failed", "usage.auth.logged_out", "usage.auth.recovered"]);
}

/// Refused, and the login stored no more from the second look on: out
/// on the next pass, the second look in a row that finds none.
#[test]
fn a_refused_login_then_stored_no_more_is_a_logout_on_the_second_miss() {
    let _state = sandbox_state_dir();
    crate::test_log::open();
    let tmp = TempDir::new("auth-removed");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 401);
    p.pass(NOW + 300, |p| p.logout(1));
    let a = &p.held[0];
    assert!(matches!(a.auth, Auth::Doubted { missed: Some(_), .. }), "{:?}", a.auth);
    assert_eq!((a.status(), a.read.clone()), ("allowed", ReadState::AuthFailed), "one miss closes nothing");

    p.pass(NOW + 600, |_| panic!("nothing new is in doubt"));
    assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut));
    assert_eq!(p.asked(), ["tok-a", "tok-a"], "there was nothing to ask with");
    let tags: Vec<String> = said().into_iter().map(|(t, _)| t).collect();
    assert_eq!(tags, ["usage.auth.failed", "usage.auth.logged_out"]);
}

#[test]
fn one_miss_after_a_refusal_is_forgotten_when_the_login_is_found_again() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-miss");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 401);
    p.pass(NOW + 300, |p| p.logout(1));
    // found, and no answer; then a miss again, which is the first one
    p.login(1, "tok-b", ENDS + 28_800);
    p.pass(NOW + 600, |_| panic!("nothing new is in doubt"));
    p.logout(1);
    p.pass(NOW + 900, |_| panic!("nothing new is in doubt"));
    assert!(matches!(p.held[0].auth, Auth::Doubted { missed: Some(_), .. }), "{:?}", p.held[0].auth);
    assert_eq!(p.held[0].status(), "allowed");
}

/// An idle account's token runs out with nobody there to renew it.
#[test]
fn a_refused_token_that_then_runs_out_closes_nothing_and_settles_once_renewed() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-ran-out");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 401);
    p.pass(NOW + 300, |p| p.login(1, "tok-a", NOW + 310));
    for later in [600, 900, 7_200] {
        p.pass(NOW + later, |_| panic!("nothing new is in doubt"));
        let a = &p.held[0];
        assert_eq!((a.status(), a.read.clone()), ("allowed", ReadState::TokenExpired(super::super::feed::Renew::Pending)));
    }
    assert_eq!(p.asked(), ["tok-a", "tok-a"], "a token that ran out is not sent");

    // renewed, and refused: the old doubt is no first refusal, this is
    p.login(1, "tok-b", ENDS + 28_800);
    p.refuse("tok-b", 401);
    p.pass(NOW + 7_500, |_| {});
    assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut));
}

#[test]
fn a_clock_set_back_does_not_lengthen_the_wait() {
    let mut waited = Vec::new();
    let mut a = Account { name: "Claude 1".into(), auth: Auth::Doubted { since: NOW + 3_600, missed: None }, ..Account::default() };
    let mut clock = Clock::with_wait(NOW, |d| waited.push(d));
    assert!(clock.second_look(std::slice::from_ref(&a)));
    let at = clock.at();
    assert!((NOW + LOOK_AGAIN_S..NOW + LOOK_AGAIN_S + 10).contains(&at), "the pass's time follows the clock: {at}");
    refused(&mut a, Some(401), true, at);
    assert_eq!(a.auth, Auth::Doubted { since: at, missed: None }, "a first refusal by this clock");
    drop(clock);
    assert_eq!(waited, [Duration::from_secs(LOOK_AGAIN_S as u64)]);
}

/// A real logout reaches the feed in the pass that met it.  The wait
/// runs from the refusal, beside the CLI calls of the same pass, and is
/// no longer than those may take.
#[test]
fn the_second_look_adds_no_wait_to_the_longest_pass() {
    assert!(Duration::from_secs(LOOK_AGAIN_S as u64) <= login_read::CLAUDE_WITHIN);
    assert!(LOOK_AGAIN_S < PASS_EVERY.as_secs() as i64, "and ends before the next pass");
    let mut waited = Vec::new();
    let mut a = Account { name: "Claude 1".into(), ..Account::default() };
    let mut clock = Clock::with_wait(NOW, |d| waited.push(d));
    assert!(!clock.second_look(std::slice::from_ref(&a)));
    refused(&mut a, Some(401), true, clock.at());
    assert!(clock.second_look(std::slice::from_ref(&a)));
    assert!(clock.at() >= NOW + LOOK_AGAIN_S);
    refused(&mut a, Some(401), true, clock.at());
    assert!(!clock.second_look(std::slice::from_ref(&a)), "no third look");
    drop(clock);
    assert_eq!((waited.len(), a.auth), (1, Auth::LoggedOut));
    assert!(waited[0] <= Duration::from_secs(LOOK_AGAIN_S as u64), "{waited:?}");
}

/// A codex home whose app-server prints what `said` holds.
fn codex_home(home: &Path) -> PathBuf {
    let codex = home.join(".codex-profile-1");
    let standalone = codex.join("packages/standalone");
    let bin = standalone.join("releases/0.167.0-aarch64-apple-darwin/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("releases/0.167.0-aarch64-apple-darwin", standalone.join("current")).unwrap();
    let said = home.join("said");
    std::fs::write(bin.join("codex"), format!("#!/bin/sh\ncat '{}'\nexec sleep 60\n", said.display())).unwrap();
    std::fs::set_permissions(bin.join("codex"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    codex_login(&codex, "2026-11-10T00:00:00Z");
    codex
}

fn codex_login(codex: &Path, refreshed: &str) {
    let login = format!(r#"{{"tokens":{{"refresh_token":"made-up"}},"last_refresh":"{refreshed}"}}"#);
    std::fs::write(codex.join("auth.json"), login).unwrap();
}

const CODEX_READ: &str = concat!(
    r#"{"id":"acct","result":{"account":{"email":"cx@example","planType":"pro"}}}"#,
    "\n",
    r#"{"id":"rl","result":{"rateLimits":{"primary":{"usedPercent":20,"windowDurationMins":10080,"resetsAt":1794700000}}}}"#,
    "\n",
);
const CODEX_REFUSED: &str = concat!(
    r#"{"id":"acct","result":{"account":{"email":"cx@example","planType":"pro"}}}"#,
    "\n",
    r#"{"id":"rl","error":{"code":-32603,"message":"failed to fetch codex rate limits: 401 Unauthorized"}}"#,
    "\n",
);

#[test]
fn one_codex_refusal_does_not_close_its_account_and_two_do() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-codex");
    let home = std::fs::canonicalize(tmp.path()).unwrap();
    let dir = codex_home(&home);
    let say = |text: &str| std::fs::write(home.join("said"), text).unwrap();
    let pass = |held: Vec<Account>, now: i64, between: &dyn Fn()| {
        codex::pass_by(&home, held, &mut Clock::with_wait(now, |_| between()), &mut Vec::new())
    };

    say(CODEX_READ);
    let held = pass(Vec::new(), NOW, &|| panic!("nothing is in doubt"));
    assert_eq!((held[0].status(), held[0].auth), ("allowed", Auth::Ok));

    say(CODEX_REFUSED);
    let held = pass(held, NOW + 300, &|| say(CODEX_READ));
    assert_eq!((held[0].status(), held[0].auth), ("allowed", Auth::Ok), "a blip");

    // the login is replaced while the second look is out
    say(CODEX_REFUSED);
    let slow = format!("#!/bin/sh\nprintf '{{\"tokens\":{{\"refresh_token\":\"made-up\"}},\"last_refresh\":\"2026-11-11T00:00:00Z\"}}' > '{}'\ncat '{}'\nexec sleep 60\n", dir.join("auth.json").display(), home.join("said").display());
    let bin = dir.join("packages/standalone/current/bin/codex");
    let plain = std::fs::read_to_string(&bin).unwrap();
    let held = pass(held, NOW + 600, &|| std::fs::write(&bin, &slow).unwrap());
    assert!(matches!(held[0].auth, Auth::Doubted { .. }), "{:?}", held[0].auth);
    assert_eq!(held[0].status(), "allowed");

    std::fs::write(&bin, plain).unwrap();
    say(CODEX_READ);
    let held = pass(held, NOW + 900, &|| panic!("it answered"));
    say(CODEX_REFUSED);
    let held = pass(held, NOW + 1_200, &|| {});
    assert_eq!((held[0].status(), held[0].auth, held[0].read.clone()), ("auth_error", Auth::LoggedOut, ReadState::AuthFailed));
}

#[test]
fn no_answer_settles_nothing_and_only_a_logout_has_its_word_in_the_feed() {
    let mut a = Account { name: "Claude 1".into(), auth: Auth::Doubted { since: NOW, missed: None }, ..Account::default() };
    let mut waits = claude::Waits::default();
    claude::apply(&mut a, &mut waits, claude::outcome(None, NOW), NOW);
    assert_eq!(a.auth, Auth::Doubted { since: NOW, missed: None }, "no answer settles nothing");
    for (auth, word) in [(Auth::Doubted { since: NOW, missed: None }, "unknown"), (Auth::LoggedOut, "auth_error")] {
        a.auth = auth;
        assert_eq!(a.status(), word);
    }
}

/// Another account logged in at the same home is read afresh: nothing
/// read of the last one, its usage or its refusals, is carried over.
#[test]
fn a_codex_home_logged_in_to_another_account_keeps_nothing_of_the_last_one() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-codex-other");
    let home = std::fs::canonicalize(tmp.path()).unwrap();
    let dir = codex_home(&home);
    let login = |id: &str| std::fs::write(dir.join("auth.json"), format!(r#"{{"tokens":{{"refresh_token":"made-up","account_id":"{id}"}}}}"#)).unwrap();
    let say = |text: &str| std::fs::write(home.join("said"), text).unwrap();
    let pass = |held: Vec<Account>, now: i64| codex::pass_by(&home, held, &mut Clock::with_wait(now, |_| {}), &mut Vec::new());
    login("acct-a");
    say(CODEX_READ);
    let held = pass(Vec::new(), NOW);
    assert_eq!((held[0].status(), held[0].account_id.as_deref()), ("allowed", Some("acct-a")));
    assert!(held[0].seven_day.is_some());
    // the same login refused: the reading it had stands
    say(CODEX_REFUSED);
    let same = pass(held.clone(), NOW + 300);
    assert!(same[0].seven_day.is_some() && same[0].last_read == NOW);
    login("acct-b");
    let fresh = pass(held, NOW + 300);
    assert!(fresh[0].seven_day.is_none() && fresh[0].last_read == 0, "the last login's reading is not this one's");
    assert_eq!(fresh[0].account_id.as_deref(), Some("acct-b"));
}
