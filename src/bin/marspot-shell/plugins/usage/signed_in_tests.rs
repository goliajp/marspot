use std::path::PathBuf;

use marspot_term::test_env::{EnvGuard, TempDir};

use super::fixture::{log_in, log_out};
use super::*;
use crate::plugins::handoff::{self, Pick as Row};
use crate::plugins::usage::for_helpers::{self, Credits, HELPER_HOURS, Limit, Pick, Want};

const ALL: [Agent; 4] = [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Kimi];

/// A throwaway home with profiles 9 and 10 of every agent, nobody
/// logged in to any.
fn home(tag: &str) -> (TempDir, EnvGuard) {
    let dir = TempDir::new(tag);
    let mut env = EnvGuard::new();
    env.set("HOME", dir.path()).set("MARSPOT_STATE_DIR", dir.join("state"));
    for a in ALL {
        for n in [10, 9] {
            std::fs::create_dir_all(profile(&dir, a, n)).unwrap();
        }
    }
    (dir, env)
}

fn profile(dir: &TempDir, a: Agent, n: u8) -> PathBuf {
    dir.join(format!("{}-profile-{n}", handoff::launch_flags::kind(a).home_name()))
}

fn numbers(v: Vec<(u8, PathBuf)>) -> Vec<u8> {
    v.into_iter().map(|(n, _)| n).collect()
}

/// The numbers of `to`'s rows in the hand-off menu of a pane on `from`.
fn offered(from: Agent, to: Agent) -> Vec<u8> {
    let rows = handoff::menu_rows(from).into_iter().filter_map(|r| match handoff::parse_tag(from, r.tag)? {
        Row::HandOff(t, n) if t == to => Some(n),
        _ => None,
    });
    rows.collect()
}

/// The numbers of the switch rows of a pane of `a` on `current`.
fn own(a: Agent, current: Option<u8>) -> Vec<u8> {
    let rows = handoff::own_rows(a, current).into_iter().filter_map(|r| match handoff::parse_tag(a, r.tag)? {
        Row::Profile(n) => Some(n),
        Row::HandOff(..) => None,
    });
    rows.collect()
}

/// A helper's pick; these tests write no usage feed, so a codex start
/// whose credits are held would be refused everywhere for that alone.
fn picked(a: Agent) -> Pick {
    for_helpers::pick_account(a, None, Want::new(Credits::Allowed, HELPER_HOURS, false))
}

fn number(p: &Pick) -> Option<u8> {
    match p {
        Pick::Account(acct) => Some(acct.number),
        Pick::NoAccount(_) => None,
    }
}

/// P10 has a directory and nobody logged in: no helper goes there, no
/// menu offers it; once its login is written it counts at once, and
/// nine comes before ten in every list.
#[test]
fn signed_in_a_profile_without_a_login_is_never_offered_or_picked_until_one_is_written() {
    let (dir, _env) = home("signed-in-ten");
    for a in ALL {
        log_in(a, &profile(&dir, a, 9), "nine");
    }
    for a in ALL {
        assert_eq!(numbers(handoff::profiles(a)), [9, 10], "{a:?}: both directories are there");
        assert_eq!(numbers(handoff::signed_in(a)), [9], "{a:?}");
        assert_eq!(own(a, Some(9)), [9], "{a:?}: P10 is not in the switch menu");
        for from in a.others() {
            assert_eq!(offered(from, a), [9], "{from:?} hands off to {a:?}");
        }
        for _ in 0..3 {
            assert_eq!(number(&picked(a)), Some(9), "{a:?}: a helper never starts on P10");
        }
    }
    // a pane already on P10 still shows where it is
    assert_eq!(own(Agent::Codex, Some(10)), [9, 10]);
    for a in ALL {
        log_in(a, &profile(&dir, a, 10), "ten");
        assert_eq!(numbers(handoff::signed_in(a)), [9, 10], "{a:?}: counted without a restart");
        assert_eq!(own(a, None), [9, 10], "{a:?}: 9 before 10");
        for from in a.others() {
            assert_eq!(offered(from, a), [9, 10]);
        }
        log_out(a, &profile(&dir, a, 9));
        assert_eq!(numbers(handoff::signed_in(a)), [10], "{a:?}: logged out of P9");
        assert_eq!(number(&picked(a)), Some(10), "{a:?}");
    }
}

