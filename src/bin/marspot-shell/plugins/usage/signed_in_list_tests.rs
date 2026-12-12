use std::path::{Path, PathBuf};
use std::process::Command;

use marspot_term::test_env::{built_binary, EnvGuard, TempDir};

use super::super::login_read::signed_in::fixture::{log_in, log_out};
use super::*;

/// A home with claude profiles 1 and 2, codex 1, 3 and 12, gemini's
/// default home only and kimi profile 4; logged in on claude 2, codex 1,
/// codex 12 (a key, naming nobody), gemini's default and kimi 4.
fn layout(dir: &TempDir) -> PathBuf {
    let home = dir.join("home");
    for d in [".claude-profile-1", ".claude-profile-2", ".codex-profile-1", ".codex-profile-3", ".codex-profile-12", ".gemini", ".kimi-code-profile-4"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    log_in(Agent::Claude, &home.join(".claude-profile-2"), "two@example.invalid");
    log_in(Agent::Codex, &home.join(".codex-profile-1"), "acct-one");
    log_in(Agent::Codex, &home.join(".codex-profile-3"), "acct-three");
    log_out(Agent::Codex, &home.join(".codex-profile-3"));
    std::fs::write(home.join(".codex-profile-12/auth.json"), r#"{"OPENAI_API_KEY":"none"}"#).unwrap();
    // a tab, escaped in the json the fixture writes
    log_in(Agent::Gemini, &home, "g\\tone");
    log_in(Agent::Kimi, &home.join(".kimi-code-profile-4"), "kimi-four");
    home
}

#[test]
fn signed_in_lists_by_the_rule_accounts_are_offered_by() {
    let dir = TempDir::new("signed-in-list");
    let home = layout(&dir);
    let h = home.display();
    let want = vec![
        format!("claude\t2\ttwo@example.invalid\t{h}/.claude-profile-2"),
        format!("codex\t1\tacct-one\t{h}/.codex-profile-1"),
        format!("codex\t12\t-\t{h}/.codex-profile-12"),
        format!("gemini\t0\tg?one\t{h}"),
        format!("kimi\t4\tkimi-four\t{h}/.kimi-code-profile-4"),
    ];
    assert_eq!(lines(&home), want);

    // the same accounts the menus and the helper picker take
    let mut env = EnvGuard::new();
    env.set("HOME", &home);
    let listed: Vec<(String, u8)> = AGENTS.iter().flat_map(|a| handoff::signed_in(*a).into_iter().map(|(n, _)| (a.key().to_string(), n))).collect();
    let printed: Vec<(String, u8)> = want.iter().map(|l| { let f: Vec<&str> = l.split('\t').collect(); (f[0].into(), f[1].parse().unwrap()) }).collect();
    assert_eq!(listed, printed);
}

#[test]
fn signed_in_lists_nothing_where_nobody_logged_in() {
    let dir = TempDir::new("signed-in-none");
    std::fs::create_dir_all(dir.join(".claude-profile-1")).unwrap();
    std::fs::create_dir_all(dir.join(".codex-profile-1")).unwrap();
    assert_eq!(lines(dir.path()), Vec::<String>::new());
}

/// Every path under `dir` with its size and modification time.
fn tree(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                todo.push(e.path());
            }
            out.push((e.path(), m.len(), m.modified().unwrap()));
        }
    }
    out.sort();
    out
}

/// The flag prints the list and leaves: no state directory, no log, no
/// lock, nothing written in the home, even with the launch redirect on.
#[test]
fn signed_in_flag_exits_without_side_effects() {
    let dir = TempDir::new("signed-in-flag");
    let home = layout(&dir);
    let state = dir.join("state");
    let before = tree(dir.path());
    let out = Command::new(built_binary("marspot-shell"))
        .arg("--signed-in")
        .env("HOME", &home)
        .env("MARSPOT_STATE_DIR", &state)
        .env("MARSPOT_REDIRECT", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "");
    let printed: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect();
    assert_eq!(printed, lines(&home));
    assert!(!state.exists(), "the flag made the state directory");
    assert_eq!(tree(dir.path()), before);
}

/// `--signed-in` lists each agent's accounts 9 before 10.
#[test]
fn ten_after_nine_in_the_signed_in_list() {
    let dir = TempDir::new("signed-in-twelve");
    let home = dir.join("home");
    for a in AGENTS {
        for n in (1..=12).rev() {
            let name = format!("{}-profile-{n}", crate::plugins::handoff::launch_flags::kind(a).home_name());
            log_in(a, &home.join(name), &format!("a{n}"));
        }
    }
    let listed: Vec<(String, u8)> = lines(&home).iter().map(|l| { let f: Vec<&str> = l.split('\t').collect(); (f[0].to_string(), f[1].parse().unwrap()) }).collect();
    let want: Vec<(String, u8)> = AGENTS.iter().flat_map(|a| (1..=12).map(|n| (a.key().to_string(), n))).collect();
    assert_eq!(listed, want);
}
