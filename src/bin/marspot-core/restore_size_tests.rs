//! Restored and taken-over sessions drive their PTY at their pane's
//! size.  Real sessions with real shells in the boot-assembly sandbox;
//! the size is what `stty` reads in the shell.

use marspot_term::id_hash::IdSet;
use std::time::{Duration, Instant};

use super::*;

/// The size the core starts every restored session at.
const BOOT: (u16, u16) = (72, 20);

fn screen(pane: &Pane) -> String {
    pane.screen_rows().into_iter().map(|r| r.text).collect::<Vec<_>>().join("\n")
}

fn shown_dims(pane: &Pane) -> (u16, u16) {
    let g = pane.session().grid();
    (g.cols(), g.rows())
}

/// A dead session whose previous life saved a screen of `saved` size.
fn dead_with_screen(saved: (u16, u16)) -> u64 {
    let id = reg::allocate_next_session_id().unwrap();
    write_session_entry(&dead_entry(id)).unwrap();
    let mut t = marspot::terminal::Terminal::new(saved.0, saved.1);
    t.feed(b"from the previous life\r\n");
    std::fs::write(reg::session_dir(id).join("state.bin"), t.serialize_snapshot()).unwrap();
    id
}

fn window(sids: &[u64]) -> SavedWindowLayout {
    SavedWindowLayout { grid_cols: 2, grid_rows: 1, ..saved(&sids.iter().map(|&s| (s, "")).collect::<Vec<_>>()) }
}

fn wait_until(pane: &mut Pane, what: &str, mut done: impl FnMut(&Pane) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        pane.pump();
        if done(pane) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{what}; shown {:?}:\n{}", shown_dims(pane), screen(pane));
}

/// What `stty` in the pane's shell says its terminal is, as cols x rows.
fn pty_size(pane: &mut Pane, tag: &str) -> (u16, u16) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let start = format!("WS{tag}-");
    while Instant::now() < deadline {
        let cmd = format!("clear; printf 'WS{tag}-%s-Z\\n' \"$(stty size | tr ' ' x)\"\r");
        pane.session_mut().forward_inject_input(cmd.as_bytes());
        for _ in 0..100 {
            pane.pump();
            let s = screen(pane);
            let got = s.lines().filter_map(|l| l.split_once(&start)).find_map(|(_, rest)| {
                let (rows, cols) = rest.split_once("-Z")?.0.split_once('x')?;
                Some((cols.trim().parse().ok()?, rows.trim().parse().ok()?))
            });
            if let Some(got) = got {
                return got;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    panic!("the shell never said its size:\n{}", screen(pane));
}

/// Lay the pane out at `cell` as a layout pass does, and wait for the
/// session to show that size.
fn lay_out(pane: &mut Pane, cell: (u16, u16)) {
    pane.resize(cell.0, cell.1);
    wait_until(pane, "the session never showed the pane's size", |p| shown_dims(p) == cell);
}

/// After a restart: two windows of sessions whose saved screens have
/// sizes of their own, each started at the boot size and laid out in
/// a pane of yet another size, one of them the boot size itself.  The
/// session's frames say its PTY's size from the start, each PTY ends
/// at its pane's grid, and a core that takes them over says it again.
#[test]
fn restored_sessions_drive_their_pty_at_their_pane_size_before_and_after_a_core_swap() {
    let _sb = Sandbox::new();
    let (tx, _rx) = marspot_term::mailbox::channel();
    let first = [dead_with_screen((50, 12)), dead_with_screen((90, 30))];
    let second = [dead_with_screen((64, 18)), dead_with_screen((40, 10))];
    let cells: [(u16, u16); 4] = [(81, 23), BOOT, (66, 14), (47, 31)];
    let (w1, w2) = (window(&first), window(&second));
    let reserved: IdSet<u64> = second.iter().copied().collect();

    let (mut panes, reattached) =
        assemble_panes_at_boot(Some(&w1), 2, BOOT.0, BOOT.1, &tx, Sweep::Full, &reserved);
    assert!(reattached.is_empty(), "nothing was alive");
    let (more, _) = assemble_panes_at_boot(Some(&w2), 2, BOOT.0, BOOT.1, &tx, Sweep::Off, &IdSet::default());
    panes.extend(more);
    assert_eq!(pane_sids(&panes), [first, second].concat());
    for pane in &mut panes {
        wait_until(pane, "a restored session showed its saved size, not its PTY's", |p| {
            shown_dims(p) == BOOT && screen(p).contains("from the previous life")
        });
    }
    for (i, (pane, &cell)) in panes.iter_mut().zip(&cells).enumerate() {
        lay_out(pane, cell);
        assert_eq!(pty_size(pane, &format!("a{i}")), cell, "pane {i} after the restart");
    }

    // the core that took over from the one that restored them
    for pane in panes {
        std::mem::forget(pane);
    }
    let (mut panes, reattached) =
        assemble_panes_at_boot(Some(&w1), 2, BOOT.0, BOOT.1, &tx, Sweep::Full, &reserved);
    let (more, more_reattached) =
        assemble_panes_at_boot(Some(&w2), 2, BOOT.0, BOOT.1, &tx, Sweep::Off, &IdSet::default());
    assert_eq!([reattached, more_reattached].concat(), [first, second].concat(), "all taken over");
    panes.extend(more);
    for (i, (pane, &cell)) in panes.iter_mut().zip(&cells).enumerate() {
        lay_out(pane, cell);
        assert_eq!(pty_size(pane, &format!("b{i}")), cell, "pane {i} after the core swap");
    }
    for pane in panes {
        std::mem::forget(pane);
    }
}

/// A session whose PTY was left at another size than its frames show
/// (an image from before frames followed the PTY): the core that takes
/// it over tells it the pane's size, even when the frames already show
/// that size.
#[test]
fn a_taken_over_session_is_told_its_pane_size_even_when_its_frames_show_it() {
    let _sb = Sandbox::new();
    let (tx, _rx) = marspot_term::mailbox::channel();
    let sid = reg::allocate_next_session_id().unwrap();
    let mut pane = spawn_l3_pane_with_cwd(BOOT.0, BOOT.1, sid, "", &tx).expect("real L3 spawn");
    lay_out(&mut pane, (58, 15));
    assert_eq!(pty_size(&mut pane, "c"), (58, 15));
    // the PTY moves behind the session's back; its frames still say 58x15
    pane.session_mut().forward_inject_input(b"stty cols 72 rows 20\r");
    assert_eq!(pty_size(&mut pane, "d"), BOOT);
    assert_eq!(shown_dims(&pane), (58, 15));
    std::mem::forget(pane);

    let (mut panes, reattached) = assemble_panes_at_boot(
        Some(&window(&[sid])),
        1,
        BOOT.0,
        BOOT.1,
        &tx,
        Sweep::Full,
        &IdSet::default(),
    );
    assert_eq!(reattached, [sid]);
    let mut pane = panes.remove(0);
    lay_out(&mut pane, (58, 15));
    assert_eq!(pty_size(&mut pane, "e"), (58, 15), "the core did not say the size again");
    std::mem::forget(pane);
}
