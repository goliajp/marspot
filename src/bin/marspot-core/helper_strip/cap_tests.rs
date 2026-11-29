//! Past the strip's cap of rows, and with the strip turned off: the
//! title's `+N`, the strip and the sidebar's total agree, say when the
//! cap cut them, and are drawn again when they change.

use super::super::host_tests::{app, row, turned_on, Session};
use super::super::*;
use super::number;
use crate::boot_assembly_tests::Sandbox;
use marspot::shell_proto::{HelperStrip, StripAgent, StripRow};
use marspot::ui::components::title_helpers::{Shown, COUNT_MORE};

/// `n` shadow panes under the window's pane, in no window.
fn under(app: &mut CoreApp, root: u64, n: usize) -> Vec<(u64, Session)> {
    let kids: Vec<(u64, Session)> = (0..n)
        .map(|_| {
            let (pane, s) = Session::of(60, 16);
            app.pane_control.shadows.family.adopted(s.sid, root);
            app.shadows.push(pane);
            (s.sid, s)
        })
        .collect();
    app.shadows_changed();
    kids
}

/// What the strip of `root` lists that are panes, and what the title
/// and the sidebar count.
fn counts(app: &mut CoreApp, root: u64) -> (usize, u32, u32) {
    app.strips_tick();
    let host = app.strips.hosts.get(&root).expect("a strip");
    super::assert_counted_as_reached(app, root);
    (host.panes(), app.shadows_counted(root), app.helpers_counted())
}

#[test]
fn helper_strip_thirty_children_some_cleared_agree_and_say_where_the_cap_cuts() {
    let sb = Sandbox::new();
    let (mut app, s) = app(&sb);
    let kids = under(&mut app, s.sid, 30);
    let cut = HELPER_STRIP_ROWS as u32 | COUNT_MORE;
    assert_eq!(counts(&mut app, s.sid), (HELPER_STRIP_ROWS, cut, cut), "30 under it: the strip's 24, and 24+ said");
    assert_eq!(Shown(cut).to_string(), "24+");
    for (sid, _) in &kids[..4] {
        app.dismiss_row(*sid);
    }
    assert_eq!(counts(&mut app, s.sid), (HELPER_STRIP_ROWS, cut, cut), "26 not cleared: still cut");
    for (sid, _) in &kids[4..7] {
        app.dismiss_row(*sid);
    }
    assert_eq!(counts(&mut app, s.sid), (23, 23, 23), "23 not cleared: every one listed, no cut");
    let listed: Vec<u64> = {
        let h = &app.strips.hosts[&s.sid];
        (0..h.listed()).filter_map(|i| h.sid_at(i)).collect()
    };
    assert!(kids[7..].iter().all(|(sid, _)| listed.contains(sid)), "the strip lists exactly those");
    assert!(kids[..7].iter().all(|(sid, _)| !listed.contains(sid)));
    assert_eq!(number(app.helpers_counted()), 23);
}

/// With the strip off, the `+N` is drawn where no strip is: a new run
/// of a pane whose row was cleared brings the row back, and the frame
/// after that turn draws the `+N` that says so.
#[test]
fn helper_strip_off_a_new_run_bringing_a_cleared_row_back_is_drawn_next_frame() {
    let sb = Sandbox::new();
    let (mut app, s) = app(&sb);
    turned_on(false);
    app.strips_tick();
    let kids = under(&mut app, s.sid, 1);
    let child = kids[0].0;
    let said = |started_ms| HelperStrip {
        batch: 1,
        rows: vec![StripRow { started_ms, ..row(child, true) }],
        parent_agent: StripAgent::Codex,
        ..HelperStrip::empty(s.sid)
    };
    app.take_helper_strip(HelperStrip::all_told());
    app.take_helper_strip(said(10));
    app.dismiss_row(child);
    app.helper_panel_tick();
    app.strips_tick();
    assert_eq!(app.shadows_counted(s.sid), 0, "cleared");
    for w in &mut app.windows {
        w.needs_render = false;
    }
    app.take_helper_strip(said(11));
    app.pane_control_tick();
    app.strips_tick();
    assert_eq!(app.shadows_counted(s.sid), 1, "another run: its row is back");
    assert!(app.windows[0].needs_render, "and the next frame draws the +N");
    app.windows[0].needs_render = false;
    app.strips_tick();
    assert!(!app.windows[0].needs_render, "nothing changed since: no frame");
}
