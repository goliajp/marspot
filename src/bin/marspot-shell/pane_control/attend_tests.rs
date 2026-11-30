//! Each test runs in its own process (nextest), so the counters start
//! at zero in each.

use super::*;
use marspot::alloc_count::counted;

const H0: i64 = 1_795_532_400;

#[test]
fn attend_counts_keys_per_pane_and_hour_without_allocating() {
    assert!(take_hour(H0 + 10).is_empty(), "the first scan only names the hour");
    focus_moved(5);
    let (t, ()) = counted(|| {
        for _ in 0..1000 {
            key_pressed();
        }
    });
    assert_eq!(t.allocs, 0, "the key path allocated; the first:\n{}", t.first.unwrap_or_default());
    focus_moved(6);
    key_pressed();
    key_pressed();
    focus_moved(0);
    key_pressed();
    assert!(take_hour(H0 + 3599).is_empty(), "the hour has not ended");
    let got: Vec<(u64, u64, i64)> = take_hour(H0 + 3605).iter().map(|a| (a.sid, a.keys, a.hour)).collect();
    assert_eq!(got, [(5, 1000, H0), (6, 2, H0)], "keys with no pane focused belong to none");
    assert!(take_hour(H0 + 3700).is_empty(), "an hour is taken once");
    focus_moved(6);
    key_pressed();
    let got: Vec<(u64, u64, i64)> = take_hour(H0 + 7300).iter().map(|a| (a.sid, a.keys, a.hour)).collect();
    assert_eq!(got, [(6, 1, H0 + 3600)]);
}

#[test]
fn attend_panes_past_the_table_share_its_last_row() {
    assert!(take_hour(H0).is_empty());
    for sid in 1..=(ROWS as u64 + 3) {
        focus_moved(sid);
        key_pressed();
    }
    focus_moved(0);
    let got = take_hour(H0 + HOUR);
    assert_eq!(got.len(), ROWS);
    assert_eq!((got[ROWS - 1].sid, got[ROWS - 1].keys), (0, 4));
    assert_eq!(got.iter().map(|a| a.keys).sum::<u64>(), ROWS as u64 + 3);
}
