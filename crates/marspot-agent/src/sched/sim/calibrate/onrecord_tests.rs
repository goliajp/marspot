//! C2 on record on made-up logs: what the shell's event log says it
//! read, a pane's use as its own lines wrote it, the moves matched
//! against the record's, a held move's cause, the free run's rates.

use super::beside::{Beside, Carry};
use super::{live, onrecord};
use crate::quota::Class;
use crate::sched::sim::shadow::Shadow;

const T: i64 = 1_800_000_000;

fn events() -> String {
    [
        format!("{T}\tw\t0\tplaced\t3\tfable\there=0 class=restricted rate=0.02 kappa=0.528"),
        format!("{}\tw\t9\tbound\t3\tplain\t", T + 2),
        format!("{}\tw\t9\tbusy\t3\tplain\t", T + 2),
        format!("{}\tw\t9\tused\t3\tfable\tmodel=fable-5-2 in=10 cc5m=0 cc1h=0 cr=1000000 out=1000", T + 300),
        format!("{}\tw\t9\trest\t3\tplain\t", T + 400),
        format!("{}\tw\t9\twould_move\t3\tplain\tto=P2 why=waste here=3 kappa=0.5", T + 500),
        format!("{}\tw\t9\tgate\t3\tfable\tto=P2 why=waste veto=working awaiting=0 resting=1", T + 500),
        format!("{}\tw\t9\tbound\t-\tplain\tpane gone", T + 600),
        format!("{}\tw\t7\tbound\t-\tplain\tpane gone", T + 600),
        format!("{}\tw\t8\tbound\t-\tplain\tpane gone", T + 600),
        format!("{}\tw\t9\tbound\t3\tplain\t", T + 700),
        format!("{}\tw\t9\tused\t3\tplain\tmodel=opus-5-5 in=10 cc5m=0 cc1h=0 cr=1000000 out=1000", T + 800),
        format!("{}\tw\t9\tboundary\t3\tplain\ttokens=4242", T + 810),
    ]
    .join("\n")
}

#[test]
fn sched_sim_on_record_reads_what_the_shell_logged() {
    let ev = events();
    let classes = live::classes(&ev, "w", T);
    // the lines of the second it was bound read plain; it was placed as Fable
    assert_eq!(classes[&9][0], (2, Class::Restricted));
    assert_eq!(classes[&9][1], (400, Class::Plain));
    assert_eq!(classes[&9].len(), 2, "a gate line names the class its move was judged as, not the pane's");
    assert_eq!(live::gates(&ev, "w"), vec![(T + 500, 9, "to=P2 why=waste veto=working awaiting=0 resting=1")]);
    assert_eq!(live::kappas(&ev, "w", T), vec![(0, 0.528), (500, 0.5)]);
    assert_eq!(live::bound(&ev, "w", T, true)[&9], vec![600]);
    assert_eq!(live::bound(&ev, "w", T, false)[&9], vec![2, 700]);
    assert_eq!(live::restarts(&ev, "w", T), vec![600]);
    assert_eq!(live::contexts(&ev, "w", T)[&9], vec![(810, 4242)]);
    let uses = live::uses(&ev, "w", T);
    assert_eq!(uses[&9].iter().map(|u| (u.0, u.1)).collect::<Vec<_>>(), vec![(300, Class::Restricted), (800, Class::Plain)]);
    assert!(uses[&9].iter().all(|u| u.2 > 0.0));
    assert_eq!(live::decisions(&ev, "w", (T, T + 1000)).iter().map(|d| (d.1, d.2, d.3)).collect::<Vec<_>>(), vec![(9, 2, "waste")]);
}

#[test]
fn sched_sim_on_record_a_pane_let_go_of_starts_its_use_over() {
    let ev = events();
    let sh = Shadow { uses: live::uses(&ev, "w", T), gone: live::bound(&ev, "w", T, true), binds: live::bound(&ev, "w", T, false), ..Shadow::default() };
    let s = crate::sched::sim::synth::generate(&crate::sched::sim::synth::old(&crate::sched::sim::world::world("old").expect("old").load), 1, 1);
    let mut p = crate::sched::sim::state::State::new(&s).panes.swap_remove(0);
    p.sid = 9;
    sh.feed(&mut p, 650);
    assert!(p.used.rate(650, Class::Restricted).is_none(), "forgotten at the line that let it go");
    sh.feed(&mut p, 900);
    assert!(p.used.rate(900, Class::Plain).is_some_and(|r| r > 0.0));
    assert_eq!(p.live_upto, 900);
}

