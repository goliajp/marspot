//! A person's rollback: applied once per stamp, held until a later
//! reset, and kept across a restart; the routing table's rollbacks.

use super::super::{LADDER_MAX, Ladder, PLACED_SPAN_S, Step, Why, Word};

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

#[test]
fn sched_ladder_placed_refusals_a_span_apart_do_not_pair() {
    let mut l = at(Step::B);
    let t = 100_000;
    assert_eq!(l.placed_refused(t - 60, t), None);
    assert_eq!(l.placed_refused(t + PLACED_SPAN_S - 60, t + PLACED_SPAN_S), None, "exactly a span apart: the older one is out");
    assert_eq!(l.placed_refused, vec![t + PLACED_SPAN_S]);
    let c = l.placed_refused(t + 2 * PLACED_SPAN_S - 61, t + 2 * PLACED_SPAN_S - 1).expect("a second short of a span apart pairs");
    assert_eq!((c.from, c.to), (Step::B, Step::Shadow));
}

#[test]
fn sched_ladder_placed_refusals_are_not_kept_from_c_on() {
    for step in [Step::C, Step::D, Step::E] {
        let mut l = at(step);
        assert_eq!(l.placed_refused(1000, 1060), None);
        assert!(l.placed_refused.is_empty(), "{step:?} writes nothing to the list");
    }
}

#[test]
fn sched_ladder_a_routing_rollback_keeps_the_reason_it_was_rolled_for() {
    // a person held it at B: the table's later rollback moves it to
    // shadow, the person's reason stays until a reset
    let mut l = at(Step::B);
    l.manual(1000, Word::new("look"), 1000);
    let c = l.placed_last(1100).expect("still falls to shadow");
    assert_eq!((c.from, c.to, c.why), (Step::B, Step::Shadow, Some(Why::PlacedLast)));
    assert_eq!(l.rolled, Some((Step::B, manual("look"))));
    // rolled back from C to B by the executor, then two refusals at B
    let mut e = at(Step::C);
    e.rolled = Some((Step::C, Why::Unreadable));
    e.step = Step::B;
    assert_eq!(e.placed_refused(2000, 2060), None);
    let c = e.placed_refused(2100, 2160).expect("falls to shadow");
    assert_eq!((c.to, c.why, e.rolled), (Step::Shadow, Some(Why::PlacedRefused), Some((Step::C, Why::Unreadable))));
    // a ladder not rolled back takes the table's reason
    let mut f = at(Step::A);
    f.placed_last(50);
    assert_eq!(f.rolled, Some((Step::A, Why::PlacedLast)));
}

#[test]
fn sched_ladder_kept_refusals_trim_to_the_cap() {
    let mut l = at(Step::B);
    l.placed_refused = (0..12).map(|k| 1000 + k).collect();
    l.placed_refused(1100, 1200);
    assert_eq!((l.placed_refused.len(), l.placed_refused[0], l.placed_refused.last()), (8, 1005, Some(&1200)));
}
