//! Folder trust across a switch, on the fake pane: a stand-in claude
//! that reads its profile's `.claude.json` when it starts and asks the
//! trust question when that profile does not trust its folder.  Every
//! config here is a fixture under a temp directory.

use std::path::{Path, PathBuf};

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
        switch_trust::arm(op, Before { home: self.home.clone(), to: 4, dir: self.dir.clone(), bypass })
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
    }
}

fn bypass_question() -> Question {
    Question {
        text: " WARNING: Claude Code running in Bypass Permissions mode\n\n By proceeding, you accept all responsibility for actions taken while running in Bypass Permissions mode.".into(),
        options: vec!["1. No, exit".into(), "2. Yes, I accept".into()],
        yes: 1,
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

/// A folder no profile trusts is never trusted for the person: the
/// config is left byte for byte and the question stays on screen.
#[test]
fn switch_trust_a_folder_no_profile_trusts_is_never_trusted() {
    let f = Fixture::new("none", &[]);
    let (four, six) = (f.config(4), f.config(6));
    let ran = run_dialogs(f.op(true), CLAUDE, reads_config(f.home.clone(), f.dir.clone()));
    assert_eq!((f.config(4), f.config(6)), (four, six));
    assert!(ran.keys.is_empty(), "{:?}", ran.keys);
    assert_eq!(ran.open, 1);
    assert!(!matches!(ran.outcome, Some(OpOutcome::Done)), "{:?}", ran.outcome);
    assert_eq!(switch_trust::trusted_by(&f.home, 4, Path::new(&f.dir)), None);
}

/// Bypass mode is confirmed only for a session that ran in it: the
/// cursor is moved off "No, exit" first.  Otherwise it is left alone.
#[test]
fn switch_trust_bypass_is_answered_only_for_a_session_that_ran_in_it() {
    let f = Fixture::new("bypass", &[4, 6]);
    let ran = run_dialogs(f.op(true), CLAUDE, || vec![bypass_question()]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, vec![b"\x1b[B".to_vec(), b"\r".to_vec()], "{:?}", ran.logs);

    let ran = run_dialogs(f.op(false), CLAUDE, || vec![bypass_question()]);
    assert!(ran.keys.is_empty(), "{:?}", ran.keys);
    assert_eq!((ran.open, ran.refused), (1, false));
}

/// Trust in a directory above counts as trust in the folder.
#[test]
fn switch_trust_a_directory_above_counts() {
    let f = Fixture::new("above", &[]);
    let parent = Path::new(&f.dir).parent().unwrap().to_str().unwrap().to_string();
    let text = format!("{{\"projects\":{{\"{parent}\":{{\"hasTrustDialogAccepted\":true}}}}}}");
    std::fs::write(config_of(&f.home, 6), text).unwrap();
    assert_eq!(switch_trust::trusted_by(&f.home, 4, Path::new(&f.dir)), Some(6));
}
