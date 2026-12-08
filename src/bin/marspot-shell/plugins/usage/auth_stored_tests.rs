//! A login that is not there any more, and a keychain that cannot be
//! read, which is not the same.

use super::*;

/// A locked keychain, as `security` ends when it may not ask.
const LOCKED: i32 = 36;

#[test]
fn a_locked_keychain_closes_no_account_also_after_a_refusal() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-locked");
    let mut p = read_once(&tmp);
    p.logout(1);
    p.keychain_exits(LOCKED);
    for later in [300, 600, 900] {
        p.pass(NOW + later, |_| panic!("nothing is in doubt"));
        let a = &p.held[0];
        assert_eq!((a.status(), a.auth, a.read.clone()), ("allowed", Auth::Ok, ReadState::Unreachable));
    }

    // refused once, and locked from the second look on
    p.login(1, "tok-a", ENDS);
    p.refuse("tok-a", 401);
    p.pass(NOW + 1_200, |p| p.logout(1));
    for later in [1_500, 1_800, 2_100] {
        p.pass(NOW + later, |_| panic!("nothing new is in doubt"));
        let a = &p.held[0];
        assert!(matches!(a.auth, Auth::Doubted { missed: None, .. }), "{:?}", a.auth);
        assert_eq!((a.status(), a.read.clone()), ("allowed", ReadState::Unreachable));
    }
    // it opens again, and the login was there all along
    p.login(1, "tok-b", ENDS + 28_800);
    p.answer("tok-b", 17, 9, 31, NOW);
    p.pass(NOW + 2_400, |_| panic!("it was taken"));
    assert_eq!((p.held[0].status(), p.held[0].auth), ("allowed", Auth::Ok));
}

#[test]
fn a_login_removed_without_a_refusal_is_a_logout_on_the_second_miss_in_a_row() {
    let _state = sandbox_state_dir();
    crate::test_log::open();
    let tmp = TempDir::new("auth-gone");
    let mut p = read_once(&tmp);
    p.logout(1);
    p.pass(NOW + 300, |_| panic!("nothing is in doubt"));
    assert!(matches!(p.held[0].auth, Auth::Missed { .. }), "{:?}", p.held[0].auth);
    assert_eq!((p.held[0].status(), p.held[0].read.clone()), ("allowed", ReadState::AuthFailed), "one miss closes nothing");

    // one that could not be read comes between: not in a row
    p.keychain_exits(LOCKED);
    p.pass(NOW + 600, |_| panic!("nothing is in doubt"));
    p.keychain_exits(44);
    p.pass(NOW + 900, |_| panic!("nothing is in doubt"));
    assert_eq!(p.held[0].status(), "allowed");

    p.pass(NOW + 1_200, |_| panic!("nothing is in doubt"));
    assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut));
    let tags: Vec<String> = said().into_iter().map(|(t, _)| t).collect();
    assert_eq!(tags, ["usage.auth.logged_out"]);
}

#[test]
fn a_login_removed_across_a_restart_closes_its_account() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-gone-restart");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 401);
    p.pass(NOW + 300, |p| p.logout(1));
    p.restart();
    assert_eq!((p.held[0].status(), p.held[0].auth), ("allowed", Auth::Ok), "a doubt is not in the feed");
    p.pass(NOW + 310, |_| panic!("nothing is in doubt"));
    assert_eq!(p.held[0].status(), "allowed");
    p.pass(NOW + 610, |_| panic!("nothing is in doubt"));
    assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut));
    p.restart();
    assert_eq!(p.held[0].auth, Auth::LoggedOut);
}

