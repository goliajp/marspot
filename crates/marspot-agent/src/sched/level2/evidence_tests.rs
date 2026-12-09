//! The A run from real decisions in a short fleet, each verdict of the
//! replay test, one count per pane and refusal, rehearsals at shadow
//! carried to C, and today's gate file.

use super::super::ladder::{Ladder, ROUTE_RECORDS, Step};
use super::*;

const T0: i64 = 1_795_900_000;
const H: i64 = 3600;

fn decision(kind: Source, at: i64, sid: Option<u64>, table: u8, today: Option<u8>) -> Decision {
    Decision { kind, at, sid, class: Class::Plain, table, today, wrong: false }
}

fn reading(id: u8, at: i64, out: bool) -> Reading {
    Reading { id, measured_at: at, out: [out, out] }
}

/// Judges every due decision into `l`, the way the scan worker does.
fn feed(l: &mut Ladder, p: &mut Pending, now: i64) -> Vec<(Decision, Option<Verdict>)> {
    let due = p.due(now);
    for (d, v) in &due {
        if let Some(v) = v {
            l.evidence(d.kind, *v, now, Step::E);
        }
    }
    due
}

#[test]
fn sched_evidence_a_fills_from_real_decisions_in_a_short_fleet_without_a_fable_only_account() {
    // the fleet is short: every pick is today's own account or a short one
    // the table chose; no account has only Fable-usable quota, so none is wrong
    let mut l = Ladder { route_run: 3, ..Ladder::default() };
    let mut p = Pending::default();
    let kinds = [Source::Pane, Source::Helper, Source::Refused, Source::Badge];
    for k in 0..17u64 {
        let kind = kinds[k as usize % kinds.len()];
        let sid = (kind != Source::Helper).then_some(400 + k);
        let today = if k % 3 == 0 { Some(1) } else { Some(4) };
        assert_eq!(p.add(decision(kind, T0 + k as i64 * 60, sid, 4, today), None), Added::Held);
    }
    // readings after: P4 and P1 both still have quota, nobody refused
    p.observe(&[reading(4, T0 + 1200, false), reading(1, T0 + 1200, false)], &[]);
    assert!(feed(&mut l, &mut p, T0 + H - 1).is_empty(), "held for the hour first");
    assert_eq!(l.route_run, 3);
    let due = feed(&mut l, &mut p, T0 + 2 * H);
    assert_eq!(due.len(), 17);
    assert!(due.iter().all(|(_, v)| *v == Some(Verdict { bad: false, why: "held" })), "{due:?}");
    assert_eq!((l.step, l.route_run, l.ev_placed), (Step::A, ROUTE_RECORDS, 17));
    assert!(p.is_empty());
}

#[test]
fn sched_evidence_a_bad_outcome_resets_the_run() {
    let mut l = Ladder { route_run: 12, ..Ladder::default() };
    let mut p = Pending::default();
    // the table picked P4, today P1; P4 ran out of week within the hour, P1 held
    p.add(decision(Source::Helper, T0, None, 4, Some(1)), None);
    // a reading from before the decision says nothing
    p.observe(&[reading(4, T0 - 10, true)], &[]);
    p.observe(&[reading(4, T0 + 1200, true), reading(1, T0 + 1200, false)], &[]);
    let due = feed(&mut l, &mut p, T0 + H);
    assert_eq!(due[0].1, Some(Verdict { bad: true, why: "held_less" }));
    assert_eq!((l.route_run, l.route_bad, l.step), (0, 1, Step::Shadow));
}

