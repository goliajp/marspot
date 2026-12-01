use marspot_term::test_env::TempDir;

use super::super::feed::{Account, ReadState};
use super::super::login::Login;
use super::*;

/// 2026-11-27 17:20 UTC.
const NOW: i64 = 1_795_800_000;
const DAY: i64 = 86_400;

fn ends(name: &str, at: i64) -> Account {
    Account { name: name.into(), login: Login { expires_at: Some(at), logged_in: Some(true), ..Login::default() }, ..Account::default() }
}

fn renewed(name: &str, days_ago: i64) -> Account {
    let login = Login { last_refresh: Some(NOW - days_ago * DAY), logged_in: Some(true), ..Login::default() };
    Account { name: name.into(), login, ..Account::default() }
}

/// Stand-in profiles: one login ending in two days, one ended, a codex
/// login not renewed for a month, one whose renewal was refused, and
/// logins with nothing to say.
fn accounts(claude_6_at: i64) -> (Vec<Account>, Vec<Account>, Vec<Account>, Vec<Account>) {
    let claude = vec![ends("Claude 6", claude_6_at), ends("Claude 7", NOW - 60), ends("Claude 8", NOW + 20 * DAY)];
    let refused = Account { read: ReadState::AuthFailed, ..renewed("Codex 3", 1) };
    let codex = vec![renewed("Codex 2", 30), refused, renewed("Codex 1", 2)];
    let kimi = vec![ends("Kimi 1", NOW + 25 * DAY)];
    let gemini = vec![Account { name: "Gemini 3".into(), ..Account::default() }];
    (claude, codex, kimi, gemini)
}

fn pass(told: &mut Told, claude_6_at: i64) {
    let (claude, codex, kimi, gemini) = accounts(claude_6_at);
    told.pass(&[&claude, &codex, &kimi, &gemini], NOW);
}

#[test]
fn a_badge_takes_the_tone_of_its_profiles_login() {
    let dir = TempDir::new("login-tone-badge");
    take_notices();
    pass(&mut Told::load(dir.join("login-told.json")), NOW + 2 * DAY);
    let tone = |plugin: &str, text: &str| marspot::shell_proto::badge_tone(&badge(plugin, text)).0;
    assert_eq!(tone("claudecode", "P6@fable·max"), 1, "ends in two days");
    assert_eq!(tone("claudecode", "P7 3ad170c8"), 2, "ended");
    assert_eq!(tone("claudecode", "P8@opus"), 0, "ends in twenty days");
    assert_eq!(tone("codex", "P2@gpt6a·high"), 2, "a month without a renewal");
    assert_eq!(tone("codex", "P3@gpt6a"), 2, "renewal refused");
    assert_eq!(tone("codex", "P1@gpt6a"), 0);
    assert_eq!(tone("kimi", "P1@k3"), 0);
    assert_eq!(tone("gemini", "P3@gem3p"), 0, "nothing known is nothing shown");
    assert_eq!(tone("codex", "P6@gpt6a"), 0, "the tone is the agent's own account's");
    for plain in ["P6x@opus", "fable", "", "P@opus"] {
        assert_eq!(badge("claudecode", plain), plain, "{plain:?} names no profile");
    }
    assert_eq!(badge("claudecode", "P6@fable"), "\u{11}P6@fable");
}

#[test]
fn each_account_is_told_once_per_step_up_and_a_restart_does_not_tell_again() {
    let dir = TempDir::new("login-tone-told");
    let path = dir.join("login-told.json");
    take_notices();
    let mut told = Told::load(path.clone());
    pass(&mut told, NOW + 2 * DAY);
    let said = take_notices();
    assert_eq!(said.len(), 4, "{said:#?}");
    assert!(said.iter().any(|s| s.starts_with("Claude 6: log in again by ")), "{said:#?}");
    assert!(said.contains(&"Claude 7: login expired, log in again".to_string()), "{said:#?}");
    assert!(said.contains(&"Codex 2: not renewed for 30 days".to_string()), "{said:#?}");
    assert!(said.contains(&"Codex 3: login refused, log in again".to_string()), "{said:#?}");

    pass(&mut told, NOW + 2 * DAY);
    assert!(take_notices().is_empty(), "nothing new to say");
    let mut restarted = Told::load(path.clone());
    pass(&mut restarted, NOW + 2 * DAY);
    assert!(take_notices().is_empty(), "a restart remembers what was told");

    // a day left: more urgent, told again
    pass(&mut restarted, NOW + DAY / 2);
    assert_eq!(take_notices().len(), 1);
    // logged in again, then running out again
    pass(&mut restarted, NOW + 20 * DAY);
    assert!(take_notices().is_empty());
    pass(&mut restarted, NOW + 2 * DAY);
    assert_eq!(take_notices().len(), 1, "told again after it needed nobody");
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(kept.contains(r#""Claude 6":1"#) && !kept.contains("Claude 8"), "{kept}");
}

/// A login caught half written reads as nothing known: what it was told
/// stays, and the next good read does not tell it again.
#[test]
fn a_login_that_cannot_be_read_keeps_what_it_was_told() {
    let dir = TempDir::new("login-tone-unknown");
    take_notices();
    let mut told = Told::load(dir.join("login-told.json"));
    let soon = [ends("Claude 6", NOW + 2 * DAY)];
    told.pass(&[&soon], NOW);
    assert_eq!(take_notices().len(), 1);
    let unread = [Account { name: "Claude 6".into(), ..Account::default() }];
    told.pass(&[&unread], NOW);
    told.pass(&[&soon], NOW);
    assert!(take_notices().is_empty(), "told once already");
    told.pass(&[&[ends("Claude 6", NOW + 20 * DAY)]], NOW);
    told.pass(&[&soon], NOW);
    assert_eq!(take_notices().len(), 1, "known to need nobody in between, so told again");
}
