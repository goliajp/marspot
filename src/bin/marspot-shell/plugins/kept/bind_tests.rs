//! Binds that are pending: a pane opened again while the rows are
//! locked is on file as pending before its bind is tried, so a close of
//! it in that wait asks first and takes the row away; a close of such a
//! pane later does the same; and what a shell process left pending is
//! taken over by the next.

use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use marspot_term::kept_panes;

use super::tests::{kimi_row, logged, obs, plugin, session_dir, settled, world};
use super::{Ident, OPEN_GRACE};
use crate::plugins::l3_support_tests::until;

/// The rows' lock, held as another shell process or a peer would hold it.
fn hold_rows_lock() -> std::fs::File {
    let path = marspot_term::paths::state_root().join("kept-panes.lock");
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).unwrap();
    // SAFETY: `f` is an open descriptor; the lock goes when it closes
    assert_eq!(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) }, 0);
    f
}

#[test]
fn a_pane_closed_while_its_bind_waits_for_the_lock_takes_its_row_away_and_is_not_opened_again() {
    let w = world("kept-bindorder");
    kept_panes::keep(kimi_row(Some(98))).unwrap();
    let mut p = plugin(&w.host);
    p.io.as_ref().unwrap().settle();
    session_dir(980);
    let held = hold_rows_lock();
    let io = p.io.as_ref().unwrap();
    assert!(io.open(Ident::Sid(98), &kimi_row(Some(98)), Arc::new(|_, _| Ok(980))));
    let deadline = Instant::now() + Duration::from_secs(10);
    while kept_panes::read_pending().is_empty() {
        assert!(Instant::now() < deadline, "the pending bind was never put on file");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(io.found().opened.is_empty(), "the pending bind is on file while the bind still waits for the lock");
    assert_eq!(kept_panes::read_pending(), vec![(kimi_row(Some(98)), 980)]);
    kept_panes::refresh();
    assert!(kept_panes::known(980), "so the core asks before closing the new pane");
    // the user closes it; the close and the bind take the lock in turn
    drop(held);
    assert!(kept_panes::forget_sid(980).unwrap(), "the close takes the row away");
    io.settle();
    assert!(kept_panes::read().is_empty(), "{:?}", kept_panes::read());
    std::fs::remove_dir_all(marspot_term::session_registry::session_dir(980)).unwrap();
    until("the pending bind to be dropped", || {
        settled(&mut p, &w.host, &obs(&[]));
        (p.io.as_ref().unwrap().found().pending.is_empty() && kept_panes::read_pending().is_empty()).then_some(())
    });
    p.gone.values_mut().for_each(|t| *t = Instant::now() - OPEN_GRACE * 2);
    settled(&mut p, &w.host, &obs(&[]));
    assert!(p.rows.is_empty() && p.gone.is_empty(), "nothing is left to open: {:?}", p.rows);
    assert_eq!(logged(&w.host, "open"), 0, "the close is not undone");
}

#[test]
fn closing_a_pane_opened_again_while_its_bind_is_pending_takes_its_row_away_and_it_is_not_opened_again() {
    let w = world("kept-closepending");
    kept_panes::keep(kimi_row(Some(96))).unwrap();
    let mut p = plugin(&w.host);
    p.io.as_ref().unwrap().settle();
    let lock = marspot_term::paths::state_root().join("kept-panes.lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    session_dir(960);
    let io = p.io.as_ref().unwrap();
    assert!(io.open(Ident::Sid(96), &kimi_row(Some(96)), Arc::new(|_, _| Ok(960))));
    io.settle();
    assert_eq!(kept_panes::read_pending(), vec![(kimi_row(Some(96)), 960)], "the pending bind is on file");
    kept_panes::refresh();
    assert!(kept_panes::known(960), "so the core asks before closing the new pane");
    settled(&mut p, &w.host, &obs(&[960]));
    assert!(p.open.contains(&960), "the keeper's thread says the new pane is open");
    // the pane is closed; whether its bind got written
    // first or not, the row it was opened for goes
    std::fs::remove_dir(&lock).unwrap();
    assert!(kept_panes::forget_sid(960).unwrap(), "what a close over the socket or in the app does");
    assert!(kept_panes::read().is_empty(), "{:?}", kept_panes::read());
    std::fs::remove_dir_all(marspot_term::session_registry::session_dir(960)).unwrap();
    until("the pending bind to be dropped", || {
        settled(&mut p, &w.host, &obs(&[]));
        (p.io.as_ref().unwrap().found().pending.is_empty() && kept_panes::read_pending().is_empty()).then_some(())
    });
    p.gone.values_mut().for_each(|t| *t = Instant::now() - OPEN_GRACE * 2);
    settled(&mut p, &w.host, &obs(&[]));
    assert!(p.rows.is_empty() && p.gone.is_empty(), "nothing is left to open: {:?}", p.rows);
    assert_eq!(logged(&w.host, "open"), 0);
}

#[test]
fn binds_a_shell_process_left_pending_are_taken_over_by_the_next() {
    let w = world("kept-pendingnext");
    kept_panes::keep(kimi_row(Some(97))).unwrap();
    session_dir(970);
    kept_panes::write_pending(&[(kimi_row(Some(97)), 970)]).unwrap();
    let mut p = plugin(&w.host);
    until("the bind to be written", || (kept_panes::read()[0].sid == Some(970)).then_some(()));
    until("the pending list to be cleared", || {
        settled(&mut p, &w.host, &obs(&[970]));
        kept_panes::read_pending().is_empty().then_some(())
    });
    assert_eq!(logged(&w.host, "open"), 0);
}
