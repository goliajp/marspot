//! Codex homes read through a stand-in app-server.

use super::*;

/// A codex home whose app-server prints what `said` holds.
pub(super) fn codex_home(home: &Path) -> PathBuf {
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

pub(super) fn codex_login(codex: &Path, refreshed: &str) {
    let login = format!(r#"{{"tokens":{{"refresh_token":"made-up"}},"last_refresh":"{refreshed}"}}"#);
    std::fs::write(codex.join("auth.json"), login).unwrap();
}

pub(super) const CODEX_READ: &str = concat!(
    r#"{"id":"acct","result":{"account":{"email":"cx@example","planType":"pro"}}}"#,
    "\n",
    r#"{"id":"rl","result":{"rateLimits":{"primary":{"usedPercent":20,"windowDurationMins":10080,"resetsAt":1794700000}}}}"#,
    "\n",
);
pub(super) const CODEX_REFUSED: &str = concat!(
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
