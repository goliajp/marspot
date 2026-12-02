use super::*;
use crate::state::{SavedPane, SavedState, read, write};

fn record(key: u64, sids: &[u64]) -> SavedWindowLayout {
    let panes = sids.iter().map(|&sid| SavedPane { sid, ..Default::default() }).collect();
    SavedWindowLayout { grid_cols: 1, grid_rows: 1, focused_idx: 0, panes, key }
}

fn keys(w: &[SavedWindowLayout]) -> Vec<u64> {
    w.iter().map(|w| w.key).collect()
}

#[test]
fn keys_round_trip_and_a_file_without_them_reads_as_unknown() {
    let _sandbox = crate::test_env::sandbox_state_dir();
    let s = SavedState { windows: vec![record(7, &[1]), record(9, &[2])], key_window: 1 };
    write(&s).unwrap();
    assert_eq!(keys(&read().unwrap().windows), [7, 9]);

    // what an older build wrote: the same body, no trailer
    let body = std::fs::read(crate::state::state_file_path()).unwrap();
    std::fs::write(crate::state::state_file_path(), &body[..body.len() - (6 + 16)]).unwrap();
    let old = read().unwrap();
    assert_eq!(keys(&old.windows), [0, 0]);
    assert_eq!(old.windows[1].panes[0].sid, 2, "the layout itself still reads");
}

#[test]
fn closed_list_keeps_the_newest_up_to_its_cap() {
    let _sandbox = crate::test_env::sandbox_state_dir();
    assert!(read_closed_windows().is_empty());
    for k in 1..=(CLOSED_CAP as u64 + 3) {
        remember_closed_window(k).unwrap();
    }
    remember_closed_window(0).unwrap();
    remember_closed_window(CLOSED_CAP as u64).unwrap();
    let got = read_closed_windows();
    assert_eq!(got.len(), CLOSED_CAP);
    assert_eq!(got.first(), Some(&4));
    assert_eq!(got.last(), Some(&(CLOSED_CAP as u64 + 3)));
}

/// Two closed windows between open ones, and a closed first window:
/// only records carrying a closed key go, and no session of an open
/// window is named for ending.
#[test]
fn only_records_with_a_closed_key_are_dropped() {
    let mut w = vec![record(1, &[10]), record(2, &[20, 21]), record(3, &[30]), record(4, &[40]), record(5, &[50])];
    let sids = drop_closed(&mut w, &[1, 2, 4, 99]);
    assert_eq!(keys(&w), [3, 5], "the open windows keep their order");
    assert_eq!(sids, [10, 20, 21, 40]);

    // a keyless record (an older build's) is never dropped, and a sid a
    // remaining record also names is not ended
    let mut w = vec![record(0, &[10]), record(6, &[11, 12]), record(7, &[12])];
    let sids = drop_closed(&mut w, &[0, 6]);
    assert_eq!(keys(&w), [0, 7]);
    assert_eq!(sids, [11]);
}

#[test]
fn fresh_keys_are_never_unknown_and_do_not_repeat() {
    let a: Vec<u64> = (0..64).map(|_| fresh_key()).collect();
    assert!(a.iter().all(|k| *k != 0));
    let mut b = a.clone();
    b.sort_unstable();
    b.dedup();
    assert_eq!(b.len(), a.len());
}
