//! Which changes of account of one pane come within an hour of each
//! other on the records, at every cut, what led to each, and whether a
//! recorded change of the pane's class forced the later one: it is a
//! refusal of a class the pane did not use at the earlier one.

use super::super::Limits;
use super::cut_tests::{CUTS, cut};
use super::fx::{Ev, Fx, fixture};
use super::{Mode, Out, run};
use crate::quota::Class;

/// Pane `sid`'s class at `at` by the records' binds.
fn class_at(fx: &Fx, sid: u64, at: i64) -> Option<Class> {
    fx.events.iter().take_while(|e| e.0 <= at).fold(None, |c, e| match e.1 {
        Ev::Bind(s, _, k) | Ev::New(s, _, k) if s == sid => Some(k),
        _ => c,
    })
}

/// The later of two changes `a` and `b` of one pane is a refusal of a
/// class the pane took between them.
fn class_forced(fx: &Fx, o: &Out, a: (i64, u64), b: (i64, u64)) -> bool {
    let (first, then) = if a.0 <= b.0 { (a, b) } else { (b, a) };
    o.refusals.iter().any(|r| r.0 == then.0 && r.2 == then.1) && class_at(fx, then.1, then.0) != class_at(fx, first.1, first.0)
}

fn h(fx: &Fx, at: i64) -> f64 {
    (at - fx.t0) as f64 / 3600.0
}

/// One change: planned (from, to, exempt) or a refusal (refused on).
fn why(o: &Out, at: i64, sid: u64) -> String {
    if let Some(p) = o.planned.iter().find(|x| x.0 == at && x.1 == sid) {
        return format!("planned P{}>P{} kind={:?} exempt={}", p.2, p.3, p.4, p.5);
    }
    match o.refusals.iter().find(|x| x.0 == at && x.2 == sid) {
        Some(r) => format!("refused on P{}", r.1),
        None => "other".into(),
    }
}

fn pairs(fx: &Fx, o: &Out) -> Vec<String> {
    let mut v = Vec::new();
    for (k, a) in o.moves.iter().enumerate() {
        for b in o.moves[k + 1..].iter().filter(|b| b.1 == a.1 && (b.0 - a.0).abs() < 3600) {
            let binds: Vec<String> = fx
                .events
                .iter()
                .filter(|(at, _)| (*at - a.0).abs() < 4 * 3600)
                .filter_map(|(at, e)| match e {
                    Ev::Bind(s, to, c) if *s == a.1 => Some(format!("+{:.2}h bind P{to} {c:?}", h(fx, *at))),
                    _ => None,
                })
                .collect();
            let forced = class_forced(fx, o, *a, *b);
            v.push(format!("pane {} +{:.2}h [{}] then +{:.2}h [{}] class_forced={forced}; record: {}", a.1, h(fx, a.0), why(o, a.0, a.1), h(fx, b.0), why(o, b.0, b.1), binds.join(", ")));
        }
    }
    v
}

#[test]
#[ignore = "a diagnostic: full's changes of one pane within an hour, at every cut"]
fn sched_replay_full_twice_in_an_hour_diagnostic() {
    for back_h in CUTS {
        let fx = cut(&fixture(), back_h);
        let o = run(&fx, Mode::Planner(Limits::FULL));
        for p in pairs(&fx, &o) {
            println!("TWICE cut=-{back_h}h {p}");
        }
        println!("TWICE cut=-{back_h}h end");
    }
}
