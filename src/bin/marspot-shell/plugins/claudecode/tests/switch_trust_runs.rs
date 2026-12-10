//! Folder trust across a switch, on the fake pane: a stand-in claude
//! that reads its profile's `.claude.json` when it starts and asks the
//! trust question when that profile does not trust its folder.  Every
//! config here is a fixture under a temp directory.

use std::path::{Path, PathBuf};

use marspot::shell_proto::BusyEnd;

use super::*;
use crate::plugins::claudecode::switch_trust::{self, Before, config_of};
use crate::plugins::pty_op::OpOutcome;
use crate::plugins::pty_op::tests::quiet_tests::dialog_drive::{DialogRan, Question, run_dialogs};

const SHELL: i32 = 4200;
const CLAUDE: i32 = 4300;

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    dir: String,
}

impl Fixture {
    /// Profiles 4 and 6, with `trusting` trusting the project folder.
    fn new(tag: &str, trusting: &[u8]) -> Self {
        let root = std::env::temp_dir().join(format!("marspot-switch-trust-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let dir = root.join("work/muji");
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_str().unwrap().to_string();
        for p in [4u8, 6] {
            std::fs::create_dir_all(home.join(format!(".claude-profile-{p}"))).unwrap();
            let accepted = trusting.contains(&p);
            let text = format!(
                "{{\n  \"numStartups\": 12,\n  \"projects\": {{\n    \"/elsewhere\": {{\n      \"hasTrustDialogAccepted\": true\n    }},\n    \"{dir}\": {{\n      \"allowedTools\": [],\n      \"hasTrustDialogAccepted\": {accepted}\n    }}\n  }},\n  \"userID\": \"fixture\"\n}}\n"
            );
            std::fs::write(config_of(&home, p), text).unwrap();
        }
        Self { root, home, dir }
    }

    fn config(&self, p: u8) -> String {
        std::fs::read_to_string(config_of(&self.home, p)).unwrap()
    }

    fn op(&self, bypass: bool) -> pty_op::PtyOp {
        let op = profile_cycle_op(None, "u-1", true, 4, fid(4242), None, SHELL, Some(&self.dir), &known(), 1).expect("cycle");
        switch_trust::arm(op, Before { home: self.home.clone(), to: 4, dir: self.dir.clone(), bypass }, None)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn trust_question(dir: &str) -> Question {
    Question {
        text: format!(
            " Accessing workspace:\n\n {dir}\n\n Quick safety check: Is this a project you created or one you trust? (Like your own code, a well-known open source\n project, or work from your team). If not, take a moment to review what's in this folder first."
        ),
        options: vec!["1. Yes, I trust this folder".into(), "2. No, exit".into()],
        yes: 0,
        cursor: 0,
        stuck: false,
        deaf: false,
        linger: None,
        bytes: 1800,
        takes: 0,
        status: Vec::new(),
        appears: 0,
        yes_takes: 0,
        on_yes: None,
        foot: None,
    }
}

fn bypass_question() -> Question {
    Question {
        text: " WARNING: Claude Code running in Bypass Permissions mode\n\n By proceeding, you accept all responsibility for actions taken while running in Bypass Permissions mode.".into(),
        options: vec!["1. No, exit".into(), "2. Yes, I accept".into()],
        yes: 1,
        cursor: 0,
        stuck: false,
        deaf: false,
        linger: None,
        bytes: 1800,
        takes: 0,
        status: Vec::new(),
        appears: 0,
        yes_takes: 0,
        on_yes: None,
        foot: None,
    }
}

/// The stand-in: asks for trust unless profile 4's config trusts `dir`.
fn reads_config(home: PathBuf, dir: String) -> impl FnOnce() -> Vec<Question> {
    move || {
        let v = marspot_json::parse(&std::fs::read_to_string(config_of(&home, 4)).unwrap()).unwrap();
        let trusted = v.at(&["projects", &dir, "hasTrustDialogAccepted"]).and_then(marspot_json::Value::bool) == Some(true);
        if trusted { Vec::new() } else { vec![trust_question(&dir)] }
    }
}

fn reached_the_conversation(ran: &DialogRan) {
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
    assert_eq!((ran.open, ran.refused), (0, false), "{:?}", ran.logs);
}

/// The muji pane: moved to P4, which never opened the folder that P6
/// trusts.  The switch carries the trust over before claude starts, so
/// claude comes up on its conversation, and nothing else in P4's
/// config moves.  Without it the same switch stops at the question.
#[test]
fn switch_trust_a_restart_into_a_profile_without_trust_reaches_the_conversation() {
    let f = Fixture::new("carried", &[6]);
    let (before, six) = (f.config(4), f.config(6));
    let bare = profile_cycle_op(None, "u-1", true, 4, fid(4242), None, SHELL, Some(&f.dir), &known(), 1).unwrap();
    let stuck = run_dialogs(bare, CLAUDE, reads_config(f.home.clone(), f.dir.clone()));
    assert_eq!(stuck.open, 1, "the switch as it was stops at the trust question: {:?}", stuck.logs);
    assert!(matches!(stuck.outcome, Some(OpOutcome::TimedOut { label: "first_frame", .. })), "{:?}", stuck.outcome);

    let ran = run_dialogs(f.op(false), CLAUDE, reads_config(f.home.clone(), f.dir.clone()));
    reached_the_conversation(&ran);
    assert!(ran.keys.is_empty(), "nothing to answer: {:?}", ran.keys);
    let flipped = "\"allowedTools\": [],\n      \"hasTrustDialogAccepted\": true";
    assert_eq!(f.config(4), before.replace("\"allowedTools\": [],\n      \"hasTrustDialogAccepted\": false", flipped));
    assert!(f.config(4).contains(flipped));
    assert_eq!(f.config(6), six);
}

/// The key lost again (claude rewrote its config from memory): the
/// question is answered on screen, Enter on yes, once.
#[test]
fn switch_trust_a_lost_key_is_answered_on_screen() {
    let f = Fixture::new("screen", &[6]);
    let dir = f.dir.clone();
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![trust_question(&dir)]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, vec![b"\r".to_vec()], "{:?}", ran.logs);
    assert!(ran.logs.iter().any(|l| l.starts_with("cc.profile_cycle.answered ") && l.contains("trust")), "{:?}", ran.logs);
}

/// The switch left a dialog to the person: it ended failed at once with
/// `note`, not on a timeout; the pane was locked while it ran, and the
/// lock came off with the note for the card; nothing was pressed.
fn left_with_note(ran: &DialogRan, note: &[&str]) {
    let Some(OpOutcome::Failed { label: "first_frame", err, .. }) = &ran.outcome else {
        panic!("{:?} {:?}", ran.outcome, ran.logs);
    };
    let freed = ran.freed.as_ref().expect("the lock came off");
    assert_eq!(freed.end, BusyEnd::Failed, "{freed:?}");
    assert_eq!(&freed.detail, err);
    for want in note {
        assert!(err.contains(want), "{want} missing: {err}");
    }
    assert!(ran.locked, "the pane was locked while the switch ran");
    assert!(ran.keys.is_empty(), "{:?}", ran.keys);
    assert_eq!((ran.open, ran.refused), (1, false), "the dialog is still up, unanswered");
}

/// A folder no profile trusts is never trusted for the person: both
/// configs stay byte for byte, nothing is pressed, and the pane is
/// unlocked with a note naming the folder to trust by hand.
#[test]
fn switch_trust_a_folder_no_profile_trusts_is_never_trusted() {
    let f = Fixture::new("none", &[]);
    let (four, six) = (f.config(4), f.config(6));
    let ran = run_dialogs(f.op(false), CLAUDE, reads_config(f.home.clone(), f.dir.clone()));
    assert_eq!((f.config(4), f.config(6)), (four, six));
    left_with_note(&ran, &[f.dir.as_str(), "needs trusting by hand"]);
    assert_eq!(switch_trust::trusted_by(&f.home, 4, &f.dir), None);
}

/// A session's record and status line, in bypass mode or not.
fn session(f: &Fixture, mode: &str) -> (PathBuf, &'static str) {
    let config = f.root.join("before");
    std::fs::create_dir_all(config.join("projects/-work-muji")).unwrap();
    let line = format!("{{\"type\":\"user\",\"permissionMode\":\"{mode}\",\"message\":{{}}}}\n");
    std::fs::write(config.join("projects/-work-muji/u-1.jsonl"), line).unwrap();
    let screen = if mode == "bypassPermissions" { "> \n ⏵⏵ bypass permissions on (shift+tab to cycle)\n" } else { "> \n ⏵⏵ accept edits on (shift+tab to cycle)\n" };
    (config, screen)
}

/// A session that ran in bypass mode before the switch has the bypass
/// question confirmed after it: the cursor moved off "No, exit", then
/// Enter.
#[test]
fn switch_trust_a_session_in_bypass_has_the_bypass_dialog_answered() {
    let f = Fixture::new("bypass", &[4, 6]);
    let (config, screen) = session(&f, "bypassPermissions");
    let bypass = switch_trust::bypass_in(&config, "u-1", Some(screen));
    assert!(bypass);
    let ran = run_dialogs(f.op(bypass), CLAUDE, || vec![bypass_question()]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, vec![b"\x1b[B".to_vec(), b"\r".to_vec()], "{:?}", ran.logs);
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
}

/// A session not in bypass mode has the question left to the person,
/// with a note and the pane unlocked.  Either reading alone saying
/// bypass is not enough.
#[test]
fn switch_trust_a_session_not_in_bypass_leaves_the_bypass_dialog() {
    let f = Fixture::new("nobypass", &[4, 6]);
    let (config, screen) = session(&f, "acceptEdits");
    let bypass = switch_trust::bypass_in(&config, "u-1", Some(screen));
    assert!(!bypass);
    let other = Fixture::new("halfbypass", &[]);
    let (written, shown) = session(&other, "bypassPermissions");
    assert!(!switch_trust::bypass_in(&written, "u-1", Some(screen)), "the record says bypass, the screen does not");
    assert!(!switch_trust::bypass_in(&config, "u-1", Some(shown)), "the screen says bypass, the record does not");
    assert!(!switch_trust::bypass_in(&written, "u-1", None), "no screen read");
    let ran = run_dialogs(f.op(bypass), CLAUDE, || vec![bypass_question()]);
    left_with_note(&ran, &["bypass permissions mode needs confirming by hand"]);
}

/// Only the folder's own record counts.  Claude itself stops walking up
/// at the repository's root, so a profile trusting a directory above a
/// repository (the folder here is one) does not trust the folder: no
/// write, no key, and the note.
#[test]
fn switch_trust_a_directory_above_the_repository_does_not_count() {
    let f = Fixture::new("above", &[]);
    std::fs::create_dir_all(Path::new(&f.dir).join(".git")).unwrap();
    let parent = Path::new(&f.dir).parent().unwrap().to_str().unwrap().to_string();
    let text = format!("{{\"projects\":{{\"{parent}\":{{\"hasTrustDialogAccepted\":true}}}}}}");
    std::fs::write(config_of(&f.home, 6), text).unwrap();
    let (four, six) = (f.config(4), f.config(6));
    assert_eq!(switch_trust::trusted_by(&f.home, 4, &f.dir), None);
    let ran = run_dialogs(f.op(false), CLAUDE, reads_config(f.home.clone(), f.dir.clone()));
    assert_eq!((f.config(4), f.config(6)), (four, six));
    left_with_note(&ran, &[f.dir.as_str(), "needs trusting by hand"]);
}

/// A trusted folder, but the dialog asks about another one: no key.
#[test]
fn switch_trust_a_dialog_about_another_folder_is_left() {
    let f = Fixture::new("another", &[6]);
    let elsewhere = f.root.join("work/other");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let asked = elsewhere.to_str().unwrap().to_string();
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![trust_question(&asked)]);
    left_with_note(&ran, &["claude asks to trust", "other", "answer it in the pane"]);
}

/// A dialog whose cursor will not move is pressed at most as many times
/// as it has choices, then left with a note.
#[test]
fn switch_trust_arrow_keys_are_capped_at_the_choices() {
    let f = Fixture::new("stuck", &[4, 6]);
    let stuck = Question { stuck: true, ..bypass_question() };
    let ran = run_dialogs(f.op(true), CLAUDE, move || vec![stuck]);
    let Some(OpOutcome::Failed { err, .. }) = &ran.outcome else { panic!("{:?} {:?}", ran.outcome, ran.logs) };
    assert!(err.contains("does not reach yes"), "{err}");
    assert_eq!(ran.keys, vec![b"\x1b[B".to_vec(); 2], "{:?}", ran.logs);
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Failed));
}

