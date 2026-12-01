use super::*;

#[test]
fn web_pane_registry_lines_round_trip_and_bad_ones_are_passed_over() {
    let a = Entry { session: 7, page: 3, scroll: (0, 1600), url: "file:///a b.html".into() };
    let b = Entry { session: 9, page: 0, scroll: (12, 0), url: "https://x.test/?q=1 2".into() };
    let text = render(&[a.clone(), b.clone()]);
    assert_eq!(parse(&text), vec![a.clone(), b]);
    let junk = "\nx 1 2 3 u\n0 1 2 3 u\n7 1 2 3\n8 99999999999 0 0 u\n7 5 5 5 dup\n";
    assert_eq!(parse(&format!("{text}{junk}")).len(), 2, "bad lines and a second entry of a session are passed over");
}

#[test]
fn web_pane_registry_a_scroll_is_written_once_still_or_at_the_lag() {
    let t = Instant::now();
    let s = Duration::from_secs;
    let b = |since, last| Book { since: Some(t + s(since)), last: Some(t + s(last)), ..Book::EMPTY };
    assert_eq!(b(0, 10).due(), Some(t + s(11)), "a second after the last change");
    assert_eq!(b(0, 40).due(), Some(t + MAX_LAG), "changing for longer than the lag");
    assert_eq!(Book::default().due(), None);
}

#[test]
fn web_pane_registry_a_new_pane_is_written_at_once_and_nothing_after_the_freeze() {
    let t = Instant::now();
    let mut b = Book::EMPTY;
    b.changed(false, t);
    b.changed(true, t + Duration::from_millis(5));
    assert_eq!(b.due(), Some(t), "an urgent change is due at once, not a second after");
    assert!(b.take().0.is_some() && b.due().is_none() && b.take().0.is_none(), "taken once");
    b.changed(true, t);
    b.frozen = true;
    assert_eq!((b.due(), b.take().0), (None, None), "a frozen book writes nothing");
}

#[test]
fn web_pane_registry_reads_no_more_than_the_cap() {
    let many: Vec<Entry> = (1..=MAX_PANES as u64 + 5).map(|s| Entry { session: s, page: 1, scroll: (0, 0), url: "u".into() }).collect();
    assert_eq!(parse(&render(&many)).len(), MAX_PANES);
}

#[test]
fn web_pane_registry_keeps_an_address_that_cannot_be_written_down_out() {
    assert!(fits("file:///a.html") && !fits("a\nb") && !fits(&"x".repeat(madcawl_wire::input::MAX_URL + 1)));
}

/// A core quitting normally ends its loop and then drops its panes; the
/// next core must still find them in the file, or their slots come back
/// as terminals.
#[test]
fn web_pane_registry_panes_dropped_after_the_loop_ended_stay_in_the_file() {
    let _sandbox = crate::test_env::sandbox_state_dir();
    let e = Entry { session: 41, page: 2, scroll: (0, 800), url: "file:///p.html".into() };
    set(e.clone());
    write_now();
    assert_eq!(read(), vec![e.clone()], "a registered pane is in the file");
    freeze();
    drop(crate::web_pane::WebPane::new(41, e.url.clone(), 80, 24, Box::new(|| {})));
    remove(41);
    write_now();
    assert_eq!(read(), vec![e], "a pane dropped on the way out keeps its entry");
}

/// The ping before a swap is answered only once a pending scroll is in
/// the file, and the write happens on the writer thread, not the
/// caller's (the core's main thread).
#[test]
fn web_pane_registry_a_retire_ping_is_answered_after_the_writer_wrote() {
    let _sandbox = crate::test_env::sandbox_state_dir();
    let e = Entry { session: 43, page: 2, scroll: (0, 0), url: "file:///p.html".into() };
    set(e.clone());
    scrolled(43, (0, 999));
    let (tx, rx) = std::sync::mpsc::channel();
    write_then(Box::new(move || {
        let _ = tx.send((std::thread::current().id(), read()));
    }));
    let (on, file) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_ne!(on, std::thread::current().id(), "written on the caller's thread");
    assert_eq!(file, vec![Entry { scroll: (0, 999), ..e.clone() }], "answered before the scroll was in the file");

    // nothing pending: answered at once, on the caller's thread
    let (tx, rx) = std::sync::mpsc::channel();
    write_then(Box::new(move || {
        let _ = tx.send(std::thread::current().id());
    }));
    assert_eq!(rx.try_recv(), Ok(std::thread::current().id()));

    // after the freeze nothing is written and the answer is at once
    freeze();
    scrolled(43, (0, 5));
    let (tx, rx) = std::sync::mpsc::channel();
    write_then(Box::new(move || {
        let _ = tx.send(());
    }));
    assert_eq!(rx.try_recv(), Ok(()));
    assert_eq!(read(), vec![Entry { scroll: (0, 999), ..e }]);
}

#[test]
fn web_pane_registry_what_waits_is_handed_over_with_or_without_a_body() {
    let mut b = Book::EMPTY;
    b.waiting.push(Box::new(|| {}));
    let (body, done) = b.take();
    assert!(body.is_none() && done.len() == 1, "nothing to write still runs what waits");
    b.changed(true, Instant::now());
    b.waiting.push(Box::new(|| {}));
    let (body, done) = b.take();
    assert!(body.is_some() && done.len() == 1 && b.waiting.is_empty());
}
