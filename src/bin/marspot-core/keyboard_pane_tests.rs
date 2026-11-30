//! The shell is told which pane keys go to whenever that changes, also
//! when only the key window does.

use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::window_state_tests::{app_in, win};

fn keyboard_frames(app: &mut CoreApp) -> Vec<Option<u64>> {
    std::mem::take(&mut app.pending_to_shell)
        .into_iter()
        .filter(|(t, _)| *t == MsgType::KeyboardPane)
        .map(|(_, p)| marspot::shell_proto::decode_keyboard_pane(&p).unwrap())
        .collect()
}

/// Focus moving repaints both windows: the focus ring leaves one and
/// arrives in the other.  A frame for a window that already closed
/// changes nothing.
#[test]
fn focusing_a_window_repaints_the_one_it_left() {
    let sb = Sandbox::new();
    let mut app = app_in(sb.dir(), vec![win(1, Vec::new()), win(2, Vec::new())]);
    app.windows[0].needs_render = false;
    app.windows[1].needs_render = false;

    assert_eq!(app.focus_window(2), Some(1));
    assert_eq!(app.key_window, 1);
    assert!(app.windows[0].needs_render, "the window that lost focus");
    assert!(app.windows[1].needs_render, "the window that gained it");

    app.windows[0].needs_render = false;
    app.windows[1].needs_render = false;
    assert_eq!(app.focus_window(99), None, "unknown window");
    assert_eq!(app.key_window, 1);
    assert!(!app.windows[0].needs_render);
    assert!(!app.windows[1].needs_render);
}

#[test]
fn the_keyboard_pane_follows_the_key_window_and_the_app_focus() {
    let sb = Sandbox::new();
    let vacant = |sid| Pane::new_vacant(sid, 60, 16);
    let mut app = app_in(sb.dir(), vec![win(1, vec![vacant(11)]), win(2, vec![vacant(22)])]);
    app.renderer.set_window_focused(true);
    app.notify_pane_focus_changes();
    assert_eq!(keyboard_frames(&mut app), vec![Some(11)], "a core that starts says so first");
    app.notify_pane_focus_changes();
    assert!(keyboard_frames(&mut app).is_empty(), "nothing while nothing changed");

    // the other window becomes key: no window's focused pane changed
    app.focus_window(2).unwrap();
    app.notify_pane_focus_changes();
    assert!(app.pending_to_shell.iter().all(|(t, _)| *t != MsgType::PaneFocused), "PaneFocused alone would miss this");
    assert_eq!(keyboard_frames(&mut app), vec![Some(22)]);

    app.renderer.set_window_focused(false);
    app.notify_pane_focus_changes();
    assert_eq!(keyboard_frames(&mut app), vec![None], "keys go to no pane while the app is not active");
}

/// The shell's `Focus(false)`, sent when the key window resigns (and so
/// when the app resigns active), takes the keyboard from every pane:
/// the shell counts a pane's focus time only while it has the keys.
#[test]
fn the_shells_focus_frame_takes_the_keyboard_from_every_pane_and_gives_it_back() {
    let sb = Sandbox::new();
    let mut app = app_in(sb.dir(), vec![win(1, vec![Pane::new_vacant(11, 60, 16)])]);
    app.app_focus(true);
    app.notify_pane_focus_changes();
    assert_eq!(keyboard_frames(&mut app), vec![Some(11)]);
    app.app_focus(false);
    app.notify_pane_focus_changes();
    assert_eq!(keyboard_frames(&mut app), vec![None], "the app resigned active");
    app.app_focus(true);
    app.notify_pane_focus_changes();
    assert_eq!(keyboard_frames(&mut app), vec![Some(11)], "it came back");
}
