//! A pane shown in another window made the child of a pane under
//! Claude from the sidebar's "Belongs to…", while text sits in Claude's
//! input box, with and without Claude's own "N background tasks" line
//! on the screen.  It stays shown where it is, the title counts it, the
//! helper panel lists it while the strip waits for the typing to stop,
//! and then the strip lists it, at both densities.

use super::super::host_tests::{lines, turned_on};
use super::super::keys_tests::claude_screen;
use super::super::*;
use crate::pane_control::Route;
use crate::shadows::tests::{drive, frame as wire, sandbox, wait_done, wait_for};
use crate::boot_assembly_tests::Sandbox;
use crate::window_state_tests::{app_in, win};
use marspot::pane::ControlReach;
use marspot::shell_proto::{encode_pane_place, HelperStrip, PanePlace, PlaceWhere, StripAgent, StripRow, StripState};
use marspot_term::mailbox::Receiver;
use marspot_term::session_registry as reg;

/// What the shell said of the pane under Claude after the change: the
/// child's row, as a pane in front of which claude runs.
fn record(root: u64, child: u64) -> HelperStrip {
    let row = StripRow {
        sid: child, number: None, state: StripState::Working, agent: StripAgent::Claude, gone: false, had_tool: true,
        plain: true, started_ms: 1, worked_ms: 0, running_since_ms: None, ended_ms: None, tokens: None,
        name: "claude".into(), model: String::new(), task: "alt-registry".into(),
    };
    HelperStrip { batch: 1, parent_agent: StripAgent::Claude, rows: vec![row], ..HelperStrip::empty(root) }
}

/// Pump window 1's pane until its screen says `text`, and place its strip.
fn showing(app: &mut CoreApp, rx: &Receiver<CoreEvent>, text: &str) {
    wait_for(&format!("the pane shows {text:?}"), || {
        drive(app, rx);
        app.windows[0].panes[0].pump();
        let g = app.windows[0].panes[0].session().grid();
        (0..g.rows()).any(|r| super::super::tests::text(g, r).contains(text))
    });
    app.place_strips(0);
}

/// A shell that draws claude's box with `footer` under it, then waits.
fn claude_shell(dir: &std::path::Path, footer: &str) -> std::path::PathBuf {
    let screen = dir.join("screen");
    std::fs::write(&screen, claude_screen(60, "draft reply to the review", footer)).unwrap();
    let shell = dir.join("claude");
    let script = format!("#!/bin/sh\ncat '{}'\nwhile IFS= read -r a; do :; done\n", screen.display());
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755)).unwrap();
    shell
}

/// Window 1's pane under claude, its box drawn with `footer`; window 2
/// a pane of its own.  Its sandbox, and the two panes' sessions.
fn two_windows(footer: &str) -> (Sandbox, CoreApp, Receiver<CoreEvent>, u64, u64) {
    let mut sb = sandbox();
    let (tx, rx) = marspot_term::mailbox::channel();
    let child = reg::allocate_next_session_id().unwrap();
    let shown = crate::spawn::spawn_l3_pane_with_cwd(60, 16, child, "", &tx).expect("real L3 spawn (is marspot-session built?)");
    let shell = claude_shell(sb.dir(), footer);
    sb.set("SHELL", &shell.to_string_lossy());
    let host = reg::allocate_next_session_id().unwrap();
    let pane = crate::spawn::spawn_l3_pane_with_cwd(60, 16, host, "", &tx).expect("real L3 spawn");
    let mut app = app_in(sb.dir(), vec![win(1, vec![pane]), win(2, vec![shown])]);
    app.event_tx = tx;
    app.strips_tick();
    wait_for("both sessions read pane control", || {
        drive(&mut app, &rx);
        [child, host].iter().all(|s| app.pane_by_sid_mut(*s).is_some_and(|p| p.session().pane_control_reach() == ControlReach::Reads))
    });
    (sb, app, rx, child, host)
}

