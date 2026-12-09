//! Each step's entry and rollback condition on synthetic event streams,
//! one stream that passes and one that does not.

use super::super::exec_gate::{RESUME_S, Rollback};
use super::*;

const H: i64 = 3600;

fn ok(sid: u64, at: i64) -> Done {
    Done { sid, at, resumed_at: Some(at + 30), noticed_at: Some(at - 60) }
}

/// A ladder walked to `to` on passing streams, at `t` seconds.
fn walked(to: Step) -> Ladder {
    let mut l = Ladder::default();
    let mut t = 0;
    while l.step < to {
        t += 60;
        match l.step {
            Step::Shadow => {
                l.routed(false, t, Step::E);
            }
            Step::A => {
                l.tick(0, t, Step::E);
            }
            Step::B => {
                l.dry_record(true, true);
                l.tick(1, t, Step::E);
            }
            Step::C => {
                l.switched(t, Step::E);
            }
            Step::D => {
                l.tick(0, t + 25 * H, Step::E);
            }
            Step::E => unreachable!(),
        }
    }
    assert_eq!(l.step, to);
    l
}

#[test]
fn sched_ladder_a_needs_twenty_placements_in_a_row_with_none_wrong() {
    let mut l = Ladder::default();
    for k in 0..19 {
        assert_eq!(l.routed(false, k, Step::E), None);
    }
    // one wrong placement starts the count again
    assert_eq!(l.routed(true, 19, Step::E), None);
    for k in 0..19 {
        assert_eq!(l.routed(false, 20 + k, Step::E), None);
    }
    assert_eq!(l.step, Step::Shadow);
    assert_eq!(l.routed(false, 40, Step::E), Some(Change { from: Step::Shadow, to: Step::A, why: None }));
    assert!(l.routes_live() && l.executes().is_none() && l.dry_run(), "a still rehearses");
    assert_eq!((l.a_at, l.route_bad), (Some(40), 1));
}

#[test]
fn sched_ladder_a_rolls_back_on_two_placed_panes_refused_within_the_hour() {
    let mut l = walked(Step::A);
    let a = l.a_at.unwrap();
    // refused later than an hour after placement: not counted
    assert_eq!(l.placed_refused(a, a + 2 * H), None);
    assert_eq!(l.placed_refused(a + 10, a + 600), None);
    let c = l.placed_refused(a + 20, a + 900).unwrap();
    assert_eq!((c.from, c.to, c.why), (Step::A, Step::Shadow, Some(Why::PlacedRefused)));
    assert!(!l.routes_live());
    // no automatic way back
    for k in 0..40 {
        l.routed(false, a + 1000 + k, Step::E);
    }
    assert_eq!(l.step, Step::Shadow);
}

#[test]
fn sched_ladder_placed_refusals_count_in_any_day_while_the_table_routes() {
    // long after the first day, two within a day still roll back from B
    let mut l = walked(Step::B);
    let t = l.a_at.unwrap() + 10 * 24 * H;
    assert_eq!(l.placed_refused(t, t + 60), None, "one is not enough");
    let c = l.placed_refused(t + 20 * H, t + 20 * H + 600).unwrap();
    assert_eq!((c.from, c.to, c.why, l.rolled), (Step::B, Step::Shadow, Some(Why::PlacedRefused), Some((Step::B, Why::PlacedRefused))));
    // one older than the day has dropped out
    let mut l = walked(Step::B);
    let t = l.a_at.unwrap() + 5 * 24 * H;
    assert_eq!(l.placed_refused(t, t + 60), None);
    assert_eq!(l.placed_refused(t + 24 * H + 61, t + 24 * H + 120), None);
    assert_eq!((l.step, l.placed_refused.clone()), (Step::B, vec![t + 24 * H + 120]), "the older refusal dropped out");
    // a pane placed more than an hour before its refusal does not count
    assert_eq!(l.placed_refused(t + 25 * H, t + 26 * H + 1), None);
    assert_eq!(l.placed_refused.len(), 1);
    // from C the executor's own rollbacks hold; at shadow the table is not live
    let mut c = walked(Step::C);
    let t = c.a_at.unwrap();
    for k in 0..3 {
        assert_eq!(c.placed_refused(t + k, t + 60 + k), None);
    }
    assert_eq!(c.step, Step::C);
    let mut s = Ladder::default();
    assert_eq!((s.placed_refused(0, 60), s.placed_refused(0, 70), s.placed_refused.len()), (None, None, 0));
}

