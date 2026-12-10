//! claude 2.1.339's question on resuming a session another account
//! started, and the confirmation of its copy, read as recorded; a
//! helper leaves both to the person.

use std::path::Path;

use marspot_peer::control::AgentKind::Claude;

use super::dialogs::{Ask, Dialog, Look, Press, account_question, look};
use super::tests_passing::helper;

/// The first screen as recorded, the cursor on choice `cursor`.
fn owner(email: &str, cursor: usize) -> String {
    let copy = format!("Copy to {email} and continue");
    let options = ["Exit Claude Code", "Change login", copy.as_str()];
    let rows: Vec<String> = options.iter().enumerate().map(|(i, o)| format!("{} {o}", if i == cursor { '❯' } else { ' ' })).collect();
    format!(
        "This session belongs to another account\n\nStarted as    another account\nLogged in as  {email}\n\n{}\n\nEnter to confirm · Esc to exit\n",
        rows.join("\n")
    )
}

/// The confirmation as recorded, the cursor on choice `cursor`.
fn sure(email: &str, cursor: usize) -> String {
    let rows: Vec<String> = ["Continue", "Go Back"].iter().enumerate().map(|(i, o)| format!("  {} {o}", if i == cursor { '❯' } else { ' ' })).collect();
    format!(
        "Copy this session to {email}?\n\nContinuing this conversation in a new account shares its history,\nincluding the files that Claude read, with that account.\n\n{}\n\nEnter to confirm · Esc to go back\n",
        rows.join("\n")
    )
}

fn asked(screen: &str) -> Dialog {
    match look(Claude, screen, None) {
        Look::Ask(d) => d,
        other => panic!("{other:?} for\n{screen}"),
    }
}

const EMAILS: [&str; 3] = ["doracawl@golia.jp", "a.b+c@example.co.jp", "x@y"];

#[test]
fn helpers_owner_screen_moves_down_to_the_copy_and_enters_there_only() {
    for email in EMAILS {
        for (cursor, press) in [(0, Press::Down), (1, Press::Down), (2, Press::Enter)] {
            let d = asked(&owner(email, cursor));
            assert_eq!((d.ask, d.cursor, d.yes, d.press()), (Ask::Owner, cursor, 2, press), "{email} {cursor}");
            assert_eq!(d.options[d.yes], format!("Copy to {email} and continue"));
            assert_eq!(d.options[0], "Exit Claude Code");
        }
    }
}

#[test]
fn helpers_owner_screen_is_read_whatever_its_columns_and_box() {
    let packed = owner("doracawl@golia.jp", 0).replace("Started as    another", "Started as another").replace("as  dora", "as dora");
    assert_eq!(asked(&packed).ask, Ask::Owner);
    let boxed: String = owner("doracawl@golia.jp", 1).lines().map(|l| format!("│ {l:<70} │\n")).collect();
    let d = asked(&boxed);
    assert_eq!((d.ask, d.cursor, d.press()), (Ask::Owner, 1, Press::Down));
    let numbered = owner("doracawl@golia.jp", 2).replace("❯ Copy", "❯ 3. Copy").replace("  Exit", "  1. Exit");
    assert_eq!(asked(&numbered).press(), Press::Enter);
}

#[test]
fn helpers_owner_screen_without_the_copy_choice_is_no_dialog() {
    let no_copy = owner("doracawl@golia.jp", 0).replace("Copy to doracawl@golia.jp and continue", "Something else");
    assert_eq!(look(Claude, &no_copy, None), Look::Other);
    let other_head = owner("doracawl@golia.jp", 0).replace("belongs to another account", "is yours");
    assert_eq!(look(Claude, &other_head, None), Look::Other);
}

#[test]
fn helpers_copy_confirmation_moves_up_to_continue() {
    for email in EMAILS {
        let d = asked(&sure(email, 1));
        assert_eq!((d.ask, d.cursor, d.yes, d.press()), (Ask::OwnerCopy, 1, 0, Press::Up), "{email}");
        assert_eq!(asked(&sure(email, 0)).press(), Press::Enter);
    }
    let wrapped = sure("doracawl@golia.jp", 1).replace("to doracawl", "to\ndoracawl");
    assert_eq!(asked(&wrapped).ask, Ask::OwnerCopy);
    assert_eq!(look(Claude, &sure("doracawl@golia.jp", 1).replace("Go Back", "Later"), None), Look::Other);
}

/// The text quoted in a conversation, above the input box, is not the
/// dialog.
#[test]
fn helpers_owner_text_above_an_input_box_is_no_dialog() {
    let quoted = format!("{}\n────────\n❯ \n────────\n", owner("doracawl@golia.jp", 0));
    assert_eq!(look(Claude, &quoted, Some("")), Look::Input);
}