fn case(scale: f64, footer: &str, shell_speaks: bool) {
    marspot::ui::set_chrome_scale(scale);
    turned_on(true);
    let (_sb, mut app, rx, child, host) = two_windows(footer);
    showing(&mut app, &rx, "draft reply");
    // the user is typing in the box
    app.strips.typed(host);
    let f = wire(MsgType::PanePlace, encode_pane_place(&PanePlace { req_id: 9, sid: child, to: PlaceWhere::Parent, host_sid: host, force: false }));
    assert_eq!(app.route_pane_control(f), Route::Forwarded);
    assert_eq!(wait_done(&mut app, &rx, 9).code, marspot::shell_proto::DoneCode::Ok);
    if shell_speaks {
        app.take_helper_strip(record(host, child));
    }
    app.pane_control_tick();
    app.strips_tick();
    showing(&mut app, &rx, "draft reply");

    assert_eq!(app.find_window_pane_by_sid(child), Some((1, 0)), "still shown in the other window");
    assert_eq!(app.shadows_counted(host), 1, "the title counts it");
    super::count::assert_counted_as_reached(&app, host);
    assert!(!app.strips.drawn(host), "the strip waits while the user types");
    let groups = app.helper_groups(host);
    assert!(groups.iter().any(|g| g.rows.iter().any(|r| r.sid == child)), "the +N opens a panel that lists it");

    app.strips.typed.insert(host, Instant::now() - Duration::from_millis(1_100));
    app.strips_tick();
    wait_for("the strip is drawn once the session has its rows", || {
        drive(&mut app, &rx);
        app.windows[0].panes[0].pump();
        app.place_strips(0);
        app.strips.drawn(host)
    });
    let l = lines(&app, host);
    let name = if shell_speaks { "claude" } else { "" };
    assert!(l.iter().any(|r| r.starts_with(&format!("  ◯ {name}"))), "the child's row: {l:?}");
    assert!(l.iter().any(|r| r.contains("main")), "and the pane's own: {l:?}");
    assert_eq!(app.find_window_pane_by_sid(child), Some((1, 0)), "and it is still shown where it was");
    if footer.is_empty() {
        x_clears_a_shown_panes_row(&mut app, host, child);
    }
}

/// `x` on the row of a pane shown in a window clears the row, which only
/// its window could close; the title counts it no more.
fn x_clears_a_shown_panes_row(app: &mut CoreApp, host: u64, child: u64) {
    use super::super::keys::At;
    use super::super::keys_tests::ev;
    let at = At { window_id: app.windows[0].window_id, host, shown: host };
    let row = app.strips.hosts.get(&host).and_then(|h| h.index_of(child)).expect("the child is listed");
    app.pending_to_shell.clear();
    let x = ev(marspot::input::LogicalKey::Char('x'), marspot::input::KeyState::Pressed, false);
    assert!(app.strip_x(0, at, super::super::compose::Pick::Row(row), &x), "x acts on the row");
    assert!(!app.pending_to_shell.iter().any(|f| f.0 == MsgType::HelperPanelAct), "nothing asked to close it");
    app.strips_tick();
    app.place_strips(0);
    assert!(app.row_dismissed(child), "its row is cleared");
    assert_eq!(app.shadows_counted(host), 0, "and not counted");
    super::count::assert_counted_as_reached(app, host);
    assert_eq!(app.find_window_pane_by_sid(child), Some((1, 0)), "still shown where it was");
}