fn carry(t: i64, sid: u64, to: u8, why: &str) -> Carry {
    (t, sid, to, why.to_string())
}

#[test]
fn sched_sim_on_record_matches_moves_and_finds_why_the_shell_held_one() {
    let b = Beside { span: (0, 1), looked: 20, same: 19, not_looked: Vec::new(), fields: Default::default(), otherwise: Vec::new(), carries: vec![carry(100, 1, 2, "out"), carry(1000, 2, 3, "waste"), carry(5000, 3, 4, "waste")] };
    let rec = vec![(150, 1, 2, "out".to_string()), (1500, 2, 3, "waste".to_string()), (2000, 5, 1, "leave_early".to_string())];
    let log = vec![(4900, "plugin.x.rebalance.waiting\tsid=3 P1 → P4 (waste) waits: it is working")];
    let o = onrecord::judge(b, &rec, |c| c.1 == 3, (&log, &[]));
    assert_eq!(o.kinds["out"], (1, 1));
    assert_eq!(o.kinds["waste"], (1, 0), "five hundred seconds apart is no match");
    assert_eq!(o.matched(), (3, 1));
    assert_eq!(o.held.len(), 1);
    assert_eq!(o.held[0].cause.as_deref(), Some("held: it is working"));
    assert_eq!(o.pass(), [true, false, true]);
    let parsed = onrecord::shell_log("2026-01-01T00:00:00Z\t4900123\tINFO\tshell\t1\t2\tplugin.x\tsid=3 waits: it is working\n2026-01-01T00:00:00Z\t1000\tINFO\tcore\t1\t2\tother\tsid=3");
    assert_eq!(parsed, vec![(4900, "plugin.x\tsid=3 waits: it is working")]);
}

#[test]
fn sched_sim_on_record_sets_the_free_runs_moves_a_day_against_the_records() {
    let rec = vec![(0, 1, 2, "out".to_string()), (1, 1, 2, "out".to_string()), (2, 1, 2, "waste".to_string()), (3, 1, 2, "waste".to_string())];
    let run = vec![(0, "out".to_string()), (1, "out".to_string()), (2, "waste".to_string())];
    let d = onrecord::per_day(&rec, &run, 2.0);
    assert_eq!(d["out"], (1.0, 1.0, true));
    assert_eq!(d["waste"], (1.0, 0.5, false));
}

/// The main thread's own answer comes before its log lines: the veto it
/// gave while the run's move stood, with what it read of the pane.
#[test]
fn sched_sim_on_record_takes_why_a_move_waited_from_the_gate() {
    let b = Beside { span: (0, 1), looked: 1, same: 1, not_looked: Vec::new(), fields: Default::default(), otherwise: Vec::new(), carries: vec![carry(1000, 3, 4, "waste"), carry(5000, 6, 2, "plan")] };
    let gates = [(900, 3, "to=P4 why=waste veto=working awaiting=0 resting=1 idle_s=5"), (1200, 3, "to=P4 why=waste veto=- awaiting=1 resting=1 idle_s=90"), (4000, 6, "to=P2 why=plan veto=-"), (5100, 6, "to=-")];
    let log = vec![(950, "plugin.x.rebalance.waiting\tsid=3 P1 → P4 (waste) waits: it wrote within the last minute")];
    let o = onrecord::judge(b, &[], |_| true, (&log, &gates));
    assert_eq!(o.held[0].cause.as_deref(), Some("held: working (awaiting=0 resting=1 idle_s=5)"));
    assert_eq!(o.held[0].evidence.len(), 3);
    assert_eq!(o.held[1].cause.as_deref(), Some("held: no move stood"));
    let standing = onrecord::standing(&gates, &carry(5000, 6, 2, "plan"));
    assert_eq!(standing.iter().map(|g| g.0).collect::<Vec<_>>(), vec![4000, 5100]);
}