#[test]
fn sched_ladder_a_placement_at_the_last_percent_rolls_back_at_once() {
    for step in [Step::A, Step::B] {
        let mut l = walked(step);
        let c = l.placed_last(5000).unwrap();
        assert_eq!((c.from, c.to, c.why), (step, Step::Shadow, Some(Why::PlacedLast)));
        assert_eq!(l.rolled, Some((step, Why::PlacedLast)));
        for k in 0..40 {
            l.routed(false, 6000 + k, Step::E);
        }
        assert_eq!(l.step, Step::Shadow, "down until a person resets");
        assert_eq!(Ladder::decode(&l.encode()), Some(l.clone()));
        assert!(l.encode().contains(&format!("rolled={}:placed_last\n", step.word())));
    }
    for step in [Step::Shadow, Step::C] {
        let mut l = walked(step);
        assert_eq!(l.placed_last(5000), None, "{step:?}");
        assert_eq!(l.step, step);
    }
}

#[test]
fn sched_ladder_refusals_kept_by_an_older_build_still_read() {
    // older builds kept at most two in the same encoding; a file of eight still reads
    let mut l = walked(Step::B);
    l.placed_refused = (0..8).map(|k| 100 + k).collect();
    let text = l.encode();
    assert!(text.contains("placed_refused=100,101,102,103,104,105,106,107\n"), "{text}");
    let mut back = Ladder::decode(&text).unwrap();
    assert_eq!(back.placed_refused.len(), 8);
    // a refusal two days on drops them all and counts alone
    assert_eq!(back.placed_refused(2 * 24 * H, 2 * 24 * H + 60), None);
    assert_eq!(back.placed_refused, vec![2 * 24 * H + 60]);
}

#[test]
fn sched_ladder_b_follows_a_and_c_needs_replayed_switches_and_notices() {
    let mut l = walked(Step::A);
    assert_eq!(l.tick(0, 100, Step::E).map(|c| c.to), Some(Step::B));
    assert!(l.dry_run());
    // ten switches without three after a notice are not enough
    for _ in 0..10 {
        l.dry_record(true, false);
    }
    assert_eq!(l.tick(0, 200, Step::E), None);
    assert_eq!((l.dry, l.dry_notices, l.dry_mismatch), (10, 0, 0));
    // a record that does not replay starts the count again
    l.dry_record(true, true);
    l.dry_record(false, true);
    assert_eq!((l.dry, l.dry_notices, l.dry_mismatch), (0, 0, 1));
    for _ in 0..7 {
        l.dry_record(true, false);
    }
    for _ in 0..2 {
        l.dry_record(true, true);
    }
    assert_eq!(l.tick(0, 300, Step::E), None);
    l.dry_record(true, true);
    assert_eq!(l.tick(3, 400, Step::E).map(|c| c.to), Some(Step::C));
    assert_eq!((l.executes(), l.refusals_before), (Some(Scope::Unattended), 3));
}

#[test]
fn sched_ladder_this_build_enters_every_step_and_a_lower_cap_holds() {
    assert_eq!(LADDER_MAX, Step::E);
    let mut l = Ladder::default();
    for k in 0..20 {
        l.routed(false, k, Step::Shadow);
    }
    assert_eq!(l.step, Step::Shadow, "a cap at shadow holds every advance");
    l.routed(false, 21, LADDER_MAX);
    l.tick(0, 22, LADDER_MAX);
    assert_eq!(l.step, Step::B);
    for _ in 0..20 {
        l.dry_record(true, true);
    }
    assert_eq!(l.tick(0, 23, Step::B), None, "c is above a cap at b");
    assert_eq!((l.step, l.dry, l.refusals_before), (Step::B, 20, 0));
    assert_eq!(l.tick(0, 24, LADDER_MAX).map(|c| c.to), Some(Step::C));
    let mut c = walked(Step::C);
    for k in 0..10 {
        c.switched(k, Step::C);
    }
    assert_eq!(c.step, Step::C, "d is above a cap at c");
    // a kept ladder above a cap is held at it; nothing is above this build's
    let mut d = walked(Step::D);
    assert!(d.cap(Step::B) && d.step == Step::B && d.dry_run());
    assert!(!d.cap(Step::B));
    let mut e = walked(Step::E);
    assert!(!e.cap(LADDER_MAX) && e.protects());
}