#[test]
fn a_cleared_row_is_hidden_until_its_pane_runs_again() {
    use super::super::host_tests::gone;
    let mut h = host::Host::default();
    let one = HelperStrip { batch: 1, rows: vec![gone(1, true), gone(2, true)], ..HelperStrip::empty(9) };
    let mut dismissed = crate::helper_panel::Dismissed::default();
    let relist = |h: &mut host::Host, d: &crate::helper_panel::Dismissed, r: &HelperStrip| {
        let run = |sid| r.rows.iter().find(|x| x.sid == sid).map_or(0, |x| x.started_ms);
        let bare = |sid| StripRow { sid, ..r.rows[0].clone() };
        let cleared = |sid| d.holds(sid, run(sid));
        h.relist(&host::Sources { panes: &[], record: Some(r), others: &|_| None, bare: &bare, dismissed: &cleared, ended: &|_| false });
    };
    dismissed.add(1, one.rows[0].started_ms);
    relist(&mut h, &dismissed, &one);
    assert_eq!((h.listed(), h.sid_at(0)), (1, Some(2)));
    dismissed.add(2, one.rows[1].started_ms);
    relist(&mut h, &dismissed, &one);
    assert_eq!(h.said(true, true, false), super::super::height::Said::Cleared);
    let two = HelperStrip { batch: 2, ..one.clone() };
    relist(&mut h, &dismissed, &two);
    assert_eq!(h.listed(), 0, "another batch of the same runs: still cleared");
    let mut again = two.clone();
    again.rows[1].started_ms += 1;
    relist(&mut h, &dismissed, &again);
    assert_eq!(h.listed(), 1, "2 runs again");
}

#[test]
fn pane_family_a_shown_pane_set_as_a_child_while_typing_is_listed_at_1x() {
    case(1.0, "", true);
}

#[test]
fn pane_family_a_shown_pane_set_as_a_child_while_typing_is_listed_at_2x() {
    case(2.0, "", true);
}

#[test]
fn pane_family_a_shown_pane_set_as_a_child_under_claudes_background_tasks_line() {
    case(1.0, "\r\n  5 background tasks · ↓ to manage", true);
    case(2.0, "\r\n  5 background tasks · ↓ to manage", true);
}

#[test]
fn pane_family_a_shown_pane_set_as_a_child_before_the_shell_says_anything() {
    case(1.0, "", false);
    case(1.0, "\r\n  5 background tasks · ↓ to manage", false);
}

/// A core that starts again builds its first window, counts, and only
/// then builds a window restored after it; the shell then says it told
/// all, describing no row of the pane shown in that window.  The row
/// the user cleared of that pane stays cleared.
#[test]
fn pane_family_a_cleared_row_of_a_pane_in_a_window_restored_later_stays_cleared() {
    let sb = sandbox();
    let (tx, rx) = marspot_term::mailbox::channel();
    let host = reg::allocate_next_session_id().unwrap();
    let pane = crate::spawn::spawn_l3_pane_with_cwd(60, 16, host, "", &tx).expect("real L3 spawn (is marspot-session built?)");
    let later = reg::allocate_next_session_id().unwrap();
    // its L3 outlives the pane, as on a core's exit, for the window to reattach
    drop(crate::spawn::spawn_l3_pane_with_cwd(60, 16, later, "", &tx).expect("real L3 spawn"));
    let mut app = app_in(sb.dir(), vec![win(1, vec![pane])]);
    app.event_tx = tx;
    app.helper_panel_tick();
    app.pane_control.shadows.family.dismiss(later, 0);
    let panes = vec![marspot::state::SavedPane { sid: later, ..Default::default() }];
    app.saved_windows.push_back((1, marspot::state::SavedWindowLayout { key: 0, grid_cols: 1, grid_rows: 1, focused_idx: 0, panes }));
    app.adopt_window(2, 800.0, 600.0, 1.0, Some(1));
    assert_eq!(app.find_window_pane_by_sid(later), Some((1, 0)), "a placeholder of it, in the restored window");
    assert!(!app.pane_control.shadows.family.counted(), "the restored window's panes are to be counted");
    app.take_helper_strip(HelperStrip::all_told());
    app.helper_panel_tick();
    assert!(app.row_dismissed(later), "its row stays cleared");
    let mut on_disk = crate::helper_panel::Dismissed::default();
    on_disk.load_once();
    assert!(on_disk.holds(later, 0), "and so the file says");
    wait_for("the restored window's pane attached", || {
        drive(&mut app, &rx);
        app.pane_by_sid_mut(later).is_some_and(|p| p.session().pane_control_reach() == ControlReach::Reads)
    });
    assert!(app.row_dismissed(later), "still cleared once its pane is attached");
}
