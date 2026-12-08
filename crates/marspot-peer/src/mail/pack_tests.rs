//! Which fsyncs a message costs, in what order, on real files: an
//! acknowledged message's text and line are on the drive before its
//! answer, and a step that answers nobody syncs nothing.

use std::fs;
use std::io::Write;

use super::book::Book;
use super::event::day_of;
use super::log_tests::{Dir, T0, reopen, submit, take};
// T0 is 22:13 UTC: every step below stays on its day
const MIN: super::event::Ms = 60_000;
use super::step::Input;
use super::store::RETENTION;

/// A message asked, answered by a relay and the answer read.
fn exchange(b: &mut Book, q: &str, at: super::event::Ms, n: &mut u32) -> String {
    take(b, submit(q, "a#1", "b#2", &format!("asked {q}")), at, n);
    take(b, Input::HandOk { id: q.into(), session: "s".into() }, at + 1, n);
    take(b, Input::TurnStarted { pane: "b#2".into(), turn: q.into(), ids: vec![q.into()], opened: vec![] }, at + 2, n);
    take(b, Input::TurnEnded { pane: "b#2".into(), turn: q.into(), text: Some(format!("answer to {q}")), who: None }, at + 3, n);
    let a = format!("gen-{n}");
    take(b, Input::HandOk { id: a.clone(), session: "s".into() }, at + 4, n);
    take(b, Input::TurnStarted { pane: "a#1".into(), turn: a.clone(), ids: vec![a.clone()], opened: vec![] }, at + 5, n);
    a
}

#[test]
fn a_message_costs_its_texts_one_fsync_and_its_lines_one() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let day = day_of(T0);
    let (bodies, log) = (d.0.join("bodies"), d.0.join(format!("{day}.log")));
    let pack = bodies.join(&day).join("pack");
    b.log.syncs.seen.clear();
    let mut n = 0;
    take(&mut b, submit("q0", "a#1", "b#2", "first"), T0, &mut n);
    assert_eq!(b.log.syncs.seen, [bodies.clone(), bodies.join(&day), d.0.clone(), pack.clone(), log.clone()], "a new day's names, then the text, then the line");

    b.log.syncs.seen.clear();
    let a1 = exchange(&mut b, "q1", T0 + MIN, &mut n);
    assert_eq!(b.log.syncs.seen, [pack.clone(), log.clone()], "the question; the relayed answer answers nobody and syncs nothing");

    b.log.syncs.seen.clear();
    take(&mut b, submit("q2", "a#1", "b#2", "third"), T0 + 2 * MIN, &mut n);
    assert_eq!(b.log.syncs.seen, [pack.clone(), log.clone()], "the next acknowledgement takes the relay's text and line with it");

    assert_eq!(b.log.read_body(T0, "q0").unwrap(), "first");
    assert_eq!(b.log.read_body(T0 + MIN, "q1").unwrap(), "asked q1");
    let relay = b.log.read_body(T0 + MIN, &a1).unwrap();
    assert!(relay.contains("answer to q1"), "{relay}");
    drop(b);
    let b = Book::open(&d.0, RETENTION).unwrap();
    assert_eq!(b.log.read_body(T0 + MIN, &a1).unwrap(), relay, "found by walking the pack after a restart");
    assert_eq!(b.log.read_body(T0 + 2 * MIN, "q2").unwrap(), "third");
}

#[test]
fn a_text_cut_short_by_a_crash_is_cut_and_the_next_one_reads() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let mut n = 0;
    take(&mut b, submit("q0", "a#1", "b#2", "whole"), T0, &mut n);
    drop(b);
    let pack = d.0.join("bodies").join(day_of(T0)).join("pack");
    let whole = fs::metadata(&pack).unwrap().len();
    let mut f = fs::OpenOptions::new().append(true).open(&pack).unwrap();
    f.write_all(&super::pack::record("q1", "never finished")[..20]).unwrap();
    drop(f);
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    assert_eq!(fs::metadata(&pack).unwrap().len(), whole);
    take(&mut b, submit("q2", "a#1", "b#2", "after"), T0 + 1, &mut n);
    drop(b);
    let b = Book::open(&d.0, RETENTION).unwrap();
    assert_eq!(b.log.read_body(T0, "q0").unwrap(), "whole");
    assert_eq!(b.log.read_body(T0, "q2").unwrap(), "after");
    assert!(b.log.read_body(T0, "q1").is_err());
    assert!(reopen(&d).open.contains_key("q2"));
}

#[test]
fn a_text_an_earlier_build_wrote_to_its_own_file_still_reads() {
    let d = Dir::new();
    let dir = d.0.join("bodies").join(day_of(T0));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("old"), "from before").unwrap();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let mut n = 0;
    take(&mut b, submit("new", "a#1", "b#2", "packed"), T0, &mut n);
    assert_eq!(b.log.read_body(T0, "old").unwrap(), "from before");
    assert_eq!(b.log.read_body(T0, "new").unwrap(), "packed");
}

#[test]
fn texts_and_lines_left_unsynced_on_a_day_are_synced_when_the_next_day_begins() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let mut n = 0;
    let relay = exchange(&mut b, "q1", T0, &mut n);
    let next = T0 + 2 * 60 * MIN;
    let (old, new) = (day_of(T0), day_of(next));
    assert_ne!(old, new);
    let bodies = d.0.join("bodies");
    let at = |day: &str| (bodies.join(day).join("pack"), d.0.join(format!("{day}.log")));
    let ((old_pack, old_log), (new_pack, new_log)) = (at(&old), at(&new));

    b.log.syncs.seen.clear();
    take(&mut b, submit("q2", "a#1", "b#2", "next day"), next, &mut n);
    assert_eq!(
        b.log.syncs.seen,
        [old_pack, bodies.clone(), bodies.join(&new), old_log, d.0.clone(), new_pack, new_log],
        "the relay's text and line left on the old day reach the drive before the new day's"
    );
    assert!(b.log.read_body(T0, &relay).unwrap().contains("answer to q1"));
}
