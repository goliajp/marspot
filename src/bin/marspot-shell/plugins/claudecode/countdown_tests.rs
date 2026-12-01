use super::*;

const T0: u64 = 1_000_000_000_000;

fn ask(c: &mut Counts, sid: u64, at_ms: u64, typed: Option<u64>) -> Step {
    c.ask(sid, Row::A1, (6, 9), at_ms, typed, true)
}

#[test]
fn a_count_runs_five_seconds_then_the_move_goes_ahead() {
    let mut c = Counts::default();
    assert_eq!(ask(&mut c, 1, T0, None), Step::Count { restarted: false });
    let card = c.running[&1].card();
    assert_eq!((card.secs, card.row.as_str(), card.from.as_str(), card.to.as_str()), (5, "A1", "P6", "P9"));
    assert_eq!(card.latest_ms, T0 + PUSH_MAX_MS + 5000);
    assert_eq!(ask(&mut c, 1, T0 + 4_999, None), Step::Wait);
    assert_eq!(c.ask(1, Row::A1, (6, 9), T0 + 5_000, None, false), Step::Wait, "an ask that may not end it leaves it at its end");
    match ask(&mut c, 1, T0 + 5_000, None) {
        Step::Done(r) => assert_eq!(r.pushed_s(), 0),
        s => panic!("{s:?}"),
    }
    assert!(c.running.is_empty());
}

#[test]
fn typing_starts_the_count_over_but_puts_the_move_off_sixty_seconds_at_most() {
    let mut c = Counts::default();
    ask(&mut c, 1, T0, None);
    let typed = Some;
    assert_eq!(ask(&mut c, 1, T0 + 5_000, typed(T0 + 3_000)), Step::Count { restarted: true });
    assert_eq!(c.running[&1].started_ms, T0 + 5_000);
    assert_eq!(ask(&mut c, 1, T0 + 9_000, typed(T0 + 8_000)), Step::Wait);
    let was = c.running[&1].clone();
    assert_eq!(ask(&mut c, 1, T0 + 10_000, typed(T0 + 4_000)), Step::Done(was), "a key before this count does not count");
    ask(&mut c, 2, T0, None);
    let mut at = T0;
    let mut restarts = 0;
    loop {
        at += 5_000;
        match ask(&mut c, 2, at, typed(at)) {
            Step::Count { restarted: true } => restarts += 1,
            Step::Done(r) => {
                assert!(r.pushed_s() <= PUSH_MAX_MS / 1000);
                break;
            }
            s => panic!("{s:?}"),
        }
    }
    assert_eq!(restarts, 11, "typed through: started over until sixty seconds were spent");
}

#[test]
fn a_key_in_the_first_second_of_a_count_starts_it_over() {
    let mut c = Counts::default();
    ask(&mut c, 1, T0 + 300, None);
    // in the same whole second the count started in
    assert_eq!(ask(&mut c, 1, T0 + 5_300, Some(T0 + 800)), Step::Count { restarted: true });
}

#[test]
fn a_target_changed_starts_a_new_count() {
    let mut c = Counts::default();
    ask(&mut c, 1, T0, None);
    assert_eq!(c.ask(1, Row::A1, (6, 7), T0 + 1_000, None, true), Step::Count { restarted: false });
    assert_eq!(c.running[&1].to, 7);
}

#[test]
fn cancels_hold_the_row_three_ten_and_thirty_minutes_then_stop_it() {
    let mut c = Counts::default();
    let now = (T0 / 1000) as i64;
    let mut at = now;
    for (n, wait) in RETRY_AFTER_S.iter().enumerate() {
        ask(&mut c, 1, at as u64 * 1000, None);
        let (_, r) = c.cancel(1, at, 42).expect("a count ran");
        assert_eq!((r.n as usize, r.due), (n + 1, Some(at + wait)));
        assert_eq!(c.blocked(1, Row::A1, at + wait - 1), (true, None));
        assert_eq!(c.blocked(1, Row::A6, at + wait - 1), (false, None), "only that row");
        assert_eq!(ask(&mut c, 1, (at + wait - 1) as u64 * 1000, None), Step::Blocked);
        assert_eq!(c.blocked(1, Row::A1, at + wait), (false, Some(n as u8 + 1)), "judged again, said once");
        assert_eq!(c.blocked(1, Row::A1, at + wait), (false, None));
        at += wait;
    }
    ask(&mut c, 1, at as u64 * 1000, None);
    let (_, r) = c.cancel(1, at, 42).unwrap();
    assert_eq!((r.n, r.due), (4, None), "the fourth cancel stops it");
    assert!(c.stopped(1) && !c.stopped(2));
    assert_eq!(c.blocked(1, Row::A1, at + 100_000), (true, None), "no clock lifts a stop");
    assert_eq!(c.held_sids(at + 100_000).collect::<Vec<_>>(), vec![1]);
    assert_eq!(c.exited(|_| Some(42)), Vec::<u64>::new());
    assert_eq!(c.exited(|_| Some(43)), vec![1], "another claude ends it");
    assert_eq!(c.forget_pane(1), vec![Row::A1]);
    assert!(!c.stopped(1));
}

