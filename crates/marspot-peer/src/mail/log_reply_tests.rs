//! Replies owed (`reply`) on disk: the snapshot keeps them, and one
//! written before they were kept still serves.

use std::fs;

use super::book::Book;
use super::log_tests::{Dir, T0, reopen, submit, take};
use super::step::Input;
use super::store::RETENTION;

/// b#2 answers a#1, and the turn of a#1 that reads the answer is under
/// way: a#1's next message to b#2 would be its reply.
fn a_reply_owed(b: &mut Book, n: &mut u32) {
    take(b, submit("q", "a#1", "b#2", "?"), T0, n);
    take(b, Input::HandOk { id: "q".into(), session: "s".into() }, T0 + 1, n);
    take(b, Input::TurnStarted { pane: "b#2".into(), turn: "t".into(), ids: vec!["q".into()], opened: vec!["q".into()] }, T0 + 2, n);
    take(b, submit("ans", "b#2", "a#1", "!"), T0 + 3, n);
    take(b, Input::HandOk { id: "ans".into(), session: "s".into() }, T0 + 4, n);
    take(b, Input::TurnStarted { pane: "a#1".into(), turn: "u".into(), ids: vec!["ans".into()], opened: vec!["ans".into()] }, T0 + 5, n);
}

#[test]
fn replies_owed_come_back_the_same_from_the_snapshot_and_from_the_whole_record() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let mut n = 0;
    a_reply_owed(&mut b, &mut n);
    b.log.snapshot(&b.mail).unwrap();
    take(&mut b, submit("q2", "b#2", "a#1", "and?"), T0 + 6, &mut n);
    take(&mut b, Input::HandOk { id: "q2".into(), session: "s".into() }, T0 + 7, &mut n);
    take(&mut b, Input::TurnStarted { pane: "a#1".into(), turn: "u2".into(), ids: vec!["q2".into()], opened: vec![] }, T0 + 8, &mut n);
    let live = (b.mail.open.clone(), b.mail.replying.clone());
    assert_eq!(live.1.len(), 1, "{:?}", live.1);
    drop(b);
    let m = reopen(&d);
    assert_eq!((m.open, m.replying), live.clone(), "snapshot plus the record after it");
    fs::remove_file(d.0.join("open.snapshot")).unwrap();
    let m = reopen(&d);
    assert_eq!((m.open, m.replying), live, "the record alone");
}

/// A snapshot written before replies were kept has no `replying`: it
/// still serves, with none owed.
#[test]
fn a_snapshot_from_before_replies_were_kept_reads_with_none() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let mut n = 0;
    a_reply_owed(&mut b, &mut n);
    b.log.snapshot(&b.mail).unwrap();
    let open = b.mail.open.clone();
    drop(b);
    let path = d.0.join("open.snapshot");
    let mut v = crate::json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    v.set("replying", crate::json::Value::Null);
    let old = v.to_json().replace(r#","replying":null"#, "");
    assert!(!old.contains("replying"), "{old}");
    fs::write(&path, old).unwrap();
    let m = reopen(&d);
    assert_eq!(m.open, open, "the snapshot was used");
    assert!(m.replying.is_empty());
}
