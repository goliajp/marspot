//! A session resumed under another account: claude 2.1.339 asks whether
//! to copy it to the account logged in now, then asks to confirm.  The
//! switch copies it, under the lock it holds, and never exits claude.

use super::*;

const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";
const ENTER: &[u8] = b"\r";

/// The first screen: the cursor starts on "Exit Claude Code".
fn owner_question(email: &str) -> Question {
    Question {
        text: format!("This session belongs to another account\n\n Started as    another account\n Logged in as  {email}"),
        options: vec!["Exit Claude Code".into(), "Change login".into(), format!("Copy to {email} and continue")],
        yes: 2,
        cursor: 0,
        ..trust_question("")
    }
}

/// The confirmation: the cursor starts on "Go Back".
fn copy_question(email: &str) -> Question {
    Question {
        text: format!(
            "Copy this session to {email}?\n\n Continuing this conversation in a new account shares its history,\n including the files that Claude read, with that account."
        ),
        options: vec!["Continue".into(), "Go Back".into()],
        yes: 0,
        cursor: 1,
        ..trust_question("")
    }
}

fn keys(want: &[&[u8]]) -> Vec<Vec<u8>> {
    want.iter().map(|k| k.to_vec()).collect()
}

fn answered(ran: &DialogRan, word: &str) -> usize {
    ran.logs.iter().filter(|l| l.starts_with("cc.profile_cycle.answered ") && l.contains(word)).count()
}

#[test]
fn switch_account_copy_a_session_of_another_account_is_copied_and_continued() {
    let f = Fixture::new("owner", &[4, 6]);
    for email in ["doracawl@golia.jp", "a.b+c@example.co.jp"] {
        let ran = run_dialogs(f.op(false), CLAUDE, move || vec![owner_question(email), copy_question(email)]);
        reached_the_conversation(&ran);
        assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
        assert!(ran.locked, "under the switch's lock");
        assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
        let copy = format!("account dialog toward \"Copy to {email} and continue\"");
        assert_eq!(answered(&ran, &copy), 3, "{:?}", ran.logs);
        assert_eq!(answered(&ran, "account-copy dialog toward \"Continue\""), 2, "{:?}", ran.logs);
    }
}

/// After the trust question, and with no folder known (only the account
/// dialogs are answered then).
#[test]
fn switch_account_copy_follows_a_trust_answer_and_needs_no_folder() {
    let f = Fixture::new("ownertrust", &[6]);
    let dir = f.dir.clone();
    let email = "doracawl@golia.jp";
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![trust_question(&dir), owner_question(email), copy_question(email)]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[ENTER, DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);

    let bare = || profile_cycle_op(None, "u-1", true, 4, fid(4242), None, SHELL, Some(&f.dir), &known(), 1).unwrap();
    let ran = run_dialogs(switch_trust::arm_unplaced(bare()), CLAUDE, move || vec![owner_question(email), copy_question(email)]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    let dir = f.dir.clone();
    let ran = run_dialogs(switch_trust::arm_unplaced(bare()), CLAUDE, move || vec![trust_question(&dir)]);
    assert!(ran.keys.is_empty(), "trust is not judged without the folder: {:?}", ran.keys);
}

/// Enter goes only with the cursor on the copy: a cursor that will not
/// move gets as many arrows as there are choices and no Enter, so the
/// "Exit Claude Code" it starts on is never chosen.
#[test]
fn switch_account_copy_never_presses_exit() {
    let f = Fixture::new("ownerstuck", &[4, 6]);
    let stuck = Question { stuck: true, ..owner_question("doracawl@golia.jp") };
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![stuck]);
    let Some(OpOutcome::Failed { err, .. }) = &ran.outcome else { panic!("{:?} {:?}", ran.outcome, ran.logs) };
    assert!(err.contains("does not reach yes") && err.contains("Copy to doracawl@golia.jp and continue"), "{err}");
    assert_eq!(ran.keys, keys(&[DOWN; 3]), "{:?}", ran.logs);
    assert!(!ran.refused, "claude was not exited");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Failed));

    let stuck = Question { stuck: true, ..copy_question("doracawl@golia.jp") };
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![owner_question("doracawl@golia.jp"), stuck]);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, UP]), "Go Back is never entered: {:?}", ran.logs);
    assert!(!ran.refused);
}