#[test]
fn sched_evidence_each_verdict_of_the_replay_test() {
    let judged = |d: Decision, readings: &[Reading], refusals: &[Refusal]| {
        let mut p = Pending::default();
        p.add(d, None);
        p.observe(readings, refusals);
        p.due(d.at + H)[0].1
    };
    let good = |why| Some(Verdict { bad: false, why });
    let bad = |why| Some(Verdict { bad: true, why });
    let wrong = Decision { wrong: true, ..decision(Source::Pane, T0, Some(7), 3, Some(3)) };
    assert_eq!(judged(wrong, &[], &[]), bad("fable_only"), "decided at once, nothing to read");
    // same pick, the pane itself refused there within the hour
    let same = decision(Source::Pane, T0, Some(7), 3, Some(3));
    assert_eq!(judged(same, &[], &[Refusal { sid: 7, on: 3, at: T0 + 900 }]), bad("refused_there"));
    // refused after the window, or another pane refused there: no worse than today
    assert_eq!(judged(same, &[reading(3, T0 + 60, false)], &[Refusal { sid: 7, on: 3, at: T0 + H + 1 }]), good("held"));
    assert_eq!(judged(same, &[], &[Refusal { sid: 8, on: 3, at: T0 + 900 }]), good("none_held"));
    // different picks: another pane refused on the table's account, today's held
    let diff = decision(Source::Refused, T0, Some(7), 4, Some(1));
    assert_eq!(judged(diff, &[reading(1, T0 + 60, false)], &[Refusal { sid: 9, on: 4, at: T0 + 60 }]), bad("held_less"));
    // both ran out: the table was no worse
    assert_eq!(judged(diff, &[reading(4, T0 + 60, true), reading(1, T0 + 60, true)], &[]), good("none_held"));
    // today's rule picked nothing: the table cannot have done worse
    let alone = decision(Source::Badge, T0, Some(7), 4, None);
    assert_eq!(judged(alone, &[reading(4, T0 + 60, true)], &[]), good("none_held"));
    // a Fable newcomer reads the restricted class only
    let fable = Decision { class: Class::Restricted, ..diff };
    let r = Reading { id: 4, measured_at: T0 + 60, out: [false, true] };
    assert_eq!(judged(fable, &[r, reading(1, T0 + 60, false)], &[]), good("held"));
}

#[test]
fn sched_evidence_an_account_nothing_was_read_of_is_not_counted() {
    let judged = |d: Decision, readings: &[Reading]| {
        let mut p = Pending::default();
        p.add(d, None);
        p.observe(readings, &[]);
        p.due(d.at + H)[0].1
    };
    let same = decision(Source::Pane, T0, Some(7), 3, Some(3));
    assert_eq!(judged(same, &[]), None, "no reading at all");
    // the reading measured at the decision itself is not after it
    assert_eq!(judged(same, &[reading(3, T0, false)]), None);
    assert_eq!(judged(same, &[reading(3, T0 + H + 1, false)]), None, "measured after the window");
    // picks differ: today's account must be read too
    let diff = decision(Source::Helper, T0, None, 4, Some(1));
    assert_eq!(judged(diff, &[reading(4, T0 + 60, false)]), None);
    assert_eq!(judged(diff, &[reading(1, T0 + 60, false)]), None);
    assert!(judged(diff, &[reading(4, T0 + 60, false), reading(1, T0 + 60, false)]).is_some());
    // an unread decision leaves the run where it was
    let mut l = Ladder { route_run: 6, ..Ladder::default() };
    let mut p = Pending::default();
    p.add(diff, None);
    assert_eq!(feed(&mut l, &mut p, T0 + H), vec![(diff, None)]);
    assert_eq!((l.route_run, l.route_bad, l.ev_placed), (6, 0, 0));
}

#[test]
fn sched_evidence_a_refused_pane_routed_every_scan_counts_once_per_refusal() {
    // pane 7 was refused on P2 and cannot leave: every scan routes it again
    let mut l = Ladder { route_run: 2, ..Ladder::default() };
    let mut p = Pending::default();
    let refused_at = T0 - 30;
    let mut added = 0;
    for k in 0..240 {
        let now = T0 + k * 30;
        if p.add(decision(Source::Refused, now, Some(7), 4, None), Some(refused_at)) == Added::Held {
            added += 1;
        }
        p.observe(&[reading(4, now - 5, false)], &[Refusal { sid: 7, on: 2, at: refused_at }]);
        feed(&mut l, &mut p, now);
    }
    assert_eq!((added, l.route_run, l.ev_placed), (1, 3, 1), "two hours of scans, one refusal: one piece");
    // refused again: that refusal counts once more
    let again = T0 + 2 * H;
    assert_eq!(p.add(decision(Source::Refused, again + 10, Some(7), 4, None), Some(again)), Added::Held);
    assert_eq!(p.add(decision(Source::Refused, again + 40, Some(7), 4, None), Some(again)), Added::Again);
    // a pane of any other kind counts once per window too
    assert_eq!(p.add(decision(Source::Badge, again, Some(8), 4, None), None), Added::Held);
    assert_eq!(p.add(decision(Source::Badge, again + 60, Some(8), 4, None), None), Added::Again);
    assert_eq!(p.add(decision(Source::Pane, again + 60, Some(8), 4, None), None), Added::Held, "another kind");
}

