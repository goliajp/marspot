//! The wheel reaches the accounts panel's content, and its scrollbar
//! wakes the loop once and asks for frames only while it fades.

use marspot::ui::components::cc_usage_scroll::{BAR_FADE, BAR_HOLD};
use marspot_term::test_env::sandbox_state_dir;

use crate::window_state_tests::{app_with, win};
use super::*;

#[test]
fn accounts_the_wheel_scrolls_the_panel_and_the_bar_fades_on_one_wake() {
    let sandbox = sandbox_state_dir();
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_dormant(80, 24)])]);
    app.toggle_panel(0, SurfaceKind::Accounts);
    assert_eq!(app.windows[0].panels.open(), Some(SurfaceKind::Accounts));
    let surface = app.windows[0].cc_usage_modal.as_ref().expect("the panel's state").surface.clone();

    // what fits does not move, and draws nothing again
    app.windows[0].needs_render = false;
    app.scroll(0, 120.0, true);
    assert!(!app.windows[0].needs_render);
    assert_eq!(surface.borrow().scroll.y(), 0.0);
    assert_eq!(app.accounts_bar_wait(Instant::now()), None, "no bar, nothing to wake for");

    // content taller than the panel, as a frame of it found
    surface.borrow_mut().scroll.fit(1_000.0, 400.0);
    app.scroll(0, 120.0, true);
    assert!(app.windows[0].needs_render, "a move is drawn");
    assert_eq!(surface.borrow().scroll.y(), 120.0);
    app.scroll(0, 10_000.0, false);
    assert_eq!(surface.borrow().scroll.y(), 600.0, "held to the end");

    let now = Instant::now();
    let wait = app.accounts_bar_wait(now).expect("a wake for the fade");
    assert!(wait <= BAR_HOLD);
    assert!(app.idle_wait().is_some_and(|w| w <= BAR_HOLD), "the loop sleeps no longer than the hold");
    app.windows[0].needs_render = false;
    app.accounts_bar_tick(now);
    assert!(!app.windows[0].needs_render, "no frames while the bar stands");
    let fading = now + BAR_HOLD + BAR_FADE / 2;
    app.accounts_bar_tick(fading);
    assert!(app.windows[0].needs_render && app.accounts_bar_fading(0, fading), "frames while it fades");

    // once faded and drawn so, nothing is left on a clock
    let gone = now + BAR_HOLD + BAR_FADE * 2;
    surface.borrow_mut().scroll.settle(gone);
    assert!(!app.accounts_bar_fading(0, gone));
    assert_eq!(app.accounts_bar_wait(gone), None);

    // a panel opened again starts at the top
    app.toggle_panel(0, SurfaceKind::Accounts);
    app.toggle_panel(0, SurfaceKind::Accounts);
    let again = app.windows[0].cc_usage_modal.as_ref().expect("open again").surface.clone();
    assert_eq!(again.borrow().scroll.y(), 0.0);
}
