//! A person's rollback: applied once per stamp, held until a later
//! reset, and kept across a restart.

use super::super::{LADDER_MAX, Ladder, Step, Why, Word};

fn at(step: Step) -> Ladder {
    Ladder { step, since: 10, a_at: Some(5), done: 7, ..Ladder::default() }
}

fn manual(w: &str) -> Why {
    Why::Manual(Word::new(w))
}

#[test]
fn sched_ladder_a_person_rolls_back_once_per_stamp() {
    let mut l = at(Step::D);
    let c = l.manual(1000, Word::new("hold"), 1100).expect("rolled back");
    assert_eq!((c.from, c.to, c.why), (Step::D, Step::B, Some(manual("hold"))));
    assert_eq!(c.why.map(|w| w.word().into_owned()).as_deref(), Some("manual:hold"));
    assert_eq!((l.step, l.rolled, l.rollback_at, l.since), (Step::B, Some((Step::D, manual("hold"))), 1000, 1100));
    assert_eq!(l.manual(1000, Word::new("hold"), 1200), None, "the same stamp applies once");
    assert_eq!(l.manual(999, Word::new("hold"), 1200), None, "an older stamp changes nothing");
    // at or below B it holds the ladder where it stands
    let mut a = at(Step::A);
    let c = a.manual(1, Word::new(""), 20).expect("held");
    assert_eq!((c.from, c.to, a.rolled.map(|r| r.1.word().into_owned())), (Step::A, Step::A, Some("manual:unstated".into())));
}

#[test]
fn sched_ladder_a_person_rollback_needs_a_reset_stamped_after_it() {
    let mut l = at(Step::C);
    l.reset_at = 500;
    l.dry = 99;
    l.dry_notices = 99;
    l.manual(1000, Word::new("look"), 1000);
    assert_eq!(l.reset_at, 1000, "a reset from before the rollback does not release it");
    assert_eq!(l.tick(0, 5000, Step::E), None, "no advance while rolled back");
    l.reset(2000, 1500);
    assert_eq!((l.step, l.rolled, l.rollback_at), (Step::B, None, 1000), "the reset keeps the applied stamp");
    assert_eq!(l.manual(1000, Word::new("look"), 2100), None, "and the stamp is not applied again");
}

#[test]
fn sched_ladder_a_person_rollback_survives_a_restart_and_old_files_read() {
    let mut l = at(Step::E);
    l.manual(1000, Word::new("Hold-At B!"), 1000);
    let text = l.encode();
    assert!(text.contains("rolled=e:manual:hold-atb\n") && text.contains("rollback_at=1000\n"), "{text}");
    assert_eq!(Ladder::decode(&text), Some(l.clone()));
    let old: String = text.lines().filter(|x| !x.starts_with("rollback_at=")).map(|x| format!("{x}\n")).collect();
    assert_eq!(Ladder::decode(&old).map(|x| x.rollback_at), Some(0), "a file from before reads as never rolled back by hand");
    let newer = format!("{text}some_later_key=1\n");
    assert_eq!(Ladder::decode(&newer), Some(l), "a key from a later build is skipped");
    assert_eq!(Why::of("manual:Bad Word"), None);
    for w in [Why::PlacedRefused, Why::PlacedLast, Why::Unreadable] {
        assert_eq!(Why::of(&w.word()), Some(w));
    }
    assert_eq!(Why::PlacedLast.word(), "placed_last");
    assert_eq!(Word::new(&"x".repeat(40)).as_str().len(), Word::MAX);
}

#[test]
fn sched_ladder_cap_reads_the_setting_and_holds_the_ladder() {
    assert_eq!(Step::cap_of(None), LADDER_MAX);
    for (word, want) in [("shadow", Step::Shadow), ("a", Step::A), ("b", Step::B), ("c", Step::C), ("d", Step::D), ("e", Step::E), ("", Step::Shadow), ("bee", Step::Shadow)] {
        assert_eq!(Step::cap_of(Some(word)), want.min(LADDER_MAX), "{word:?}");
    }
    let mut l = at(Step::D);
    assert!(l.cap(Step::cap_of(Some("b"))), "held at the cap");
    assert_eq!((l.step, l.executes(), l.dry_run(), l.rolled), (Step::B, None, true, None));
    assert!(!l.cap(Step::cap_of(Some("b"))), "already there");
    assert!(!l.cap(Step::cap_of(None)), "lifting a cap moves nothing");
    // held at the cap, the ladder does not climb past it
    l.dry = 99;
    l.dry_notices = 99;
    assert_eq!(l.tick(0, 100, Step::cap_of(Some("b"))), None);
    assert_eq!(l.tick(0, 100, Step::cap_of(None)).map(|c| c.to), Some(Step::C));
}