#[test]
fn a_cancel_with_no_count_running_leaves_nothing() {
    let mut c = Counts::default();
    assert!(c.cancel(1, 100, 1).is_none());
    assert!(c.retry.is_empty());
}

#[test]
fn a_due_retry_no_path_asks_about_is_dropped_and_a_finished_move_clears_its_retry() {
    let mut c = Counts::default();
    let now = (T0 / 1000) as i64;
    ask(&mut c, 1, T0, None);
    c.cancel(1, now, 1);
    let due = now + RETRY_AFTER_S[0];
    assert!(c.end_pass(due + DROP_AFTER_S - 1).1.is_empty(), "not long enough unasked");
    assert_eq!(c.end_pass(due + DROP_AFTER_S).1.len(), 1, "unasked five minutes after due: not needed");

    ask(&mut c, 2, T0, None);
    c.cancel(2, now, 1);
    let at = (due as u64) * 1000;
    assert_eq!(ask(&mut c, 2, at, None), Step::Count { restarted: false });
    assert!(matches!(ask(&mut c, 2, at + 5_000, None), Step::Done(_)));
    assert!(c.retry.is_empty(), "the move was made");
}

#[test]
fn a_count_no_path_asked_for_this_pass_is_taken_back_and_an_unseen_one_said_once() {
    let mut c = Counts::default();
    ask(&mut c, 1, T0, None);
    ask(&mut c, 2, T0, None);
    c.shown(2, T0);
    assert_eq!(c.unseen(T0 + 999), vec![]);
    assert_eq!(c.unseen(T0 + 1_000), vec![(1, Row::A1)]);
    assert_eq!(c.unseen(T0 + 2_000), vec![]);
    assert!(c.end_pass(0).0.is_empty(), "both asked this pass");
    ask(&mut c, 2, T0 + 1_000, None);
    let (gone, _) = c.end_pass(0);
    assert_eq!(gone.iter().map(|g| g.0).collect::<Vec<_>>(), vec![1]);
}

#[test]
fn the_retry_table_reads_back_what_it_wrote_and_skips_what_does_not_read() {
    let mut c = Counts::default();
    ask(&mut c, 7, T0, None);
    c.cancel(7, 100, 55);
    c.ask(8, Row::A6, (2, 3), T0, None, true);
    for _ in 0..4 {
        c.cancel(8, 200, 66);
        c.ask(8, Row::A6, (2, 3), T0, None, true);
    }
    let text = c.encode();
    let back = Counts::decode(&format!("{text}garbage\tA1\n9\tZZ\t1\t2\t1\t1\t-\t1\n"));
    assert_eq!(back.retry.len(), 2);
    assert_eq!(back.retry[&(7, Row::A1)].due, Some(100 + RETRY_AFTER_S[0]));
    assert!(back.stopped(8));
    assert_eq!(back.encode(), text);
}

#[test]
fn the_retry_table_keeps_at_most_its_cap() {
    let mut c = Counts::default();
    for sid in 0..(RETRY_CAP as u64 + 10) {
        ask(&mut c, sid, T0, None);
        c.cancel(sid, sid as i64, 1);
    }
    assert_eq!(c.retry.len(), RETRY_CAP);
    assert!(!c.retry.contains_key(&(0, Row::A1)), "the oldest went first");
}

#[test]
fn two_rows_asking_by_turns_are_declined_two_minutes_after_the_first_asked() {
    let mut c = Counts::default();
    let mut at = T0;
    let rows = [Row::A5, Row::A6];
    let mut n = 0;
    let fresh = loop {
        let s = c.ask(1, rows[n % 2], (6, 9), at, None, true);
        if let Step::Declined { fresh } = s {
            break fresh;
        }
        assert_eq!(s, Step::Count { restarted: false }, "each takes the count from the other");
        n += 1;
        at += 2_000;
    };
    assert!(fresh);
    assert_eq!(at, T0 + SWAP_MAX_MS, "declined once two minutes have gone by");
    assert!(c.running.is_empty(), "nothing is counting");
    assert_eq!(c.ask(1, Row::A5, (6, 9), at + 1_000, None, true), Step::Declined { fresh: false });
    assert_eq!(c.ask(2, Row::A5, (6, 9), at + 1_000, None, true), Step::Count { restarted: false }, "only that pane");
    let after = at + RETRY_AFTER_S[0] as u64 * 1000;
    assert_eq!(c.ask(1, Row::A5, (6, 9), after, None, true), Step::Count { restarted: false }, "asked again after three minutes");
}

#[test]
fn one_row_waiting_on_its_path_is_not_declined() {
    let mut c = Counts::default();
    c.ask(1, Row::A5, (6, 9), T0, None, false);
    assert_eq!(c.ask(1, Row::A5, (6, 9), T0 + 3 * SWAP_MAX_MS, None, false), Step::Wait);
}
