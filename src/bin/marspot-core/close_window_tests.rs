//! A window closed while the app keeps running is gone for good: its
//! panes end as closing them would, and nothing of it is saved to come
//! back.  Against real `marspot-session` processes.

use crate::shadows::tests::{app_with_parent, drive, reaped, sandbox, wait_for};
use super::*;
use crate::window_state_tests::win;
use marspot_term::kept_panes::{self, Kept};
use marspot_term::session_registry as reg;

fn live_pane(app: &CoreApp, sb: &crate::boot_assembly_tests::Sandbox) -> (Pane, u64, i32) {
    let sid = reg::allocate_next_session_id().unwrap();
    let pane = spawn_l3_pane_with_cwd(60, 16, sid, "", &app.event_tx.clone()).expect("real L3 spawn");
    let pid = reg::read_session_entry(sid).unwrap().pid;
    sb.own(pid);
    (pane, sid, pid)
}

fn saved_sids() -> Vec<Vec<u64>> {
    let saved = marspot::state::read().expect("state written");
    saved.windows.iter().map(|w| w.panes.iter().map(|p| p.sid).collect()).collect()
}

fn session_dirs(sb: &crate::boot_assembly_tests::Sandbox) -> Vec<u64> {
    let names = std::fs::read_dir(sb.dir().join("sessions")).into_iter().flatten().flatten();
    let mut ids: Vec<u64> = names.filter_map(|e| e.file_name().to_string_lossy().parse().ok()).collect();
    ids.sort_unstable();
    ids
}

fn keep(sid: u64) {
    let k = Kept { name: None, cwd: "/w".into(), agent: "codex".into(), profile: None, model: None, sid: Some(sid), extra: Default::default() };
    kept_panes::keep(k).unwrap();
}

fn kept(sid: u64) -> bool {
    kept_panes::read().iter().any(|k| k.sid == Some(sid))
}

#[test]
fn closing_a_window_with_live_panes_ends_them_and_saves_nothing_of_it() {
    let sb = sandbox();
    let (mut app, rx, psid) = app_with_parent(&sb);
    let (a, a_sid, a_pid) = live_pane(&app, &sb);
    let (b, b_sid, b_pid) = live_pane(&app, &sb);
    let (c, c_sid, _) = live_pane(&app, &sb);
    app.windows.push(win(2, vec![a, b]));
    app.windows.push(win(3, vec![c]));
    app.windows[1].frame_index = 1;
    app.windows[2].frame_index = 2;
    keep(b_sid);
    app.save_session_state();
    assert_eq!(saved_sids(), vec![vec![psid], vec![a_sid, b_sid], vec![c_sid]], "precondition");

    app.close_window(2);

    assert_eq!(app.windows.len(), 2);
    assert!(app.saved_windows.is_empty(), "nothing waits to be reopened");
    assert_eq!(saved_sids(), vec![vec![psid], vec![c_sid]], "the closed window is not in the saved state");
    assert_eq!(app.windows[1].frame_index, 1, "the window above it moved down a slot");
    assert_eq!(app.next_frame_index(), 2, "and no slot is held for the closed one");
    for pid in [a_pid, b_pid] {
        wait_for("the closed window's session ended", || {
            drive(&mut app, &rx);
            reaped(pid)
        });
    }
    wait_for("their dirs went", || session_dirs(&sb) == {
        let mut v = vec![psid, c_sid];
        v.sort_unstable();
        v
    });
    wait_for("the kept pane is kept no longer", || !kept(b_sid));
}

/// A pane still starting in a window that closes: it ends when its
/// spawn lands, or what is left of it goes when the spawn fails.
#[test]
fn closing_a_window_while_a_pane_starts_ends_it_when_it_lands() {
    let sb = sandbox();
    let (mut app, rx, psid) = app_with_parent(&sb);
    let tx = app.event_tx.clone();
    for (window, fails) in [(2, false), (3, true)] {
        let sid = reg::allocate_next_session_id().unwrap();
        std::fs::create_dir_all(reg::session_dir(sid)).unwrap();
        let pane = match fails {
            true => Pane::new_pending(sid, 60, 16),
            false => spawn_l3_pane_async(60, 16, sid, String::new(), &tx),
        };
        app.windows.push(win(window, vec![pane]));
        app.windows[1].frame_index = 1;
        app.close_window(window);
        if fails {
            app.adopt_spawn_outcome(sid, SpawnOutcome(Err("no".into())));
        } else {
            wait_for("its spawn landed", || match rx.try_recv() {
                Ok(CoreEvent::L3SpawnFinished(s, o)) => {
                    sb.own(reg::read_session_entry(s).expect("the session started").pid);
                    app.adopt_spawn_outcome(s, o);
                    true
                }
                _ => false,
            });
        }
        wait_for("the session's dir went", || session_dirs(&sb) == [psid]);
        assert_eq!(saved_sids(), vec![vec![psid]], "fails: {fails}");
    }
}

