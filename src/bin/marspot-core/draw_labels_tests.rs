use super::{is_name, without_code};
use crate::pane_cwd_tests::write_entry_with_child_pid;
use crate::window_state_tests::{app_with, win};
use crate::*;
use marspot_term::test_env::sandbox_state_dir;

#[test]
fn a_name_whose_base_is_unknown_is_no_name() {
    for n in ["", "?", "?#9197", "#9197"] {
        assert!(!is_name(n), "{n:?}");
    }
    for n in ["spg", "spg#3381", "coin-mgr", "?x", "a#b", "codex · a task"] {
        assert!(is_name(n), "{n:?}");
    }
}

/// A shadow pane with no name of its own is called by its directory in
/// the sidebar, read as soon as it is in the shadows and again by every
/// sweep after.
#[test]
fn an_unnamed_shadow_pane_is_labelled_by_its_directory() {
    let sandbox = sandbox_state_dir();
    let (drawn, shadow) = (7811, 7812);
    write_entry_with_child_pid(&sandbox, shadow, std::process::id() as i32);
    let mut app = app_with(&sandbox, vec![win(1, vec![Pane::new_vacant(drawn, 80, 24)])]);
    // settle the pane set first, so only the shadow's arrival can start the next read
    app.sweep_pane_cwds_when_due();
    app.cwd_save_pending = false;
    app.shadows.push(Pane::new_vacant(shadow, 80, 24));
    CoreApp::note_pane_code(shadow);
    let code = marspot_term::pane_code::known(shadow).expect("code written in the sandbox");

    let cwd = std::env::current_dir().unwrap().to_string_lossy().into_owned();
    let dir = marspot::pane_name::base_name(&cwd);
    app.sweep_pane_cwds_when_due();
    assert_eq!(app.pane_cwds.get(&shadow), Some(&cwd), "a shadow that arrives is read at once");
    let names = app.pane_names();
    assert_eq!(without_code(app.label_of(shadow, &names), code), dir);

    // with no directory known its name is `?#code`, which is not a label
    app.pane_cwds.remove(&shadow);
    let names = app.pane_names();
    assert_eq!(names.get(&shadow), Some(&format!("?#{code}")));
    assert_eq!(app.label_of(shadow, &names), "");

    app.pane_cwds.insert(shadow, "/moved/away".into());
    app.windows[0].needs_render = false;
    app.last_cwd_sweep = Instant::now() - CWD_SWEEP_INTERVAL;
    app.sweep_pane_cwds();
    assert_eq!(app.pane_cwds.get(&shadow), Some(&cwd), "the sweep follows a shadow's directory");
    assert!(app.windows[0].needs_render, "a shadow's move repaints the sidebars");
}