/// With nobody logged in anywhere, a helper is refused and told to log
/// in, account by account.
#[test]
fn signed_in_with_no_login_a_helper_is_told_to_log_in_first() {
    let (_dir, _env) = home("signed-in-none");
    for a in ALL {
        let Pick::NoAccount(r) = picked(a) else { panic!("{a:?} picked an account nobody is logged in to") };
        let got: Vec<(u8, Limit)> = r.iter().map(|x| (x.number, x.limit)).collect();
        assert_eq!(got, [(9, Limit::Login), (10, Limit::Login)], "{a:?}");
        let text = for_helpers::no_account_text(a.key(), None, &r);
        assert!(text.contains("P10") && text.contains("log in first"), "{text}");
    }
}

/// Gemini's login may be in the keychain, and kimi may run on a key in
/// its config: the settings that chose that way count as a login; a
/// bare directory does not.
#[test]
fn signed_in_a_key_or_a_keychain_login_counts() {
    let (dir, _env) = home("signed-in-ways");
    let gemini = profile(&dir, Agent::Gemini, 9);
    assert_eq!(who(Agent::Gemini, &gemini), None);
    std::fs::create_dir_all(gemini::config_dir(&gemini)).unwrap();
    std::fs::write(gemini::config_dir(&gemini).join("settings.json"), "{}").unwrap();
    assert_eq!(who(Agent::Gemini, &gemini), None, "settings that chose nothing");
    std::fs::write(gemini::config_dir(&gemini).join("settings.json"), r#"{"security":{"auth":{"selectedType":"gemini-api-key"}}}"#).unwrap();
    assert_eq!(who(Agent::Gemini, &gemini), Some(String::new()));
    let kimi = profile(&dir, Agent::Kimi, 9);
    assert_eq!(who(Agent::Kimi, &kimi), None);
    std::fs::write(kimi.join("config.toml"), "api_key = \"k\"\n[services.\"search\"]\napi_key = \"k\"\n").unwrap();
    assert_eq!(who(Agent::Kimi, &kimi), None, "a key that is no provider's");
    std::fs::write(kimi.join("config.toml"), "[providers.\"own\"]\napi_key = \"k\"\n").unwrap();
    assert_eq!(who(Agent::Kimi, &kimi), Some(String::new()));
    // who is logged in is named where the login says
    for a in ALL {
        log_in(a, &profile(&dir, a, 10), "ten");
    }
    let named: Vec<Option<String>> = ALL.iter().map(|a| who(*a, &profile(&dir, *a, 10))).collect();
    assert_eq!(named, [Some("ten".into()), Some("ten".into()), Some("ten".into()), Some("ten".into())]);
}

/// Gemini profiles share one settings file: a Google login it names is
/// another profile's, so a fresh profile on it is not logged in until
/// its own record names an account.
#[test]
fn signed_in_a_fresh_gemini_profile_on_shared_settings_is_not_logged_in() {
    let (dir, _env) = home("signed-in-gemini-shared");
    let shared = dir.join(".gemini-shared/settings.json");
    std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
    std::fs::write(&shared, r#"{"security":{"auth":{"selectedType":"oauth-personal"}}}"#).unwrap();
    let nine = profile(&dir, Agent::Gemini, 9);
    let ten = profile(&dir, Agent::Gemini, 10);
    log_in(Agent::Gemini, &nine, "nine");
    for p in [&nine, &ten] {
        std::fs::create_dir_all(gemini::config_dir(p)).unwrap();
        std::os::unix::fs::symlink(&shared, gemini::config_dir(p).join("settings.json")).unwrap();
    }
    assert_eq!(who(Agent::Gemini, &nine), Some("nine".into()));
    assert_eq!(who(Agent::Gemini, &ten), None, "the shared settings name P9's way of logging in");
    assert_eq!(numbers(handoff::signed_in(Agent::Gemini)), [9]);
    // P9's record of its account, linked in, is not P10's own
    let record = gemini::config_dir(&ten).join("google_accounts.json");
    std::os::unix::fs::symlink(gemini::config_dir(&nine).join("google_accounts.json"), &record).unwrap();
    assert_eq!(who(Agent::Gemini, &ten), None);
    std::fs::remove_file(&record).unwrap();
    // its own record: the login itself is in the keychain
    std::fs::write(&record, r#"{"active":"ten","old":[]}"#).unwrap();
    assert_eq!(who(Agent::Gemini, &ten), Some("ten".into()));
    assert_eq!(numbers(handoff::signed_in(Agent::Gemini)), [9, 10]);
    // a key or Vertex chosen in the shared settings is every profile's
    std::fs::remove_file(&record).unwrap();
    for way in ["gemini-api-key", "vertex-ai"] {
        std::fs::write(&shared, format!(r#"{{"security":{{"auth":{{"selectedType":"{way}"}}}}}}"#)).unwrap();
        assert_eq!(who(Agent::Gemini, &ten), Some(String::new()), "{way}");
    }
}

/// Claude writes the account's address into `.claude.json` before the
/// login is finished: an address with no stored login is nobody logged
/// in, in the menus, for a helper and by `who`; it counts once the
/// login is stored.
#[test]
fn signed_in_a_claude_address_without_a_stored_login_is_not_signed_in() {
    let (dir, _env) = home("signed-in-claude-half");
    let (nine, ten) = (profile(&dir, Agent::Claude, 9), profile(&dir, Agent::Claude, 10));
    log_in(Agent::Claude, &nine, "nine");
    log_in(Agent::Claude, &ten, "ten");
    std::fs::remove_file(ten.join(".credentials.json")).unwrap();
    assert_eq!(who(Agent::Claude, &ten), None);
    assert_eq!(numbers(handoff::signed_in(Agent::Claude)), [9]);
    assert_eq!(own(Agent::Claude, None), [9]);
    assert_eq!(offered(Agent::Codex, Agent::Claude), [9]);
    assert_eq!(number(&picked(Agent::Claude)), Some(9));
    log_in(Agent::Claude, &ten, "ten");
    assert_eq!(who(Agent::Claude, &ten), Some("ten".into()));
    assert_eq!(numbers(handoff::signed_in(Agent::Claude)), [9, 10]);
}

/// A Claude profile whose `.claude.json` has no `oauthAccount` is not
/// logged in, whatever else the file holds; the same file written again
/// with one counts from the next question on.
#[test]
fn signed_in_a_claude_config_counts_only_with_its_oauth_account() {
    let (dir, _env) = home("signed-in-claude-oauth");
    let (nine, ten) = (profile(&dir, Agent::Claude, 9), profile(&dir, Agent::Claude, 10));
    log_in(Agent::Claude, &nine, "nine");
    log_in(Agent::Claude, &ten, "ten");
    std::fs::write(ten.join(".claude.json"), "{\n  \"numStartups\": 3,\n  \"userID\": \"abc\"\n}\n").unwrap();
    assert_eq!(who(Agent::Claude, &ten), None);
    assert_eq!(numbers(handoff::signed_in(Agent::Claude)), [9]);
    assert_eq!(own(Agent::Claude, Some(9)), [9]);
    assert_eq!(offered(Agent::Codex, Agent::Claude), [9]);
    for _ in 0..3 {
        assert_eq!(number(&picked(Agent::Claude)), Some(9));
    }
    let named = handoff::named(Agent::Claude, 10).expect_err("P10 is not logged in");
    assert!(named.contains("P10 is not logged in") && named.contains("log in first"), "{named}");
    log_in(Agent::Claude, &ten, "ten");
    assert_eq!(numbers(handoff::signed_in(Agent::Claude)), [9, 10]);
    assert_eq!(own(Agent::Claude, None), [9, 10]);
    assert_eq!(offered(Agent::Codex, Agent::Claude), [9, 10]);
    assert_eq!(handoff::named(Agent::Claude, 10), Ok(ten));
}

/// Accounts come and go while marspot runs: nine logged in, a tenth
/// whose login comes later, one from the middle removed, then twelve.
/// Every list follows at the next question, 9 before 10 before 11, and
/// a removed account is neither offered nor picked nor taken by number.
#[test]
fn signed_in_accounts_added_and_removed_are_followed_without_a_restart() {
    let (dir, _env) = home("signed-in-grow");
    let check = |a: Agent, want: &[u8], step: &str| {
        assert_eq!(numbers(handoff::signed_in(a)), want, "{a:?} {step}");
        assert_eq!(own(a, None), want, "{a:?} {step}: switch rows");
        for from in a.others() {
            assert_eq!(offered(from, a), want, "{from:?} hands off to {a:?} {step}");
        }
        for _ in 0..4 {
            let n = number(&picked(a));
            assert!(n.is_some_and(|n| want.contains(&n)), "{a:?} {step}: a helper went to {n:?}");
        }
    };
    for a in ALL {
        for n in 1..=9 {
            log_in(a, &profile(&dir, a, n), &format!("a{n}"));
        }
        check(a, &[1, 2, 3, 4, 5, 6, 7, 8, 9], "nine");
        log_in(a, &profile(&dir, a, 10), "a10");
        check(a, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], "ten");
        std::fs::remove_dir_all(profile(&dir, a, 5)).unwrap();
        check(a, &[1, 2, 3, 4, 6, 7, 8, 9, 10], "P5 removed");
        assert!(handoff::named(a, 5).expect_err("P5 is gone").contains("no account P5"), "{a:?}");
        for n in [11, 12] {
            log_in(a, &profile(&dir, a, n), &format!("a{n}"));
        }
        check(a, &[1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12], "twelve");
        assert_eq!(handoff::named(a, 12), Ok(profile(&dir, a, 12)), "{a:?}");
    }
}

/// Twelve accounts of every agent, logged in from 12 down to 1 so no
/// list comes out in order by accident.
fn twelve(tag: &str) -> (TempDir, EnvGuard) {
    let (dir, env) = home(tag);
    for a in ALL {
        for n in (1..=12).rev() {
            log_in(a, &profile(&dir, a, n), &format!("a{n}"));
        }
    }
    (dir, env)
}

const TWELVE: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

/// The rows of claude's badge menu on a pane on P3: the other eleven
/// accounts, 9 before 10.
#[test]
fn ten_after_nine_in_the_claude_badge_menu() {
    let (_dir, _env) = twelve("order-claude-badge");
    let menu = crate::plugins::claudecode::badge_menu_for(3, &handoff::signed_in_with(Agent::Claude, Some(3)));
    let rows: Vec<u8> = menu.iter().filter_map(|r| match handoff::parse_tag(Agent::Claude, r.tag)? {
        Row::Profile(n) => Some(n),
        Row::HandOff(..) => None,
    }).collect();
    assert_eq!(rows, TWELVE.into_iter().filter(|n| *n != 3).collect::<Vec<_>>());
}

/// The switch rows of a codex, gemini or kimi pane's badge menu.
#[test]
fn ten_after_nine_in_the_switch_rows() {
    let (_dir, _env) = twelve("order-switch-rows");
    for a in [Agent::Codex, Agent::Gemini, Agent::Kimi] {
        assert_eq!(own(a, Some(3)), TWELVE, "{a:?}");
    }
}

/// The hand-off rows every agent's badge menu offers, per agent.
#[test]
fn ten_after_nine_in_the_hand_off_menu() {
    let (_dir, _env) = twelve("order-hand-off");
    for from in ALL {
        for to in from.others() {
            assert_eq!(offered(from, to), TWELVE, "{from:?} to {to:?}");
        }
    }
}