/// The shell closed windows the core never heard of: it died first, and
/// the next core starts on a saved state that still holds them.  That
/// core drops exactly the records the shell wrote down, ends their
/// sessions, and leaves every open window's sessions running.  The
/// boot path runs this for every core, the first of a launch included.
fn closed_unheard(closed: &[usize], open: &[usize]) {
    let sb = sandbox();
    let (mut app, rx, psid) = app_with_parent(&sb);
    let ppid = reg::read_session_entry(psid).unwrap().pid;
    let mut sids = vec![psid];
    let mut pids = vec![ppid];
    for id in 2..=5u32 {
        let (p, sid, pid) = live_pane(&app, &sb);
        app.windows.push(win(id, vec![p]));
        app.windows[id as usize - 1].frame_index = id as usize - 1;
        sids.push(sid);
        pids.push(pid);
    }
    app.save_session_state();
    for &slot in closed {
        marspot::state::remember_closed_window(app.windows[slot].key).unwrap();
    }
    let keys: Vec<u64> = open.iter().map(|&slot| app.windows[slot].key).collect();

    let mut saved = marspot::state::read();
    saved_slots::forget_closed_slots(&mut saved);

    let want: Vec<Vec<u64>> = open.iter().map(|&slot| vec![sids[slot]]).collect();
    assert_eq!(saved_sids(), want, "on disk: only the open windows, in order");
    let left = saved.unwrap().windows;
    assert_eq!(left.iter().map(|w| w.key).collect::<Vec<_>>(), keys, "each keeps its key");
    for &slot in closed {
        let sid = sids[slot];
        wait_for("a closed window's session and its dir went", || {
            drive(&mut app, &rx);
            !session_dirs(&sb).contains(&sid)
        });
    }
    let dirs = session_dirs(&sb);
    for &slot in open {
        assert!(dirs.contains(&sids[slot]), "an open window's session is still registered");
        assert!(!reaped(pids[slot]), "an open window's session runs on");
    }
}

#[test]
fn a_close_the_core_never_heard_of_is_finished_by_the_next_core() {
    closed_unheard(&[2], &[0, 1, 3, 4]);
}

#[test]
fn two_closed_windows_between_open_ones() {
    closed_unheard(&[1, 3], &[0, 2, 4]);
}

#[test]
fn a_closed_first_window_is_not_the_next_boot_window() {
    closed_unheard(&[0], &[1, 2, 3, 4]);
}

/// Without a key (a record an older build saved) nothing is dropped,
/// whatever the closed list holds.
#[test]
fn a_record_without_a_key_is_kept() {
    let sb = sandbox();
    let (app, _rx, psid) = app_with_parent(&sb);
    let pane = marspot::state::SavedPane { sid: psid, ..Default::default() };
    let record = marspot::state::SavedWindowLayout { grid_cols: 1, grid_rows: 1, focused_idx: 0, panes: vec![pane], key: 0 };
    let state = marspot::state::SavedState { windows: vec![record.clone(), record], key_window: 1 };
    marspot::state::write(&state).unwrap();
    marspot::state::remember_closed_window(app.windows[0].key).unwrap();
    let mut saved = marspot::state::read();
    saved_slots::forget_closed_slots(&mut saved);
    assert_eq!(saved.unwrap().windows.len(), 2);
}

/// L1 hears each window's key once, and again only when it changes.
#[test]
fn every_window_s_key_is_told_once() {
    let sb = sandbox();
    let (mut app, _rx, _) = app_with_parent(&sb);
    let (p, _, _) = live_pane(&app, &sb);
    app.windows.push(win(2, vec![p]));
    let told = |app: &mut CoreApp| {
        app.tell_window_keys();
        let frames = std::mem::take(&mut app.pending_to_shell);
        let keys = frames.iter().filter(|(ty, _)| *ty == MsgType::WindowKey);
        keys.map(|(_, b)| marspot::shell_proto::decode_window_key(b).unwrap()).collect::<Vec<_>>()
    };
    let want: Vec<(u32, u64)> = app.windows.iter().map(|w| (w.window_id, w.key)).collect();
    assert_eq!(told(&mut app), want);
    assert!(told(&mut app).is_empty());
    app.windows[1].key = 77;
    assert_eq!(told(&mut app), [(2, 77)]);
}
