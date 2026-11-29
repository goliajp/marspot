use super::*;
use crate::sched::level2::plan;
use crate::sched::level2::tests::{acct, input, pane};

/// 2026-11-29 12:18: P4 holds 23 points and renews in 132 h; four
/// attended other-model panes on it empty it within hours.  Under
/// balanced every switch the plan makes off P4 avoids a refusal: it
/// lowers J's refusal term by more than it costs, so J falls.
#[test]
fn sched_why_a_switch_off_an_account_that_empties_avoids_a_refusal() {
    let a = [acct(1, 1.0, 0.5, 120.0), acct(4, 0.23, 0.0, 132.0), acct(7, 0.82, 0.405, 49.0)];
    let mut p = [pane(441, 4, false, 0.0, 0.009), pane(481, 4, false, 0.0, 0.009), pane(482, 4, false, 0.0, 0.012), pane(488, 4, false, 0.0, 0.009)];
    for x in &mut p {
        x.attended = true;
    }
    let i = crate::sched::level2::Input { limits: crate::sched::level2::Limits::BALANCED, ..input(&a, &p) };
    let pl = plan(&i, None);
    let why = reasons(&i, &pl);
    assert_eq!(why.len(), pl.switches.len());
    let off: Vec<&Why> = why.iter().filter(|w| w.from == 4).collect();
    assert!(!off.is_empty(), "{:?}", pl.switches);
    for w in off {
        assert_eq!(w.word(), "refusal_avoided", "{w:?}");
        assert!(w.dj.c < 0.0 && w.dj.total < 0.0 && w.dj.f > 0.0, "{w:?}");
        let line = w.line(0x0037_d98d);
        assert!(line.starts_with(&format!("plan=0037d98d sw={}:P4>P{}#{} why=refusal_avoided dJ=-", w.sid, w.to, w.order)) && line.contains(" dJf=+"), "{line}");
        assert!(line.len() < 300, "{line}");
    }
}

#[test]
fn sched_why_a_switch_that_lowers_nothing_says_so() {
    let mut w = Why { sid: 1, from: 2, to: 3, order: 0, dj: J { total: 0.0005, f: 0.0005, ..J::default() } };
    assert_eq!(w.word(), "no_gain");
    assert!(w.line(1).ends_with(" dJ=+0.05 dJa=0.00 dJb=0.00 dJc=0.00 dJe=0.00 dJf=+0.05"), "{}", w.line(1));
    w.dj = J { total: -0.001, a: -0.0015, f: 0.0005, ..J::default() };
    assert_eq!(w.word(), "lapse_avoided");
}
