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

fn secs(n: u64) -> std::time::Duration {
    std::time::Duration::from_secs(n)
}

/// The keyboard leaving every pane (the app resigned, so the core says
/// keys go to none) stops the focus clock.
#[test]
fn attend_focus_time_counts_only_while_keys_go_to_the_pane() {
    let t0 = Instant::now();
    assert!(take_hour_at(H0, t0).is_empty());
    focus_moved_at(5, t0);
    focus_moved_at(0, t0 + secs(30));
    focus_moved_at(6, t0 + secs(100));
    focus_moved_at(0, t0 + secs(107));
    let got: Vec<(u64, u64)> = take_hour_at(H0 + HOUR, t0 + secs(600)).iter().map(|a| (a.sid, a.focus_s)).collect();
    assert_eq!(got, [(5, 30), (6, 7)]);
}

/// What the hour counted so far is handed to the next image of the
/// shell, which goes on counting the same hour.
#[test]
fn attend_counts_cross_the_shells_own_exec() {
    let t0 = Instant::now();
    assert!(take_hour_at(H0 + 10, t0).is_empty());
    focus_moved_at(5, t0);
    for _ in 0..3 {
        key_pressed();
    }
    focus_moved_at(6, t0 + secs(20));
    key_pressed();
    let handed = hand_over_at(t0 + secs(30), H0 + 40);
    assert_eq!(handed, format!("{H0};5:3:20000,6:1:10000"));
    let mut cmd = std::process::Command::new("/nonexistent");
    carry(&mut cmd);
    assert!(cmd.get_envs().any(|(k, v)| k == HANDOFF_ENV && v.is_some()), "the exec hook sets it on the command");

    // the next image knows only what was handed over
    *tally() = Tally::new();
    KEYS.store(0, Ordering::Relaxed);
    load(&handed);
    let t1 = t0 + secs(60);
    focus_moved_at(5, t1);
    key_pressed();
    focus_moved_at(0, t1 + secs(5));
    let got: Vec<(u64, u64, u64, i64)> = take_hour_at(H0 + HOUR + 1, t1 + secs(60)).iter().map(|a| (a.sid, a.keys, a.focus_s, a.hour)).collect();
    assert_eq!(got, [(5, 4, 25, H0), (6, 1, 10, H0)]);
}

#[test]
fn attend_reads_what_it_can_of_a_handed_value_and_nothing_else() {
    load(&format!("{H0};7:2:3000:a-later-field,8:1:0"));
    let got: Vec<(u64, u64)> = take_hour_at(H0 + HOUR, Instant::now()).iter().map(|a| (a.sid, a.keys)).collect();
    assert_eq!(got, [(7, 2), (8, 1)], "fields after the third are skipped");
    for bad in [String::new(), "x;1:2:3".into(), format!("{H0};1:2"), format!("{H0};1:two:3")] {
        load(&bad);
        assert!(take_hour_at(H0 + 2 * HOUR, Instant::now()).is_empty(), "{bad:?} loaded");
    }
    let many: Vec<String> = (1..=ROWS as u64 + 5).map(|s| format!("{s}:1:0")).collect();
    load(&format!("{};{}", H0 + 2 * HOUR, many.join(",")));
    assert_eq!(take_hour_at(H0 + 3 * HOUR, Instant::now()).len(), ROWS, "no more rows than the table");
}
