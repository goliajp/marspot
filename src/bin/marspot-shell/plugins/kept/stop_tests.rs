//! The keeper stopped and started again while a start's line was being
//! made on its thread: that start is dropped with the thread, and the
//! keeper goes on starting kept panes.

use marspot_term::kept_panes;
use marspot_term::kept_panes::Kept;

use super::tests::{kimi_row, logged, obs, plugin, session_dir, settled, world};
use super::*;

#[test]
fn a_stop_while_a_start_is_being_made_leaves_the_keeper_able_to_start() {
    let w = world("kept-stop");
    session_dir(86);
    session_dir(87);
    // no account of its own: the line waits on the accounts lock held here
    kept_panes::keep(Kept { profile: None, ..kimi_row(Some(86)) }).unwrap();
    let d = crate::plugins::claudecode::quota::helper_pick::leases::dir().unwrap();
    let lock = marspot_accounts::FileLock::pick(d).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(86);
    p.io.as_ref().unwrap().settle();
    p.look(&w.host, &obs(&[86]));
    assert_eq!(p.building, Some(86));

    p.stop(&w.host);
    p.init(&w.host).unwrap();
    assert_eq!(p.building, None);
    assert!(!p.started.contains(&86), "the dropped start may be made again");
    drop(lock);
    // the new thread's first read is done before 87 is kept: the keeper
    // sees 87 only in a read asked for after the keep
    p.io.as_ref().unwrap().settle();

    kept_panes::keep(Kept { name: Some("ops".into()), ..kimi_row(Some(87)) }).unwrap();
    p.io.as_ref().unwrap().reread(false);
    p.opened_here.insert(87);
    settled(&mut p, &w.host, &obs(&[86, 87]));
    assert!(p.started.contains(&87), "a kept pane is started after the restart");
    let sent: Vec<u64> = w.host.sent.lock().unwrap().iter().map(|(sid, _)| *sid).collect();
    assert_eq!(sent.iter().filter(|s| **s == 87).count() + logged(&w.host, "no_line"), 1, "{sent:?}");
}
