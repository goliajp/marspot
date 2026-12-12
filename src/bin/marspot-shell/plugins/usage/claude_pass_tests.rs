//! A whole usage pass over stand-in logins, a stand-in keychain and a
//! stand-in curl, written out as the feed: the text is pinned, so code
//! that moves keeps every byte of what readers get.

use super::super::feed::{self, Window};
use super::super::http;
use super::*;

const NOW: i64 = 1_794_290_114;

const BODY: &str = r#"{"limits":[
 {"kind":"session","percent":6,"severity":"normal","resets_at":"2026-11-15T08:20:00+00:00","scope":null,"is_active":false},
 {"kind":"weekly_all","percent":62,"severity":"normal","resets_at":"2026-11-19T05:00:00.123456Z","scope":null,"is_active":false},
 {"kind":"weekly_scoped","percent":82,"severity":"warning","resets_at":"2026-11-19T05:00:00+00:00",
  "scope":{"model":{"id":null,"display_name":"Fable"}},"is_active":true}],
 "spend":{"enabled":false,"percent":25,"used":{"amount_minor":5000,"currency":"USD","exponent":2},
  "limit":{"amount_minor":20000,"currency":"USD"}}}"#;

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let bin = dir.join(name);
    std::fs::write(&bin, body).unwrap();
    let mut p = std::fs::metadata(&bin).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut p, 0o755);
    std::fs::set_permissions(&bin, p).unwrap();
    bin
}

/// Account `n` logged in as `email` with token `tok-<n>`, ending at `ends`.
fn account(home: &Path, n: u8, email: &str, ends: Option<i64>) {
    let dir = home.join(format!(".claude-profile-{n}"));
    std::fs::create_dir_all(&dir).unwrap();
    let config = format!("{{\n  \"oauthAccount\": {{\n    \"accountUuid\": \"u-{n}\",\n    \"emailAddress\": \"{email}\"\n  }}\n}}\n");
    std::fs::write(dir.join(".claude.json"), config).unwrap();
    if let Some(ends) = ends {
        let login = format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-{n}","expiresAt":{},"rateLimitTier":"tier-{n}"}}}}"#, ends * 1000);
        std::fs::write(dir.join(".credentials.json"), login).unwrap();
    }
}

