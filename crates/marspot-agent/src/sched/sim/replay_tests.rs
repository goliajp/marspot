//! A replayed trace read as the shell read it: resting as the shell's
//! own busy and rest rows say, the feed in whole points with the window
//! not capped by the week, helpers marked, a pane bound again after a
//! restart alive on.

use super::acct::{KAPPA, Windowed};
use super::script::{Reset, ResetKind};
use super::*;

const TRACE: &str = "\
3610\tread\tagent=windowed sid=0 acct=P1 week=0.5 fable=0.2 week_renews=90000 fable_renews=90000 open=1 measured_at=3600
3620\tpane\tagent=windowed sid=7 acct=P1 class=plain
3620\tturn\tagent=windowed sid=7 acct=P1 state=busy
3900\tuse\tagent=windowed sid=7 acct=P1 class=other pts=0.5
4500\tturn\tagent=windowed sid=7 acct=P1 state=rest
4600\thelper\tagent=windowed id=8 state=started parent=7 account=P1 model=fable-5-2
4601\tpane\tagent=windowed sid=8 acct=P1 class=plain
4700\tuse\tagent=windowed sid=8 acct=P1 class=fable pts=0.5
9000\tpane\tagent=windowed sid=7 class=plain end=1
";

#[test]
fn sched_sim_replay_rests_as_the_shells_rows_say_and_marks_helpers() {
    let s = trace::read(TRACE).expect("a script");
    assert_eq!(s.states.get(&7), Some(&vec![(20, false), (900, true)]), "the busy row and the rest row");
    assert!(s.helpers.contains(&8) && !s.helpers.contains(&7));
    let h = s.panes.iter().find(|p| p.sid == 8).expect("the helper");
    assert!(h.fable_main, "a helper started on Fable is a Fable pane though its pane row says plain");
}

#[test]
fn sched_sim_a_reading_is_whole_points_and_the_window_is_not_capped_by_the_week() {
    let a = Windowed { id: 1, w: 0.123_4, v: KAPPA * 0.6, renew: 7200, lost: false };
    let q = a.read(0, [0.0; 2]);
    assert!((q.r - 0.12).abs() < 1e-9, "{}", q.r);
    assert!((q.f - KAPPA * 0.6).abs() < 1e-9, "{}", q.f);
    assert!(q.open && (q.t - 2.0).abs() < 1e-9);
    let spent = Windowed { w: 0.0, ..a.clone() };
    let q = spent.read(0, [0.0; 2]);
    assert_eq!(q.r, 0.0);
    assert!(!q.open, "an account with its week spent refuses");
    assert!((q.f - KAPPA * 0.6).abs() < 1e-9, "the window left reads as the feed has it, past the week: {}", q.f);
}

/// The shell let go of pane 9 when it started anew and bound it again:
/// it lives on to the record's end, not only to its last turn after
/// the restart's end row.
#[test]
fn sched_sim_a_pane_bound_again_after_a_restart_lives_on() {
    let more = "\
5000\tpane\tagent=windowed sid=9 acct=P1 class=fable
5000\tuse\tagent=windowed sid=9 acct=P1 class=fable pts=0.5
6000\tpane\tagent=windowed sid=9 class=plain end=1
6100\tpane\tagent=windowed sid=9 acct=P1 class=fable
9500\tread\tagent=windowed sid=0 acct=P1 week=0.6 fable=0.3 week_renews=90000 fable_renews=90000 open=1 measured_at=9500
";
    let s = trace::read(&format!("{TRACE}{more}")).expect("a script");
    let nine = s.panes.iter().find(|p| p.sid == 9).expect("pane 9");
    assert_eq!(nine.end, s.end, "alive to the end of the record");
    let seven = s.panes.iter().find(|p| p.sid == 7).expect("pane 7");
    assert_eq!(seven.end, 9000 - s.origin, "an end row no binding follows ends the pane");
}

/// Account 1's readings fall to nothing with its renewal unchanged (a
/// full reset), account 2's Fable share falls alone (a window reset); a
/// reading naming a later renewal is a renewal, not a reset.
#[test]
fn sched_sim_a_replay_resets_an_account_where_its_readings_show_a_reset() {
    let more = "\
3610\tread\tagent=windowed sid=0 acct=P2 week=0.4 fable=0.9 week_renews=90000 fable_renews=90000 open=1 measured_at=3600
5000\tread\tagent=windowed sid=0 acct=P1 week=0.95 fable=0.6 week_renews=90000 fable_renews=90000 open=1 measured_at=5000
6000\tread\tagent=windowed sid=0 acct=P2 week=0.45 fable=0.1 week_renews=90000 fable_renews=90000 open=1 measured_at=6000
8000\tread\tagent=windowed sid=0 acct=P1 week=0.0 fable=0.0 week_renews=90000 fable_renews=90000 open=1 measured_at=7990
8500\tread\tagent=windowed sid=0 acct=P2 week=0.0 fable=0.0 week_renews=700000 fable_renews=700000 open=1 measured_at=8500
";
    let feed = "3700\tread\tsrc=feed agent=windowed acct=P7 window=7d used=0.00 limit=pct resets_at=90000\n";
    let s = trace::read(&format!("{TRACE}{more}{feed}")).expect("a script");
    assert!(s.windowed.iter().all(|a| a.id != 7), "an account only the feed's window rows name is not a full account");
    let origin = s.origin;
    assert_eq!(s.resets, vec![Reset { acct: 2, kind: ResetKind::Window, at: 6000 - origin }, Reset { acct: 1, kind: ResetKind::Full, at: 7990 - origin }]);
    assert_eq!(s.resets_per_day, [0.0; 2], "a policy is not told the resets to come");
    // without the rows the record ran with no reset at all
    assert!(trace::read(TRACE).expect("a script").resets.is_empty());
}
