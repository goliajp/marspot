//! What marspot says to a session from an address nothing listens on.

use super::book::Book;
use super::log_tests::{Dir, T0, submit, take};
use super::machine::HOUR;
use super::machine_tests::{R, T};
use super::step::Input;
use super::store::RETENTION;

/// The turn that read a helper's notice had its text sent to that
/// address as an answer, tried for a day, and its session was then told
/// the answer had not been delivered and to send it itself.
#[test]
fn a_notice_of_the_shells_owes_no_answer_and_its_turn_sends_none() {
    for sender in [super::letter::SHELL_SENDER, super::letter::NOTICE_SENDER] {
        let mut t = T::new();
        t.send("n", &format!("uds:/tmp/cc-socks/{sender}"), R, None);
        t.handed("n", "r1");
        t.turn(R, "t1", &["n"]);
        assert_eq!(t.phase("n"), None, "read, and over");
        let out = t.end(R, "t1", Some("noted"));
        assert!(out.events.is_empty() && out.effects.is_empty(), "{out:?}");
        let out = t.at(25 * HOUR).go(Input::Tick);
        assert!(out.events.is_empty() && out.effects.is_empty(), "{out:?}");
    }
    assert!(!super::letter::from_marspot("uds:/tmp/cc-socks/mp-abcdef-11.sock"));
}

/// The record of a build that took marspot's address for a pane's, once
/// the turn began and once its text waits to be sent there: read by this
/// build, from its snapshot or whole, nothing of it is left to fail.
#[test]
fn a_record_that_waits_to_answer_marspot_is_over_when_read() {
    for ended in [false, true] {
        for snapshot in [false, true] {
            let d = Dir::new();
            let mut b = Book::open(&d.0, RETENTION).unwrap();
            let mut n = 0;
            // as long as marspot's, and a pane's by every rule then and now
            take(&mut b, submit("n", "uds:/tmp/cc-socks/marspot-other.sock", R, "stopped"), T0, &mut n);
            take(&mut b, Input::HandOk { id: "n".into(), session: "r1".into() }, T0 + 1, &mut n);
            take(&mut b, Input::TurnStarted { pane: R.into(), turn: "t1".into(), ids: vec!["n".into()], opened: vec!["n".into()] }, T0 + 2, &mut n);
            if ended {
                take(&mut b, Input::TurnEnded { pane: R.into(), turn: "t1".into(), text: Some("noted".into()), who: None }, T0 + 3, &mut n);
            }
            assert_eq!(b.mail.open.len(), 1 + usize::from(ended), "what waited then");
            if snapshot {
                b.log.snapshot(&b.mail).unwrap();
            }
            drop(b);
            for f in std::fs::read_dir(&d.0).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()) {
                let text = std::fs::read_to_string(&f).unwrap();
                std::fs::write(&f, text.replace("marspot-other.sock", super::letter::SHELL_SENDER)).unwrap();
            }
            assert_eq!(d.0.join("open.snapshot").exists(), snapshot);
            let mut b = Book::open(&d.0, RETENTION).unwrap();
            assert!(b.mail.open.is_empty(), "ended={ended} snapshot={snapshot}: {:?}", b.mail.open);
            let out = b.mail.step(Input::Tick, T0 + 25 * HOUR, &mut || "x".into());
            assert!(out.events.is_empty() && out.effects.is_empty(), "{out:?}");
        }
    }
}
