//! A kimi marspot starts again on its own, not as a move: a cold
//! restore of the pane's session and a kept pane's new session keep the
//! mode the session recorded, or are not started.

use super::*;
use crate::plugins::cold_resume::{encode, LastSession};
use crate::plugins::handoff::history::tmp;
use crate::plugins::kimi::fixture;
use crate::plugins::kimi::pane::launch_in;

const SHELL: ProcId = ProcId { pid: i32::MAX, start_us: 7 };

fn set(mode: &str) -> String {
    format!("{{\"type\":\"permission.set_mode\",\"agentId\":\"main\",\"mode\":\"{mode}\",\"time\":1}}\n")
}

/// `start` from `from`: the line's end, or Err with the reason.
fn line(from: Restart, start: impl FnOnce() -> Option<pty_op::PtyCommand>) -> Result<String, String> {
    restart(from, start).map(|c| String::from_utf8(c.to_bytes().unwrap()).unwrap())
}

#[test]
fn a_cold_restore_resumes_kimi_in_the_mode_its_session_was_in_or_not_at_all() {
    let user = tmp("kimi-keep-cold");
    let home = user.join(".kimi-code-profile-2");
    std::fs::create_dir_all(&home).unwrap();
    let auto = "default_permission_mode = \"auto\"\n";
    let resumed = |rest: &str| format!(" kimi --session {}{rest}\r", fixture::ID);
    // the home's config.toml, the session's record (None: not found),
    // the end of the line typed or why none is
    let cases: Vec<(&str, Option<String>, Result<String, &str>)> = vec![
        (auto, Some(set("auto")), Ok(resumed(" --auto"))),
        (auto, Some(set("yolo")), Ok(resumed(" --yolo"))),
        // a session that set manual resumes in it, whatever the file says
        (auto, Some(set("manual")), Ok(resumed(""))),
        // one that set none takes the file's default: manual only
        (auto, Some(String::new()), Err("in auto mode, which asks less than this pane's mode, manual (none recorded)")),
        ("", Some(String::new()), Ok(resumed(""))),
        (auto, None, Err("cannot be read")),
    ];
    for (config, wire, want) in cases {
        std::fs::write(home.join("config.toml"), config).unwrap();
        let id = match &wire {
            Some(w) => {
                fixture::session(&home, fixture::ID, w, None);
                fixture::ID
            }
            None => "session_00000000-0000-0000-0000-000000000000",
        };
        let got = line(Restart::Session { home: &home, id }, || launch_in(&home, &user, Some(id)));
        match want {
            Ok(typed) => assert!(got.as_ref().is_ok_and(|g| g.ends_with(&typed)), "{config:?} {wire:?}: {got:?}"),
            Err(e) => assert!(got.as_ref().is_err_and(|g| g.contains(e)), "{config:?} {wire:?}: {got:?}"),
        }
    }
}

#[test]
fn a_kept_pane_starts_kimi_in_the_mode_its_last_session_was_in_or_not_at_all() {
    let user = tmp("kimi-keep-kept");
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", user.join("state"));
    let home = user.join(".kimi-code-profile-2");
    std::fs::create_dir_all(&home).unwrap();
    let auto = "default_permission_mode = \"auto\"\n";
    let state = marspot::paths::state_root().join("plugins/kimi");
    std::fs::create_dir_all(&state).unwrap();
    let row = LastSession { sid: 40, session: fixture::ID.into(), home: home.display().to_string(), cwd: None, model: None, shell: SHELL };
    std::fs::write(state.join(crate::plugins::cold_resume::FILE), encode(&[row])).unwrap();
    let start = || launch_in(&home, &user, None);
    let cases: [(&str, u64, &str, Result<&str, &str>); 6] = [
        (auto, 40, "yolo", Ok(" kimi --yolo\r")),
        (auto, 40, "auto", Ok(" kimi --auto\r")),
        (auto, 40, "manual", Err("in auto mode")),
        ("", 40, "manual", Ok(" kimi\r")),
        // a pane with no session known starts only where kimi starts in manual
        (auto, 41, "auto", Err("no earlier kimi session of this pane is known, so its permission mode is not; kimi here would start in auto mode")),
        ("", 41, "auto", Ok(" kimi\r")),
    ];
    for (config, sid, mode, want) in cases {
        std::fs::write(home.join("config.toml"), config).unwrap();
        fixture::session(&home, fixture::ID, &set(mode), None);
        let got = line(Restart::Pane(sid), start);
        match want {
            Ok(w) => assert!(got.as_ref().is_ok_and(|g| g.ends_with(w)), "{config:?} {sid} {mode}: {got:?}"),
            Err(e) => assert!(got.as_ref().is_err_and(|g| g.contains(e)), "{config:?} {sid} {mode}: {got:?}"),
        }
    }
}

/// The cold restore that is not made fails at once, its reason on the
/// card, every step of which the run has.
#[test]
fn a_restore_not_made_shows_why_on_its_card() {
    let user = tmp("kimi-keep-card");
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("HOME", &user).set("MARSPOT_STATE_DIR", user.join("state"));
    let home = user.join(".kimi-code-profile-2");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "default_permission_mode = \"auto\"\n").unwrap();
    fixture::session(&home, fixture::ID, "", None);
    let row = LastSession { sid: 42, session: fixture::ID.into(), home: home.display().to_string(), cwd: Some("/w/a".into()), model: None, shell: SHELL };
    let op = crate::plugins::cold_resume::restore_op(super::super::COLD, &row, SHELL).expect("an op");
    assert!(op.index_of("keep_mode").is_some() && op.index_of("resume").is_none(), "nothing is typed");
    assert!(crate::plugins::pty_op::card::unmapped(&op).is_empty());
    std::fs::write(home.join("config.toml"), "").unwrap();
    let op = crate::plugins::cold_resume::restore_op(super::super::COLD, &row, SHELL).expect("an op");
    assert!(op.index_of("keep_mode").is_none() && op.index_of("resume").is_some(), "a home starting in manual resumes it");
}