#[test]
fn sched_evidence_pending_decisions_are_capped() {
    let mut p = Pending::default();
    for k in 0..PENDING_CAP {
        assert_eq!(p.add(decision(Source::Helper, T0 + k as i64, None, 1, Some(1)), None), Added::Held);
    }
    assert_eq!(p.add(decision(Source::Helper, T0, None, 1, Some(1)), None), Added::Full);
    assert_eq!(p.len(), PENDING_CAP);
}

#[test]
fn sched_evidence_rehearsals_at_shadow_count_for_a_and_carry_to_c() {
    assert_eq!(rehearsal(true, true, true), Some(Verdict { bad: false, why: "delivered" }));
    assert_eq!(rehearsal(false, true, true), None, "a notice that replays says nothing for a");
    assert_eq!(rehearsal(false, false, true).map(|v| v.bad), Some(true));
    assert_eq!(rehearsal(true, true, false).map(|v| v.why), Some("undelivered"));
    let mut l = Ladder::default();
    assert!(l.dry_run(), "shadow rehearses");
    for k in 0..ROUTE_RECORDS {
        l.evidence(Source::Dry, rehearsal(true, true, true).unwrap(), T0 + i64::from(k), Step::E);
        l.dry_record(true, k % 4 == 0);
    }
    assert_eq!((l.step, l.ev_dry), (Step::A, ROUTE_RECORDS));
    l.tick(0, T0 + 100, Step::E);
    assert_eq!(l.step, Step::B);
    // twenty at shadow, five of them after a notice: c opens at once
    assert_eq!((l.dry, l.dry_notices), (20, 5));
    assert_eq!(l.tick(0, T0 + 200, Step::E).map(|c| c.to), Some(Step::C));
    // a mismatched rehearsal resets c's count, at shadow as at b
    let mut m = Ladder { dry: 9, dry_notices: 3, ..Ladder::default() };
    m.evidence(Source::Dry, rehearsal(true, false, true).unwrap(), T0, Step::E);
    m.dry_record(false, true);
    assert_eq!((m.dry, m.dry_notices, m.dry_mismatch, m.route_bad), (0, 0, 1, 1));
}

#[test]
fn sched_evidence_todays_installed_gate_file_loads_and_keeps_its_place() {
    let installed = "step=shadow\nsince=0\na_at=-\nrolled=-\nroute_run=3\nroute_bad=0\nplaced_refused=-\ndry=0\ndry_notices=0\ndry_mismatch=0\ndone=0\nrefusals_before=0\nattended_wait=0\nreset_at=0\n";
    let l = Ladder::decode(installed).expect("the old file reads");
    assert_eq!((l.step, l.route_run, l.route_bad, l.rolled), (Step::Shadow, 3, 0, None));
    assert_eq!((l.ev_placed, l.ev_dry, l.ev_probe), (0, 0, 0));
    let text = l.encode();
    assert!(text.contains("route_run=3\n") && text.contains("ev_placed=0\nev_dry=0\nev_probe=0\n"), "{text}");
    assert_eq!(Ladder::decode(&text), Some(l));
}

#[test]
fn sched_evidence_the_refusals_counted_are_kept_in_the_gate_file() {
    let mut p = Pending::default();
    assert_eq!(p.counted_line(), "refused_counted=-\n");
    assert_eq!(p.add(decision(Source::Refused, T0, Some(7), 4, None), Some(T0 - 30)), Added::Held);
    assert_eq!(p.add(decision(Source::Refused, T0, Some(8), 4, None), None), Added::Held);
    let text = Ladder::default().encode() + &p.counted_line();
    assert!(text.ends_with(&format!("refused_counted=7@{},8@-\n", T0 - 30)), "{text}");
    assert_eq!(Ladder::decode(&text), Some(Ladder::default()), "the ladder reads past the line");
    // a restart: nothing held, both refusals still counted
    let mut q = Pending::from_gate(&text);
    assert!(q.is_empty());
    assert_eq!(q.add(decision(Source::Refused, T0 + 2 * H, Some(7), 4, None), Some(T0 - 30)), Added::Again);
    assert_eq!(q.add(decision(Source::Refused, T0 + 2 * H, Some(8), 4, None), None), Added::Again);
    assert_eq!(q.add(decision(Source::Refused, T0 + 2 * H, Some(7), 4, None), Some(T0 + H)), Added::Held);
    // a file from before the line, or a line that does not read, keeps none
    assert_eq!(Pending::from_gate("step=shadow\n"), Pending::default());
    assert_eq!(Pending::from_gate("refused_counted=x@1\n"), Pending::default());
    // the line never holds more than the cap, the newest kept
    let long: Vec<String> = (0..PENDING_CAP as u64 + 5).map(|s| format!("{s}@-")).collect();
    let r = Pending::from_gate(&format!("refused_counted={}\n", long.join(",")));
    assert_eq!(r.counted_line().matches('@').count(), PENDING_CAP);
    assert!(r.counted_line().starts_with("refused_counted=5@-,"));
}

