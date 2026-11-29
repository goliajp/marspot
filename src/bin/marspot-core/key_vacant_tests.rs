//! A key aimed at a slot with no session behind it yet, or none any
//! more, reaches nobody and takes nothing down.

use marspot::input::{KeyState, KeyText, LogicalKey};
use marspot_term::test_env::sandbox_state_dir;

use super::super::window_state_tests::{app_with, win};
use super::*;

fn key(state: KeyState, c: char) -> MarspotKeyEvent {
    MarspotKeyEvent { state, logical: LogicalKey::Char(c), text: Some(KeyText::from(c)), ..Default::default() }
}

/// After an L1 self-execv the core restored windows whose slots were
/// still starting; a key into one of them was the core's crash.
#[test]
fn a_key_into_a_slot_still_assembling_is_dropped() {
    let sandbox = sandbox_state_dir();
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_pending(10, 80, 24)])]);
    app.rebuild_layout(0);
    for state in [KeyState::Pressed, KeyState::Released] {
        app.key(0, key(state, 'a'), Modifiers::default());
    }
    assert!(app.windows[0].panes[0].is_vacant(), "a press into a starting slot starts no second session");
}

#[test]
fn a_key_into_a_dormant_slot_is_dropped() {
    let sandbox = sandbox_state_dir();
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_dormant(80, 24)])]);
    app.rebuild_layout(0);
    for state in [KeyState::Pressed, KeyState::Released] {
        app.key(0, key(state, 'a'), Modifiers::default());
    }
    assert!(app.windows[0].panes[0].is_dormant(), "only a click brings a dormant slot back");
}

/// A failed slot is revived by a press; a release on its own reaches
/// nobody.
#[test]
fn a_release_into_a_failed_slot_is_dropped() {
    let sandbox = sandbox_state_dir();
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_vacant(10, 80, 24)])]);
    app.rebuild_layout(0);
    app.key(0, key(KeyState::Released, 'a'), Modifiers::default());
    assert!(app.windows[0].panes[0].is_vacant());
}

#[test]
fn a_pane_without_a_terminal_here_takes_no_key_itself() {
    for mut pane in [Pane::new_pending(10, 80, 24), Pane::new_dormant(80, 24), Pane::new_vacant(11, 80, 24)] {
        for state in [KeyState::Pressed, KeyState::Released] {
            assert!(!pane.handle_key(&key(state, 'a'), Modifiers::default()));
        }
    }
}