#[test]
fn sched_ladder_d_after_eight_clean_switches_and_e_after_a_day() {
    let mut l = walked(Step::C);
    for k in 0..7 {
        assert_eq!(l.switched(k, Step::E), None);
        assert_eq!(l.check(&[ok(k as u64, k * 60)], 3 * H, &[], 0, k * 60 + 60), None);
    }
    assert_eq!(l.switched(10, Step::E).map(|c| c.to), Some(Step::D));
    assert_eq!(l.executes(), Some(Scope::All));
    assert_eq!(l.tick(0, 10 + 23 * H, Step::E), None, "a day at D first");
    assert_eq!(l.tick(0, 10 + 24 * H, Step::E).map(|c| c.to), Some(Step::E));
    assert!(l.protects());
    l.waited_attended();
    assert!(l.attended_wait && l.protects(), "a rehearsal only records it");
}

#[test]
fn sched_ladder_each_rollback_at_c_d_and_e_goes_back_to_the_dry_run_for_good() {
    let stay = 3 * H;
    let now = 2 * H;
    let cases: [(Vec<Done>, Vec<(i64, bool)>, u32, Rollback); 5] = [
        (vec![Done { resumed_at: None, ..ok(1, now - RESUME_S - 1) }], vec![], 0, Rollback::NoResume),
        (vec![ok(1, 0), ok(1, H)], vec![], 0, Rollback::TwiceInStay),
        (vec![Done { noticed_at: None, ..ok(1, 0) }], vec![], 0, Rollback::Unsafe),
        (vec![ok(1, 0)], vec![], 2, Rollback::Refusals),
        (vec![ok(1, 0)], vec![(0, false)], 0, Rollback::Unanswered),
    ];
    for step in [Step::C, Step::D, Step::E] {
        for (done, notices, refusals, want) in &cases {
            let mut l = walked(step);
            // the passing stream first: nothing holds
            assert_eq!(l.check(&[ok(9, now - 60)], stay, &[(now - 60, true)], l.refusals_before, now), None);
            let c = l.check(done, stay, notices, *refusals, now).unwrap();
            assert_eq!((c.from, c.to, c.why), (step, Step::B, Some(Why::Exec(*want))), "{step:?} {want:?}");
            assert!(l.dry_run() && l.executes().is_none());
            for _ in 0..20 {
                l.dry_record(true, true);
            }
            assert_eq!(l.tick(0, now + 60, Step::E), None, "{want:?} waits for a person");
            l.reset(now + 120, now + 100);
            assert_eq!((l.step, l.rolled, l.dry, l.reset_at), (Step::B, None, 0, now + 100));
        }
    }
    // a notice delivered less than a minute before the switch is unsafe too
    let mut l = walked(Step::C);
    let c = l.check(&[Done { noticed_at: Some(-59), ..ok(1, 0) }], stay, &[], 0, 100).unwrap();
    assert_eq!(c.why, Some(Why::Exec(Rollback::Unsafe)));
    // before C nothing is checked
    let mut l = walked(Step::B);
    assert_eq!(l.check(&cases[0].0, stay, &[], 9, now), None);
}

#[test]
fn sched_ladder_survives_a_restart() {
    let mut l = walked(Step::C);
    l.switched(5, Step::E);
    l.reset_at = 1234;
    l.route_bad = 2;
    l.placed_refused.push(77);
    l.attended_wait = true;
    assert_eq!(Ladder::decode(&l.encode()), Some(l.clone()));
    let mut r = walked(Step::D);
    r.check(&[ok(1, 0), ok(1, 60)], 3 * H, &[], 0, 120);
    assert_eq!(Ladder::decode(&r.encode()), Some(r.clone()));
    assert_eq!(Ladder::decode(&Ladder::default().encode()), Some(Ladder::default()));
    assert_eq!(Ladder::decode("step=z\n"), None);
    assert_eq!(Ladder::decode(&l.encode().replace("dry=", "dri=")), None);
    assert!(l.words().starts_with("step=c "), "{}", l.words());
    // a file written before resets were stamped reads as never reset
    let old: String = l.encode().lines().filter(|x| !x.starts_with("reset_at=")).map(|x| format!("{x}\n")).collect();
    assert_eq!(Ladder::decode(&old).map(|x| x.reset_at), Some(0));
}

#[test]
fn sched_ladder_an_unreadable_file_holds_until_a_person_resets() {
    let mut l = Ladder::unreadable(50);
    assert_eq!(l.reset_at, 50, "only a stamp after the loss counts");
    assert_eq!(Ladder::decode(&l.encode()), Some(l.clone()));
    for k in 0..40 {
        l.routed(false, 100 + k, Step::E);
    }
    assert_eq!((l.step, l.rolled), (Step::Shadow, Some((Step::Shadow, Why::Unreadable))));
    l.reset(200, 190);
    for k in 0..20 {
        l.routed(false, 300 + k, Step::E);
    }
    assert_eq!(l.step, Step::A);
}
