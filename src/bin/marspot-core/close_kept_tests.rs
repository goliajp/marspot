//! A kept pane: closing it from the app asks once and, closed, stops
//! keeping it; the pane closing because its shell ended or its session
//! did not start keeps it.  And its sidebar mark, as L1 sets it.

use std::time::{Duration, Instant};

use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::context_menu::menu_pick::tests::{app_of, press};
use marspot::input::{LogicalKey, NamedKey};
use marspot_term::kept_panes::{self, Kept};

fn keep(sid: u64) {
    kept_panes::keep(Kept { name: None, cwd: format!("/w/p{sid}"), agent: "codex".into(), profile: None, model: None, sid: Some(sid), extra: Default::default() }).unwrap();
}

fn kept_sids() -> Vec<u64> {
    kept_panes::read().iter().filter_map(|k| k.sid).collect()
}

/// The forget runs on a thread of its own.
fn wait_until_not_kept(sid: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while kept_sids().contains(&sid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    !kept_sids().contains(&sid)
}

#[test]
fn closing_a_kept_pane_asks_once_and_closed_it_is_kept_no_longer() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    keep(2);
    keep(1);
    app.close_row(0, 1);
    let text = app.notices.close.as_ref().map(|a| a.text.clone()).expect("asked first");
    assert!(text.starts_with(t(Msg::CloseKeptAsk)) && !text.contains(t(Msg::CloseChildrenAsk)), "{text:?}");
    press(&mut app, LogicalKey::Named(NamedKey::Escape));
    assert!(app.find_window_pane_by_sid(2).is_some() && kept_sids().contains(&2), "Esc leaves it open and kept");

    app.close_row(0, 1);
    press(&mut app, LogicalKey::Named(NamedKey::Enter));
    assert_eq!(app.find_window_pane_by_sid(2), None, "Enter closed it");
    assert!(wait_until_not_kept(2), "and it is kept no longer: {:?}", kept_sids());
    assert_eq!(kept_sids(), vec![1], "the other kept pane stays kept");
}

#[test]
fn a_pane_opened_again_for_a_kept_row_whose_bind_is_pending_asks_and_closed_takes_the_row_away() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    keep(7);
    let row = kept_panes::read().remove(0);
    // the shell opened pane 2 for the row of the gone pane 7 and could not write that yet
    kept_panes::write_pending(&[(row, 2)]).unwrap();
    app.close_row(0, 1);
    assert!(app.notices.close.as_ref().is_some_and(|a| a.kept), "asked first, as for a kept pane");
    press(&mut app, LogicalKey::Named(NamedKey::Enter));
    assert_eq!(app.find_window_pane_by_sid(2), None);
    assert!(wait_until_not_kept(7), "the row it was opened for goes: {:?}", kept_sids());
}

#[test]
fn a_kept_pane_closed_by_its_shell_ending_or_a_failed_start_stays_kept() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2, 3]);
    keep(2);
    keep(9);
    // what `close_ended_panes` does when the shell exits
    app.close_session(0, 1);
    assert_eq!(app.find_window_pane_by_sid(2), None);
    // what a pane whose session did not start goes through
    marspot::session_close::close_dead_session(9);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(kept_sids(), vec![2, 9], "neither is a close the user asked for");
}

#[test]
fn a_kept_pane_l1_marks_is_marked_in_the_sidebar_until_unmarked() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    app.sidebar_fresh(0);
    let marked = |app: &CoreApp| -> Vec<bool> { app.sidebar_rows(0).iter().map(|r| app.row_kept_marked(0, r)).collect() };
    assert_eq!(marked(&app), vec![false, false]);
    let frame = |on| Frame::new(MsgType::PaneKept, marspot::shell_proto::encode_pane_kept(2, on));
    app.windows[0].needs_render = false;
    app.route_pane_control(frame(true));
    assert_eq!(marked(&app), vec![false, true]);
    assert!(app.windows[0].needs_render, "drawn at once");
    app.route_pane_control(frame(false));
    assert_eq!(marked(&app), vec![false, false]);
    app.route_pane_control(frame(true));
    app.close_session(0, 1);
    assert!(app.pane_control.kept_marks.is_empty(), "a closed pane's mark goes with it");
}