#[test]
fn sched_evidence_the_decisions_held_are_kept_in_the_gate_file() {
    let mut p = Pending::default();
    assert_eq!(p.held_line(), "held=-\n");
    p.add(decision(Source::Pane, T0, Some(483), 4, Some(1)), None);
    p.add(Decision { class: Class::Restricted, wrong: true, ..decision(Source::Helper, T0 + 60, None, 2, None) }, None);
    p.add(decision(Source::Refused, T0 + 90, Some(9), 3, Some(3)), Some(T0 + 80));
    p.observe(&[reading(4, T0 + 100, true)], &[Refusal { sid: 9, on: 3, at: T0 + 120 }]);
    let line = p.held_line();
    assert_eq!(line, format!("held=pane:{T0}:483:plain:4:1:010010,helper:{}:-:restricted:2:-:101001,refused:{}:9:plain:3:3:011111\n", T0 + 60, T0 + 90));
    let text = Ladder::default().encode() + &p.counted_line() + &line;
    assert_eq!(Ladder::decode(&text), Some(Ladder::default()), "the ladder reads past the line");
    assert_eq!(Pending::from_gate(&text), p, "every field and flag round trips");
}

#[test]
fn sched_evidence_a_gate_file_without_or_with_a_garbled_held_line_holds_nothing() {
    let counted = format!("refused_counted=7@{T0}\n");
    let without = Pending::from_gate(&counted);
    assert!(without.is_empty());
    assert_eq!(without.counted_line(), counted, "the refusals still read");
    let good = format!("pane:{T0}:483:plain:4:1:010010");
    for bad in ["x".to_string(), "pane:1:2:plain:4:1".into(), "pane:1:2:plain:4:1:0100".into(), "pane:1:2:fable:4:1:000000".into(), "pane:1:2:plain:4:1:000002".into(), format!("{good},junk")] {
        let q = Pending::from_gate(&format!("{counted}held={bad}\n"));
        assert!(q.is_empty(), "{bad}");
        assert_eq!(q.counted_line(), counted, "{bad}: the other line is not lost");
    }
    let long: Vec<String> = (0..PENDING_CAP as i64 + 5).map(|k| format!("helper:{}:-:plain:1:1:000000", T0 + k)).collect();
    let r = Pending::from_gate(&format!("held={}\n", long.join(",")));
    assert_eq!(r.len(), PENDING_CAP, "never more than the cap");
}

#[test]
fn sched_evidence_a_decision_held_across_a_restart_is_judged_once_with_what_was_seen_on_both_sides() {
    let mut l = Ladder::default();
    let mut p = Pending::default();
    // the table picked P4, today P1; before the restart only P4 was read,
    // out of week
    p.add(decision(Source::Pane, T0, Some(483), 4, Some(1)), None);
    p.observe(&[reading(4, T0 + 600, true)], &[]);
    assert!(feed(&mut l, &mut p, T0 + 600).is_empty());
    let text = l.encode() + &p.counted_line() + &p.held_line();
    // the restart: after it, P1 is read still holding
    let mut l = Ladder::decode(&text).unwrap();
    let mut q = Pending::from_gate(&text);
    assert_eq!(q.len(), 1);
    q.observe(&[reading(1, T0 + 1800, false)], &[]);
    let due = feed(&mut l, &mut q, T0 + H);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].1, Some(Verdict { bad: true, why: "held_less" }), "judged on readings from both sides");
    assert_eq!(l.route_bad, 1);
    // judged and gone: the file written next holds nothing to judge again
    assert_eq!(q.held_line(), "held=-\n");
    let text = l.encode() + &q.counted_line() + &q.held_line();
    assert!(Pending::from_gate(&text).is_empty());
}
