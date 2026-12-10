//! The account dialogs as claude drew them in real switches, replayed on
//! the fake pane.  Pane 481 on 2026-12-10 got the account question at
//! the foot of a full screen, its confirm line right under the last
//! choice; the switch read the confirm line as a fourth choice, left
//! the question to the person and ended "Failed at first_frame".

use super::account_copy::{DOWN, ENTER, UP, copy_question, keys};
use super::*;
use crate::plugins::helpers::tests_owner::{RECORDED_COPY, RECORDED_OWNER_AT_FOOT};

/// `screen`, a recorded dialog, as the fake program draws it: the rows
/// above its choices, the choices, and the rows under them as recorded;
/// the cursor starts on choice `cursor`.
fn recorded(screen: &str, yes: usize, cursor: usize) -> Question {
    let rows: Vec<&str> = screen.lines().collect();
    let at = rows.iter().position(|r| r.contains('❯')).unwrap();
    let start = rows[..at].iter().rposition(|r| r.trim().is_empty()).unwrap() + 1;
    let ends = |r: &&str| r.trim().is_empty() || r.trim_start().starts_with("enter to confirm");
    let end = start + rows[start..].iter().position(ends).unwrap();
    let options = rows[start..end].iter().map(|r| r.trim().trim_start_matches('❯').trim().to_string()).collect();
    let foot = rows[end..].iter().map(|r| format!("{r}\n")).collect();
    Question { text: rows[..start - 1].join("\n"), options, yes, cursor, foot: Some(foot), ..copy_question("") }
}

/// Pane 481's question, the cursor on choice `cursor`.
pub(super) fn recorded_owner(cursor: usize) -> Question {
    recorded(RECORDED_OWNER_AT_FOOT, 2, cursor)
}

/// Pane 437's confirmation, the cursor on "Go Back" as claude puts it.
pub(super) fn recorded_copy() -> Question {
    recorded(RECORDED_COPY, 0, 1)
}

fn no_note(ran: &DialogRan) {
    assert!(!ran.logs.iter().any(|l| l.contains("answer it in the pane")), "{:?}", ran.logs);
}

#[test]
fn switch_account_recorded_question_at_the_foot_of_the_screen_is_answered() {
    let f = Fixture::new("recfoot", &[4, 6]);
    let ran = run_dialogs(f.op(false), CLAUDE, || vec![recorded_owner(0), recorded_copy()]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    assert!(ran.locked, "under the switch's lock");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
    let toward = "account dialog toward \"Copy to golia@golia.jp and continue\"";
    assert_eq!(ran.logs.iter().filter(|l| l.contains(toward)).count(), 3, "{:?}", ran.logs);
    no_note(&ran);
}

/// The cursor on another choice than the copy is moved to it, and Enter
/// goes in only there; on the copy already, Enter goes in at once.
#[test]
fn switch_account_recorded_cursor_off_the_copy_is_moved_onto_it() {
    let f = Fixture::new("recmove", &[4, 6]);
    for (cursor, want) in [(1, keys(&[DOWN, ENTER, UP, ENTER])), (2, keys(&[ENTER, UP, ENTER]))] {
        let ran = run_dialogs(f.op(false), CLAUDE, move || vec![recorded_owner(cursor), recorded_copy()]);
        reached_the_conversation(&ran);
        assert_eq!(ran.keys, want, "cursor {cursor}: {:?}", ran.logs);
        assert!(!ran.refused, "claude was not exited");
        no_note(&ran);
    }
    let on_continue = Question { cursor: 0, ..recorded_copy() };
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![recorded_owner(0), on_continue]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, ENTER]), "{:?}", ran.logs);
}

/// The confirmation at the foot of a full screen too.
#[test]
fn switch_account_recorded_copy_at_the_foot_of_the_screen_is_answered() {
    let f = Fixture::new("reccopyfoot", &[4, 6]);
    let tight = RECORDED_COPY.replace("Go Back\n\n\n", "Go Back\n");
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![recorded_owner(0), recorded(&tight, 0, 1)]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    no_note(&ran);
}
