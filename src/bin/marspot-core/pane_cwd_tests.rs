//! Reading each pane's working directory, and what of it is saved for
//! the next cold boot.

use crate::boot_assembly_tests::Sandbox;
use crate::window_state_tests::{app_in, app_with, win};
use crate::*;
use marspot::state::{SavedPane, SavedWindowLayout};
use marspot_term::session_registry as reg;
use marspot_term::test_env::{sandbox_state_dir, StateSandbox};

fn assert_sandboxed(sandbox: &StateSandbox) {
    assert!(marspot::state::state_file_path().starts_with(sandbox.path()), "state path is not in this test's sandbox");
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A sweep that is due and whose save is due too.
fn sweep_and_save(app: &mut CoreApp) {
    app.last_cwd_sweep = Instant::now() - CWD_SWEEP_INTERVAL;
    app.last_cwd_save = Instant::now() - CWD_SAVE_MIN_GAP;
    app.cwd_save_pending = true;
    app.sweep_pane_cwds();
}

fn saved_cwd(sid: u64) -> String {
    let saved = marspot::state::read().expect("state written");
    saved.windows.iter().flat_map(|w| &w.panes).find(|p| p.sid == sid).expect("pane saved").last_cwd.clone()
}

fn work_dir(sb: &Sandbox) -> String {
    let d = sb.dir().join("work");
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap().to_string_lossy().into_owned()
}

/// Write a registry entry for `sid` naming session process `l3` and
/// shell `shell`, the two fields `resolve_pane_cwd` reads.
fn write_entry(sid: u64, l3: i32, shell: i32) {
    let e = reg::SessionEntry {
        id: sid,
        pid: l3,
        socket: reg::session_socket_path(sid),
        cols: 80,
        rows: 24,
        title: String::new(),
        cwd: String::new(),
        proto_version: reg::PROTO_VERSION,
        created_at_unix: 1,
        shm_name: String::new(),
        shell_child_pid: shell,
        build: String::new(),
        stamps_regions: false,
        shadow_of: 0,
    };
    reg::write_session_entry(&e).expect("entry.toml");
}

/// The test process as a pane's shell: the process that started it
/// stands in for the L3.
pub(crate) fn write_entry_with_child_pid(sandbox: &StateSandbox, sid: u64, pid: i32) {
    assert_sandboxed(sandbox);
    write_entry(sid, unsafe { libc::getppid() }, pid);
}

fn cwd_string() -> String {
    std::env::current_dir()
        .expect("cwd")
        .to_string_lossy()
        .into_owned()
}

/// First resolve reports a change (nothing was cached); the second
/// one must report *none*.  The sweep turns that bool into
/// `needs_render`, so a `true` on an unchanged cwd would mean a
/// frame per second forever with the user's hands off the keyboard.
#[test]
fn resolving_an_unchanged_cwd_reports_no_change() {
    let sandbox = sandbox_state_dir();
    let sid = 7701;
    write_entry_with_child_pid(&sandbox, sid, std::process::id() as i32);
    let mut app = app_with(&sandbox, vec![win(1, vec![Pane::new_vacant(sid, 80, 24)])]);

    assert!(app.resolve_pane_cwd(sid), "first resolve = new value");
    assert_eq!(app.pane_cwds.get(&sid), Some(&cwd_string()));
    assert_eq!(
        app.shell_child_pids.get(&sid).map(|p| p.0),
        Some(std::process::id() as i32),
        "resolved pid gets cached so the sweep skips entry.toml"
    );
    assert!(!app.resolve_pane_cwd(sid), "unchanged cwd = no repaint owed");
}

/// A pid that no longer resolves must not blank the cached cwd (an
/// L3 mid-execv briefly has no child), and must be dropped from the
/// cache so the next attempt re-reads entry.toml.
#[test]
fn a_dead_cached_pid_is_dropped_and_the_entry_reread() {
    let sandbox = sandbox_state_dir();
    let sid = 7702;
    write_entry_with_child_pid(&sandbox, sid, std::process::id() as i32);
    let mut app = app_with(&sandbox, vec![win(1, vec![Pane::new_vacant(sid, 80, 24)])]);
    app.pane_cwds.insert(sid, "/somewhere/known".into());
    // Above any plausible pid: proc_pidinfo says "no such process".
    app.shell_child_pids.insert(sid, (i32::MAX, 0));

    assert!(
        app.resolve_pane_cwd(sid),
        "falls back to entry.toml and lands on the live cwd"
    );
    assert_eq!(app.pane_cwds.get(&sid), Some(&cwd_string()));
    assert_eq!(
        app.shell_child_pids.get(&sid).map(|p| p.0),
        Some(std::process::id() as i32)
    );

    // Now make the entry unreadable too: the last known cwd has to
    // survive rather than degrade into an empty title.
    let _ = std::fs::remove_file(
        marspot_term::session_registry::session_dir(sid).join("entry.toml"),
    );
    app.shell_child_pids.insert(sid, (i32::MAX, 0));
    assert!(!app.resolve_pane_cwd(sid), "unresolvable = no change");
    assert_eq!(
        app.pane_cwds.get(&sid),
        Some(&cwd_string()),
        "an unresolvable pane keeps its last known cwd"
    );
    assert!(
        !app.shell_child_pids.contains_key(&sid),
        "a pid that stopped resolving must not stay cached"
    );
}

/// The sweep repaints a window only when one of its panes actually
/// moved, and does nothing at all inside `CWD_SWEEP_INTERVAL`.
#[test]
fn sweep_repaints_only_on_a_real_move_and_respects_its_interval() {
    let sandbox = sandbox_state_dir();
    let sid = 7703;
    write_entry_with_child_pid(&sandbox, sid, std::process::id() as i32);
    let mut app = app_with(&sandbox, vec![win(1, vec![Pane::new_vacant(sid, 80, 24)])]);

    app.sweep_pane_cwds();
    assert_eq!(app.pane_cwds.get(&sid), Some(&cwd_string()));
    assert!(app.windows[0].needs_render, "first fill owes a frame");

    // Steady state: nothing moved, so nothing repaints.
    app.windows[0].needs_render = false;
    app.last_cwd_sweep = Instant::now() - CWD_SWEEP_INTERVAL;
    app.sweep_pane_cwds();
    assert!(
        !app.windows[0].needs_render,
        "an unchanged sweep must not wake the renderer"
    );

    // A pane that moved: the sweep notices and owes a frame.
    app.pane_cwds.insert(sid, "/moved/away".into());
    app.last_cwd_sweep = Instant::now() - CWD_SWEEP_INTERVAL;
    app.sweep_pane_cwds();
    assert_eq!(app.pane_cwds.get(&sid), Some(&cwd_string()));
    assert!(app.windows[0].needs_render, "a moved cwd owes a frame");

    // Same move again, but the interval has not elapsed: the sweep
    // is a no-op, poisoned value and all.
    app.windows[0].needs_render = false;
    app.pane_cwds.insert(sid, "/moved/away".into());
    app.sweep_pane_cwds();
    assert_eq!(
        app.pane_cwds.get(&sid).map(String::as_str),
        Some("/moved/away"),
        "sweep inside the interval must not issue syscalls"
    );
    assert!(!app.windows[0].needs_render);
}

/// The save rate limit may delay a persist, never drop one.  Pinned
/// because dropping it is not hypothetical: the first live install
/// of this sweep wrote `last_cwd = ""` for the second window's two
/// panes and then never corrected it — their cwds were filled one
/// sweep after boot, inside the gap that had just been consumed by
/// the boot save, and no later sweep had anything new to report.
#[test]
fn a_move_inside_the_save_gap_is_deferred_not_dropped() {
    let sandbox = sandbox_state_dir();
    let sid = 7704;
    write_entry_with_child_pid(&sandbox, sid, std::process::id() as i32);
    let mut app = app_with(&sandbox, vec![win(1, vec![Pane::new_vacant(sid, 80, 24)])]);
    // Something else just saved (boot, spawn, focus change).
    app.last_cwd_save = Instant::now();

    app.sweep_pane_cwds();
    assert_eq!(app.pane_cwds.get(&sid), Some(&cwd_string()));
    assert!(
        app.cwd_save_pending,
        "the fill still owes a persist once the gap elapses"
    );

    // Later sweeps find nothing new; the debt must survive them.
    app.last_cwd_sweep = Instant::now() - CWD_SWEEP_INTERVAL;
    app.sweep_pane_cwds();
    assert!(app.cwd_save_pending, "an idle sweep must not clear the debt");

    app.last_cwd_sweep = Instant::now() - CWD_SWEEP_INTERVAL;
    app.last_cwd_save = Instant::now() - CWD_SAVE_MIN_GAP;
    app.sweep_pane_cwds();
    assert!(!app.cwd_save_pending, "gap elapsed → debt settled");
    let saved = marspot::state::read().expect("state written");
    assert_eq!(
        saved.windows[0].panes[0].last_cwd,
        cwd_string(),
        "the deferred save persists the cwd it was holding"
    );
}

/// A live process that is not the recorded session's child gives no
/// directory: after a restart an entry from the earlier boot names pids
/// that daemons working in `/` now have.
#[test]
fn a_live_pid_that_is_not_the_sessions_child_is_not_read() {
    let sandbox = sandbox_state_dir();
    let sid = 7705;
    // launchd is alive and did not start this process
    write_entry(sid, 1, std::process::id() as i32);
    let mut app = app_with(&sandbox, vec![win(1, vec![Pane::new_vacant(sid, 80, 24)])]);
    app.pane_cwds.insert(sid, "/the/known/one".into());
    assert!(!app.resolve_pane_cwd(sid));
    assert_eq!(app.pane_cwds.get(&sid).map(String::as_str), Some("/the/known/one"));
    assert!(!app.shell_child_pids.contains_key(&sid), "a refused pid is not cached");
    assert_eq!(read_shell_child_pid(sid), None);

    // the same pid through the cache is refused too
    app.shell_child_pids.insert(sid, (std::process::id() as i32, 1));
    assert!(!app.resolve_pane_cwd(sid));
    assert_eq!(app.pane_cwds.get(&sid).map(String::as_str), Some("/the/known/one"));
}

/// A real session's shell ends and its pids then name other processes:
/// the saved directory stays the one the shell had.
#[test]
fn a_shell_that_ended_leaves_its_saved_directory_alone() {
    let sb = Sandbox::new();
    let dir = work_dir(&sb);
    let (tx, _rx) = marspot_term::mailbox::channel();
    let sid = reg::allocate_next_session_id().unwrap();
    let pane = spawn_l3_pane_with_cwd(60, 16, sid, &dir, &tx).expect("real L3 spawn (is marspot-session built?)");
    let mut app = app_in(sb.dir(), vec![win(1, vec![pane])]);
    wait_for("the shell's directory", || {
        app.resolve_pane_cwd(sid);
        app.pane_cwds.get(&sid) == Some(&dir)
    });
    let e = reg::read_session_entry(sid).unwrap();
    sb.own(e.pid);
    sweep_and_save(&mut app);
    assert_eq!(saved_cwd(sid), dir);

    unsafe { libc::kill(e.shell_child_pid, libc::SIGKILL) };
    wait_for("the shell to end", || marspot_proc::pane_cwd_under(e.shell_child_pid, e.pid).is_none());
    // the session takes its directory away once its shell has ended; the
    // entry written below must not race that removal
    wait_for("the session to remove its directory", || !reg::session_dir(sid).exists());
    // its pids now name this process, which works elsewhere
    let me = std::process::id() as i32;
    reg::write_session_entry(&reg::SessionEntry { shell_child_pid: me, ..e.clone() }).unwrap();
    app.shell_child_pids.insert(sid, (me, e.pid));
    sweep_and_save(&mut app);
    assert_eq!(app.pane_cwds.get(&sid), Some(&dir));
    assert_eq!(saved_cwd(sid), dir, "the saved directory is the shell's, not another process's");
}

/// Cold restore with an entry left by the previous boot: the new shell
/// starts in the saved directory and that directory is what is saved
/// again, never the directory of whatever process got the old pids.
#[test]
fn a_cold_restore_keeps_the_saved_directory_exactly() {
    let sb = Sandbox::new();
    let dir = work_dir(&sb);
    let sid = reg::allocate_next_session_id().unwrap();
    write_entry(sid, 1, std::process::id() as i32);
    let layout = SavedWindowLayout { key: 0,
        grid_cols: 1,
        grid_rows: 1,
        focused_idx: 0,
        panes: vec![SavedPane { sid, last_cwd: dir.clone(), ..Default::default() }],
    };
    let mut app = app_in(sb.dir(), vec![win(1, vec![Pane::new_vacant(sid, 80, 24)])]);
    // the sweep that ran before the new L3 wrote its entry
    sweep_and_save(&mut app);
    assert_eq!(app.pane_cwds.get(&sid), None, "the old entry's pids gave no directory");

    let (tx, _rx) = marspot_term::mailbox::channel();
    let (panes, _) = assemble_panes_at_boot(Some(&layout), 1, 60, 16, &tx, Sweep::Full, &Default::default());
    assert_eq!(panes[0].session().shelld_session_id(), Some(sid));
    sb.own(reg::read_session_entry(sid).unwrap().pid);
    app.windows[0].panes = panes;
    wait_for("the restored shell's directory", || {
        app.resolve_pane_cwd(sid);
        app.pane_cwds.get(&sid) == Some(&dir)
    });
    sweep_and_save(&mut app);
    assert_eq!(saved_cwd(sid), dir);
}
