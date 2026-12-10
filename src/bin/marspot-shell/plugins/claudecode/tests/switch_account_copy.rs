//! A session resumed under another account: claude 2.1.339 asks whether
//! to copy it to the account logged in now, then asks to confirm.  The
//! switch copies it, under the lock it holds, and never exits claude.

use super::*;

pub(super) const DOWN: &[u8] = b"\x1b[B";
pub(super) const UP: &[u8] = b"\x1b[A";
pub(super) const ENTER: &[u8] = b"\r";

/// The first screen: the cursor starts on "Exit Claude Code".
pub(super) fn owner_question(email: &str) -> Question {
    Question {
        text: format!("This session belongs to another account\n\n Started as    another account\n Logged in as  {email}"),
        options: vec!["Exit Claude Code".into(), "Change login".into(), format!("Copy to {email} and continue")],
        yes: 2,
        cursor: 0,
        ..trust_question("")
    }
}

/// The confirmation: the cursor starts on "Go Back".
pub(super) fn copy_question(email: &str) -> Question {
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

pub(super) fn keys(want: &[&[u8]]) -> Vec<Vec<u8>> {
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
/// dialogs are answered then; a trust one ends the switch).
#[test]
fn switch_account_copy_follows_a_trust_answer_and_needs_no_folder() {
    let f = Fixture::new("ownertrust", &[6]);
    let dir = f.dir.clone();
    let email = "doracawl@golia.jp";
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![trust_question(&dir), owner_question(email), copy_question(email)]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[ENTER, DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);

    let bare = || profile_cycle_op(None, "u-1", true, 4, fid(4242), None, SHELL, Some(&f.dir), &known(), 1).unwrap();
    let ran = run_dialogs(switch_trust::arm_unplaced(bare(), None), CLAUDE, move || vec![owner_question(email), copy_question(email)]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    let dir = f.dir.clone();
    let ran = run_dialogs(switch_trust::arm_unplaced(bare(), None), CLAUDE, move || vec![trust_question(&dir)]);
    assert!(ran.keys.is_empty(), "trust is not judged without the folder: {:?}", ran.keys);
    let Some(OpOutcome::Failed { err, .. }) = &ran.outcome else { panic!("{:?} {:?}", ran.outcome, ran.logs) };
    assert!(err.contains("the folder is not known; answer the trust dialog in the pane"), "{err}");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Failed));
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

/// The confirmation with its third choice, the cursor on that one: the
/// arrows go to plain "Continue", never Enter on "don't ask again".
#[test]
fn switch_account_copy_enters_plain_continue_not_dont_ask_again() {
    let f = Fixture::new("ownerthree", &[4, 6]);
    let email = "doracawl@golia.jp";
    let three = Question {
        options: vec!["Continue".into(), format!("Continue, and don't ask again for {email}"), "Go Back".into()],
        cursor: 1,
        ..copy_question(email)
    };
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![owner_question(email), three]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    assert!(!ran.refused);
}

/// At 80 columns a long account wraps the copy choice onto two rows: its
/// choices are not all read, so nothing is pressed and the pane is
/// handed back at once with a note.
#[test]
fn switch_account_copy_a_wrapped_choice_is_left_to_the_person() {
    let f = Fixture::new("ownerwrap", &[4, 6]);
    let email = "someone.with.a.rather.long.name@subsidiary.example-company.co.jp";
    let wrapped = Question {
        options: vec!["Exit Claude Code".into(), "Change login".into(), format!("Copy to {email}"), "and continue".into()],
        ..owner_question(email)
    };
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![wrapped]);
    assert!(ran.keys.is_empty(), "{:?}", ran.logs);
    let Some(OpOutcome::Failed { err, .. }) = &ran.outcome else { panic!("{:?} {:?}", ran.outcome, ran.logs) };
    assert!(err.contains("which account this session continues as"), "{err}");
    assert!(!ran.refused);
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Failed));
}

/// A resumed conversation that quotes both dialogs, its input box under
/// them: no key, and no note.
#[test]
fn switch_account_copy_a_quote_above_the_input_box_is_no_dialog() {
    let quoted = "⏺ the switch now answers\n\n  This session belongs to another account\n\n  Exit Claude Code\n  Change login\n  Copy to x@y and continue\n\n  Copy this session to x@y?\n\n  Continue\n  Go Back\n\n Enter to confirm · Esc to cancel\n────────────\n❯ Continue\n  Go Back\n────────────\n";
    for dir in [None, Some(PathBuf::from("/"))] {
        let answers = switch_trust::answers(dir, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)), false, None);
        for since in [None, Some(std::time::Duration::from_secs(5))] {
            assert_eq!(answers(quoted, since), crate::plugins::pty_op::answer::Answer::Nothing);
        }
    }
}
