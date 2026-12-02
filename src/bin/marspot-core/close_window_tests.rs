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
