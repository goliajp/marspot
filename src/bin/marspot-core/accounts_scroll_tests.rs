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
    app.scroll(0, -120.0, true);
    assert!(!app.windows[0].needs_render);
    assert_eq!(surface.borrow().scroll.y(), 0.0);
    assert_eq!(app.accounts_bar_wait(Instant::now()), None, "no bar, nothing to wake for");

    // content taller than the panel, as a frame of it found
    surface.borrow_mut().scroll.fit(1_000.0, 400.0);
    // toward the panel's end: the way a pane goes toward its newest line
    app.scroll(0, -120.0, true);
    assert!(app.windows[0].needs_render, "a move is drawn");
    assert_eq!(surface.borrow().scroll.y(), 120.0);
    app.scroll(0, -10_000.0, true);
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

/// What one notch of a mouse wheel (a delta of one line, not precise)
/// should move a panel: the three rows a pane moves, in pixels.
fn notch(app: &CoreApp) -> f64 {
    3.0 * app.renderer.cell_dims().1
}

#[test]
fn accounts_a_wheel_notch_moves_the_panel_three_rows() {
    let sandbox = sandbox_state_dir();
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_dormant(80, 24)])]);
    app.toggle_panel(0, SurfaceKind::Accounts);
    let surface = app.windows[0].cc_usage_modal.as_ref().expect("the panel's state").surface.clone();
    surface.borrow_mut().scroll.fit(10_000.0, 400.0);
    app.scroll(0, -1.0, false);
    let y = surface.borrow().scroll.y();
    assert!((y - notch(&app)).abs() < 1e-6, "a notch moved the panel {y} px, not {}", notch(&app));
    // a trackpad's delta is pixels already
    app.scroll(0, -5.0, true);
    assert!((surface.borrow().scroll.y() - y - 5.0).abs() < 1e-6);
}

#[test]
fn settings_a_wheel_notch_moves_the_panel_three_rows() {
    let sandbox = sandbox_state_dir();
    // short enough that the settings panel cannot show itself whole
    let mut w = win(2, vec![Pane::new_dormant(80, 24)]);
    w.h_phys = 300.0;
    let mut app = app_with(&sandbox, vec![w]);
    app.toggle_panel(0, SurfaceKind::Settings);
    app.scroll(0, -1.0, false);
    let y = app.windows[0].settings_modal_scroll.px();
    assert!((y - notch(&app)).abs() < 1e-6, "a notch moved the panel {y} px, not {}", notch(&app));
}

/// The user's scroll speed moves a panel as it moves a pane, and both
/// go the same way: a delta that takes a pane toward its history takes
/// a panel toward its top.
#[test]
fn accounts_the_scroll_speed_setting_moves_a_panel_as_it_moves_a_pane() {
    let sandbox = sandbox_state_dir();
    marspot::settings::set_for_thread(marspot::settings::Settings { scroll_factor: 2.5, ..Default::default() });
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_dormant(80, 24)])]);
    app.toggle_panel(0, SurfaceKind::Accounts);
    let surface = app.windows[0].cc_usage_modal.as_ref().expect("the panel's state").surface.clone();
    surface.borrow_mut().scroll.fit(100_000.0, 400.0);
    let cell_h = app.renderer.cell_dims().1;
    for (dy, precise) in [(-1.0, false), (-40.0, true)] {
        let before = surface.borrow().scroll.y();
        app.scroll(0, dy, precise);
        let moved = surface.borrow().scroll.y() - before;
        let pane = marspot::ui::scroll_lines(dy, precise, cell_h);
        assert!(pane < 0, "the pane goes toward its newest line");
        assert!(moved > 0.0, "the panel goes toward its end");
        let rows = if precise { -dy / cell_h } else { -dy * 3.0 };
        assert!((moved - 2.5 * rows * cell_h).abs() < 1e-6, "{precise}: moved {moved} px, not 2.5 x {rows} rows");
        assert_eq!(pane, -((moved / cell_h) as i32), "{precise}: the pane moves the rows the panel moves");
    }
    // and back up, the way a pane goes into its history
    let before = surface.borrow().scroll.y();
    app.scroll(0, 1.0, false);
    assert!(surface.borrow().scroll.y() < before);
    assert!(marspot::ui::scroll_lines(1.0, false, cell_h) > 0);
}