/// The record's mode is the last one written, read from a tail that
/// starts mid-line; a record that cannot be found is not bypass.
#[test]
fn switch_trust_bypass_reads_the_last_mode_in_a_long_record() {
    let f = Fixture::new("tail", &[]);
    let (config, shown) = session(&f, "bypassPermissions");
    let record = config.join("projects/-work-muji/u-1.jsonl");
    let filler = format!("{{\"type\":\"assistant\",\"text\":\"{}\"}}\n", "x".repeat(1000));
    let early = "{\"type\":\"user\",\"permissionMode\":\"acceptEdits\"}\n";
    let late = "{\"type\":\"user\",\"permissionMode\":\"bypassPermissions\"}\n";
    // over 256 KB, so the tail read starts inside a line
    std::fs::write(&record, format!("{early}{}{late}{}", filler.repeat(300), filler.repeat(3))).unwrap();
    assert!(switch_trust::bypass_in(&config, "u-1", Some(shown)));
    std::fs::write(&record, format!("{late}{}{early}{}", filler.repeat(300), filler.repeat(3))).unwrap();
    assert!(!switch_trust::bypass_in(&config, "u-1", Some(shown)), "switched out of bypass since");
    std::fs::write(&record, format!("{late}{}", filler.repeat(300))).unwrap();
    assert!(!switch_trust::bypass_in(&config, "u-1", Some(shown)), "the only bypass mark is before the tail");
    assert!(!switch_trust::bypass_in(&config, "no-such-session", Some(shown)), "no record");
}

#[path = "switch_trust_bounds.rs"]
mod bounds;
#[path = "switch_account_copy.rs"]
mod account_copy;
#[path = "switch_account_copy_slow.rs"]
mod account_copy_slow;
#[path = "switch_account_recorded.rs"]
mod account_recorded;