/// The clock was set back an hour after a refusal, and no look since
/// answers: one pass waits for its second look, not each one.
#[test]
fn a_doubt_dated_ahead_is_waited_for_in_one_pass_at_most() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-ahead");
    let mut p = read_once(&tmp);
    p.logout(1);
    p.keychain_exits(LOCKED);
    p.held[0].auth = Auth::Doubted { since: NOW + 3_600, missed: None };
    let waits = std::cell::Cell::new(0);
    for later in [300, 600, 900] {
        p.pass(NOW + later, |_| waits.set(waits.get() + 1));
    }
    assert!(waits.get() <= 1, "{}", waits.get());
    assert!(matches!(p.held[0].auth, Auth::Doubted { since, .. } if since <= NOW + 330), "{:?}", p.held[0].auth);
}

/// The same for a codex home: whose app-server says nothing of its
/// login, and whose CLI is not there any more.
#[test]
fn a_codex_doubt_dated_ahead_is_waited_for_in_one_pass_at_most() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-codex-ahead");
    let home = std::fs::canonicalize(tmp.path()).unwrap();
    let dir = codex_home(&home);
    let nothing = CODEX_REFUSED.replace("401 Unauthorized", "connection reset");
    std::fs::write(home.join("said"), nothing).unwrap();
    for gone in [false, true] {
        if gone {
            std::fs::remove_file(dir.join("packages/standalone/current/bin/codex")).unwrap();
        }
        let ahead = Auth::Doubted { since: NOW + 3_600, missed: None };
        let mut held = vec![Account { name: "Codex 1".into(), auth: ahead, last_read: NOW, ..Account::default() }];
        let mut waits = 0;
        for later in [300, 600, 900] {
            held = codex::pass_by(&home, held, &mut Clock::with_wait(NOW + later, |_| waits += 1), &mut Vec::new());
            assert!(matches!(held[0].auth, Auth::Doubted { .. }), "{:?}", held[0].auth);
        }
        assert!(waits <= 1, "{waits}, CLI gone: {gone}");
    }
}

/// It uses an API key or a token from the environment.
#[test]
fn an_account_that_never_had_a_stored_login_stays_unknown() {
    let _state = sandbox_state_dir();
    crate::test_log::open();
    let tmp = TempDir::new("auth-never");
    let mut p = unread(&tmp);
    for later in [0, 300, 600] {
        p.pass(NOW + later, |_| panic!("nothing is in doubt"));
        assert_eq!((p.held[0].status(), p.held[0].auth, p.held[0].read.clone()), ("unknown", Auth::Ok, ReadState::AuthFailed));
    }
    p.restart();
    for later in [900, 1_200] {
        p.pass(NOW + later, |_| panic!("nothing is in doubt"));
        assert_eq!((p.held[0].status(), p.held[0].auth), ("unknown", Auth::Ok));
    }
    assert!(said().is_empty(), "{:?}", said());
}

/// Found stored once, its token run out, so never read: that is kept
/// over a restart, and the login gone after it is a logout.
#[test]
fn a_login_found_once_and_never_read_is_a_logout_when_it_is_gone() {
    let _state = sandbox_state_dir();
    for restart in [false, true] {
        let tmp = TempDir::new("auth-found");
        let mut p = unread(&tmp);
        p.login(1, "tok-a", NOW - 60);
        p.pass(NOW, |_| panic!("nothing is in doubt"));
        assert_eq!((p.held[0].status(), p.asked().len()), ("unknown", 0));
        p.logout(1);
        if restart {
            p.restart();
        }
        p.pass(NOW + 300, |_| panic!("nothing is in doubt"));
        assert_eq!(p.held[0].status(), "unknown", "one miss closes nothing");
        p.pass(NOW + 600, |_| panic!("nothing is in doubt"));
        assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut), "restart: {restart}");
    }
}