#[test]
fn a_claude_usage_pass_writes_the_same_feed_text() {
    let tmp = marspot_term::test_env::TempDir::new("usage-claude-pass-feed");
    let home = tmp.join("home");
    account(&home, 1, "one@x", Some(NOW + 3_600));
    account(&home, 2, "two@x", Some(NOW + 3_600));
    account(&home, 3, "three@x", Some(NOW - 60));
    account(&home, 4, "four@x", None);
    std::fs::write(tmp.join("body"), BODY).unwrap();
    let curl = format!(
        "#!/bin/sh\nc=$(cat)\ncase \"$c\" in\n\
         *'Bearer tok-1\"'*) printf 'HTTP/2 200 \\r\\n\\r\\n'; cat '{}'; printf '\\n200' ;;\n\
         *'Bearer tok-2\"'*) printf 'HTTP/1.1 429 Too Many Requests\\r\\nretry-after: 120\\r\\n\\r\\n{{}}\\n429' ;;\n\
         *) exit 7 ;;\nesac\n",
        tmp.join("body").display()
    );
    let curl = script(tmp.path(), "curl", &curl);
    let security = script(tmp.path(), "security", "#!/bin/sh\nexit 44\n");
    let held = vec![Account {
        name: "Claude 2".into(),
        email: "two@x".into(),
        seven_day: Some(Window::new(0.4, Some(NOW + 86_400), NOW - 600)),
        last_read: NOW - 600,
        ..Account::default()
    }];
    let waits = tmp.join("claude-waits.json");
    let (dirs, accounts) = http::with_curl(curl, || with_keychain(security, || read_usage(&home, &waits, held, &Clock::new(NOW), None)));
    assert_eq!(dirs.len(), 4);
    let text = feed::render(&accounts, NOW);
    assert_eq!(text, include_str!("fixtures/claude-pass-feed.json").trim_end());
    assert_eq!(std::fs::read_to_string(&waits).unwrap(), format!(r#"{{"two@x":{}}}"#, NOW + 120));
}

/// Accounts come and go while marspot runs.  Pass after pass, as the
/// collector runs them, what the accounts panel lists (the feed as the
/// core reads it, made into cards) and what the badge menu of a pane
/// on P1 offers follow the profiles under `$HOME`: a new directory with
/// nobody logged in to it shows nowhere, it shows once its login is
/// written, a removed one is gone at the next pass, and 9 comes before
/// 10, 11 and 12.
#[test]
fn the_accounts_panel_and_the_badge_menu_follow_profiles_added_and_removed() {
    let tmp = marspot_term::test_env::TempDir::new("usage-claude-pass-grow");
    let home = tmp.join("home");
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", tmp.join("state"));
    std::fs::write(tmp.join("body"), BODY).unwrap();
    let curl = format!("#!/bin/sh\ncat >/dev/null\nprintf 'HTTP/2 200 \\r\\n\\r\\n'; cat '{}'; printf '\\n200'\n", tmp.join("body").display());
    let curl = script(tmp.path(), "curl", &curl);
    let security = script(tmp.path(), "security", "#!/bin/sh\nexit 44\n");
    let waits = tmp.join("claude-waits.json");
    let feed_path = tmp.join("claude-usage.json");
    let log_in = |n: u8| account(&home, n, &format!("acct{n}@example.jp"), Some(NOW + 3_600));
    let mut held = Vec::new();
    let mut check = |want: &[u8], step: &str| {
        let (_, accounts) = http::with_curl(curl.clone(), || with_keychain(security.clone(), || read_usage(&home, &waits, std::mem::take(&mut held), &Clock::new(NOW), None)));
        // written as the collector writes it, read as the core reads it
        super::super::write("claude", &feed_path, &accounts, NOW);
        let usage = marspot::cc_usage::read_at(&feed_path).expect("a feed the panel reads");
        let cards = marspot::ui::components::cc_usage_rows::account_cards(Some(&usage), None, NOW, |_, _, _| Vec::new());
        let listed: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
        assert_eq!(listed, want.iter().map(|n| format!("Claude {n}")).collect::<Vec<_>>(), "panel, {step}");
        let emails: Vec<String> = cards.iter().map(|c| c.email.clone()).collect();
        assert_eq!(emails, want.iter().map(|n| format!("acct{n}@example.jp")).collect::<Vec<_>>(), "panel, {step}");
        let agent = crate::plugins::handoff::Agent::Claude;
        let menu = crate::plugins::claudecode::badge_menu_for(1, &crate::plugins::handoff::signed_in_with(agent, Some(1)));
        let offered: Vec<u8> = menu.iter().filter_map(|r| match crate::plugins::handoff::parse_tag(agent, r.tag)? {
            crate::plugins::handoff::Pick::Profile(n) => Some(n),
            crate::plugins::handoff::Pick::HandOff(..) => None,
        }).collect();
        assert_eq!(offered, want.iter().copied().filter(|n| *n != 1).collect::<Vec<_>>(), "badge menu, {step}");
        held = accounts;
    };
    for n in 1..=9 {
        log_in(n);
    }
    check(&[1, 2, 3, 4, 5, 6, 7, 8, 9], "nine");
    std::fs::create_dir_all(home.join(".claude-profile-10")).unwrap();
    check(&[1, 2, 3, 4, 5, 6, 7, 8, 9], "P10 made, nobody logged in");
    log_in(10);
    check(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], "P10 logged in");
    std::fs::remove_dir_all(home.join(".claude-profile-5")).unwrap();
    check(&[1, 2, 3, 4, 6, 7, 8, 9, 10], "P5 removed");
    log_in(12);
    log_in(11);
    check(&[1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12], "twelve");
}