/// A helper's own start never copies a session between accounts.
#[test]
fn helpers_leave_the_account_dialogs_to_the_person() {
    let (dir, _s, f) = helper("owner", Claude, "auto");
    for d in [asked(&owner("doracawl@golia.jp", 2)), asked(&sure("doracawl@golia.jp", 0))] {
        assert!(f.refusal(&d).is_some(), "{d:?}");
        assert!(!d.is_about(Path::new("/")));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Without the confirm line under them, or with a choice claude does not
/// word so, the choices are not the account question's; the screen still
/// counts as one, for the switch to leave to the person.
#[test]
fn helpers_owner_needs_the_confirm_line_and_known_choices() {
    let email = "doracawl@golia.jp";
    for screen in [
        owner(email, 0).replace("Enter to confirm · Esc to exit\n", ""),
        sure(email, 1).replace("Enter to confirm · Esc to go back\n", ""),
        owner(email, 0).replace("Change login", "Change login and more"),
        sure(email, 1).replace("Go Back", "Go Back\n  Delete it"),
    ] {
        assert_eq!(look(Claude, &screen, None), Look::Other, "{screen}");
        assert!(account_question(&screen), "{screen}");
    }
    let three = sure(email, 1).replace("Go Back", &format!("Continue, and don't ask again for {email}\n    Go Back"));
    let d = asked(&three);
    assert_eq!((d.ask, d.cursor, d.yes, d.press()), (Ask::OwnerCopy, 1, 0, Press::Up));
    assert_eq!(d.options.len(), 3);
}

/// The question asked with an API key on is never read as one to answer.
#[test]
fn helpers_owner_api_key_variant_is_not_answered() {
    let screen = "Continue this session as doracawl@golia.jp\n\nTo go back, exit, turn the API key on or off (shell, settings, or /config in a new session), then resume.\n\n❯ Continue\n  Exit Claude Code\n\nEnter to confirm · Esc to exit\n";
    assert_eq!(look(Claude, screen, None), Look::Other);
    assert!(account_question(screen));
    let owner_as = owner("doracawl@golia.jp", 2).replace("Logged in as", "Continue this session as");
    assert_eq!(look(Claude, &owner_as, None), Look::Other);
}

/// Pane 481 on 2026-12-10, 72x71, its bottom rows as drawn: claude put
/// the question at the foot of a full screen and its confirm line came
/// right under the last choice, the blank rows lost to the bottom edge.
pub(crate) const RECORDED_OWNER_AT_FOOT: &str = "  - 五个项目改派工模板的效果，等明天看 24 小时的读数。
▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔
  This session belongs to another account

  Started as    another account
  Logged in as  golia@golia.jp

  ❯ Exit Claude Code
    Change login
    Copy to golia@golia.jp and continue
  enter to confirm · esc to exit
";

/// Pane 437 on 2026-12-10, 73x63, its bottom rows as drawn.
pub(crate) const RECORDED_COPY: &str = "     /usage-credits to finish what you’re working on.
▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔
  Copy this session to manage@golia.jp?

  Continuing this conversation in a new account shares its history,
  including the files that Claude read, with that account.

  ❯ Continue
    Go Back


  enter to confirm · esc to cancel
";

/// `screen` with the cursor moved onto the row of `choice`.
fn cursor_on(screen: &str, choice: &str) -> String {
    screen
        .lines()
        .map(|l| match l.trim_start().trim_start_matches('❯').trim_start() {
            t if t == choice => format!("  ❯ {t}\n"),
            t if l.contains('❯') => format!("    {t}\n"),
            _ => format!("{l}\n"),
        })
        .collect()
}

/// The recorded question at the foot of a full screen is read whole: the
/// confirm line under the last choice ends the choices.
#[test]
fn helpers_owner_recorded_at_the_foot_of_a_full_screen_is_read() {
    assert!(account_question(RECORDED_OWNER_AT_FOOT));
    let copy = "Copy to golia@golia.jp and continue";
    for (on, cursor, press) in [("Exit Claude Code", 0, Press::Down), ("Change login", 1, Press::Down), (copy, 2, Press::Enter)] {
        let d = asked(&cursor_on(RECORDED_OWNER_AT_FOOT, on));
        assert_eq!((d.ask, d.cursor, d.yes, d.press()), (Ask::Owner, cursor, 2, press), "{on}");
        assert_eq!(d.options, ["Exit Claude Code", "Change login", copy]);
    }
}

/// The recorded confirmation, as drawn and at the foot of a full screen.
#[test]
fn helpers_copy_recorded_is_read_with_or_without_its_blank_rows() {
    let tight = RECORDED_COPY.replace("Go Back\n\n\n", "Go Back\n");
    for screen in [RECORDED_COPY.to_string(), tight] {
        let d = asked(&screen);
        assert_eq!((d.ask, d.cursor, d.yes, d.press()), (Ask::OwnerCopy, 0, 0, Press::Enter), "{screen}");
        assert_eq!(d.options, ["Continue", "Go Back"]);
        let d = asked(&cursor_on(&screen, "Go Back"));
        assert_eq!((d.cursor, d.press()), (1, Press::Up));
    }
}