/// The same for a login stored with no end for its token, which the
/// endpoint never answered: only finding it stored says it was there.
#[test]
fn a_login_with_no_end_found_once_and_never_read_is_a_logout_when_it_is_gone() {
    let _state = sandbox_state_dir();
    for restart in [false, true] {
        let tmp = TempDir::new(&format!("auth-found-no-end-{restart}"));
        let mut p = unread(&tmp);
        p.login_without_end(1, "tok-a");
        p.pass(NOW, |_| panic!("nothing is in doubt"));
        assert_eq!((p.held[0].status(), p.held[0].read.clone()), ("unknown", ReadState::Unreachable));
        assert_eq!(p.held[0].login.access_expires_at, None);
        p.logout(1);
        if restart {
            p.restart();
        }
        p.pass(NOW + 300, |_| panic!("nothing is in doubt"));
        assert_eq!(p.held[0].status(), "unknown", "one miss closes nothing");
        p.pass(NOW + 600, |_| panic!("nothing is in doubt"));
        assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut), "restart: {restart}");
    }
}

/// The token in a file left over from before the keychain held the
/// login, read while the keychain is locked, is refused every time.
#[test]
fn a_leftover_file_refused_while_the_keychain_is_locked_closes_no_account() {
    let _state = sandbox_state_dir();
    let tmp = TempDir::new("auth-leftover");
    let mut p = read_once(&tmp);
    p.refuse("tok-a", 401);
    p.keychain_exits(LOCKED);
    for later in [300, 600, 900, 1_300] {
        p.pass(NOW + later, |_| {});
        assert!(matches!(p.held[0].auth, Auth::Doubted { .. }), "{:?}", p.held[0].auth);
        assert_eq!(p.held[0].status(), "allowed");
    }
    // the keychain opens, and has none: the file's is the stored one
    p.keychain_exits(44);
    p.pass(NOW + 1_600, |_| {});
    assert_eq!(p.held[0].status(), "auth_error");
}

/// Read with a stored login once, then switched to an API key: the
/// CLI says it is logged in, and finding no login stored closes nothing.
/// One the CLI says is logged out closes as before.
#[test]
fn a_login_replaced_by_an_api_key_closes_no_account() {
    let _state = sandbox_state_dir();
    for by_key in [true, false] {
        let tmp = TempDir::new(&format!("auth-api-key-{by_key}"));
        let mut p = read_once(&tmp);
        let (logged_in, method) = if by_key { ("true", "api_key") } else { ("false", "none") };
        p.cli_says(&format!(r#"{{"loggedIn":{logged_in},"authMethod":"{method}","loginExpiresAt":null}}"#));
        p.logout(1);
        for later in [300, 600, 900, 1_200] {
            p.pass(NOW + later, |_| panic!("nothing is in doubt"));
            if by_key {
                assert_ne!(p.held[0].auth, Auth::LoggedOut, "at +{later}");
                assert_eq!(p.held[0].status(), "allowed", "at +{later}");
            }
        }
        if !by_key {
            assert_eq!((p.held[0].status(), p.held[0].auth), ("auth_error", Auth::LoggedOut));
        }
    }
}

/// An account on an API key comes to the edge of closing every other
/// pass: the CLI is asked about it once an hour all the same, and the
/// log says it once per answer.
#[test]
fn an_api_key_account_asks_the_cli_once_an_hour() {
    let _state = sandbox_state_dir();
    crate::test_log::open();
    let tmp = TempDir::new("auth-api-key-hourly");
    let mut p = read_once(&tmp);
    p.cli_says(r#"{"loggedIn":true,"authMethod":"api_key","loginExpiresAt":null}"#);
    p.logout(1);
    for later in (300..3_600).step_by(300) {
        p.pass(NOW + later, |_| panic!("nothing is in doubt"));
        assert_eq!(p.held[0].status(), "allowed", "at +{later}");
    }
    assert_eq!(p.cli_asked(), 1, "eleven passes in the hour");
    for later in (3_600..7_200).step_by(300) {
        p.pass(NOW + later, |_| panic!("nothing is in doubt"));
        assert_eq!(p.held[0].status(), "allowed", "at +{later}");
    }
    assert_eq!(p.cli_asked(), 2, "and once in the next");
    let told = said().into_iter().filter(|(t, _)| t == "usage.auth.no_stored_login").count();
    assert_eq!(told, 2);
}
