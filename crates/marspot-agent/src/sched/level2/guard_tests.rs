use crate::sched::level2::tests::{acct, input, pane};
use crate::sched::level2::{Grid, Limits, guard, plan};

/// P3 with 50 points left, all of it Fable-usable; P8 with
/// other-model room.  Under balanced, with Fable short, an Opus pane
/// that leaves a spent account goes to P8, not P3; under steady P3 is a
/// target as before.
#[test]
fn sched_guard_keeps_other_models_off_what_only_fable_can_use() {
    let a = [acct(6, 0.002, 0.0, 100.0), acct(3, 0.5, 0.5, 30.0), acct(8, 0.98, 0.51, 140.0)];
    let p = [pane(441, 6, false, 0.0, 0.004)];
    let mut i = input(&a, &p);
    i.limits = Limits::BALANCED;
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1), "P3 has nothing but Fable-usable quota");
    assert!(g.admits(&i, 0, 2));
    let plan = plan(&i, None);
    assert!(plan.switches.iter().all(|s| s.to != 3), "{:?}", plan.switches);
    // with Fable not short P3 is open as far as level 1 leaves the
    // other models a spare there
    i.pi = 0.0;
    assert!(!Grid::new(&i).admits(&i, 0, 1));
    let mut spare = a.clone();
    spare[1].spare = 0.1;
    let mut o = input(&spare, &p);
    o.limits = Limits::BALANCED;
    o.pi = 0.0;
    assert!(Grid::new(&o).admits(&o, 0, 1));
    let mut s = input(&a, &p);
    s.limits = Limits::STEADY;
    assert!(Grid::new(&s).admits(&s, 0, 1), "steady only prices it");
}

/// 428: a Fable session whose agents use Opus about half the time goes
/// where both classes last it, and to a Fable-only account only when no
/// account holds both.
#[test]
fn sched_guard_sends_a_mixed_pane_where_both_classes_last() {
    let p = [pane(428, 6, true, 0.003, 0.003)];
    assert!(guard::mixed(&p[0]) && !guard::mixed(&pane(1, 6, true, 0.003, 0.0001)));
    let a = [acct(6, 0.002, 0.001, 100.0), acct(3, 0.5, 0.5, 30.0), acct(1, 0.7, 0.35, 140.0)];
    let mut i = input(&a, &p);
    i.limits = Limits::BALANCED;
    let g = Grid::new(&i);
    assert!(!g.admits(&i, 0, 1) && g.admits(&i, 0, 2));
    let only_fable = [acct(6, 0.002, 0.001, 100.0), acct(3, 0.5, 0.5, 30.0)];
    let mut j = input(&only_fable, &p);
    j.limits = Limits::BALANCED;
    assert!(Grid::new(&j).admits(&j, 0, 1), "no account holds both: treated as a Fable pane");
}

/// Under full (strict protection) other-model panes wait only once no
/// account has anything but Fable-usable quota left, and only while
/// Fable is short.
#[test]
fn sched_guard_strict_waits_other_models_once_nothing_else_is_left() {
    let p = [pane(441, 3, false, 0.0, 0.004), pane(442, 3, true, 0.004, 0.0)];
    let spent = [acct(3, 0.5, 0.5, 30.0), acct(8, 0.3, 0.3, 140.0)];
    let mut i = input(&spent, &p);
    i.limits = Limits::FULL;
    assert_eq!(guard::waits(&i), vec![441]);
    i.limits = Limits::BALANCED;
    assert!(guard::waits(&i).is_empty(), "protect does not make panes wait");
    i.limits = Limits::FULL;
    i.pi = 0.0;
    assert!(guard::waits(&i).is_empty(), "fable not short");
    let room = [acct(3, 0.5, 0.5, 30.0), acct(8, 0.9, 0.3, 140.0)];
    let mut j = input(&room, &p);
    j.limits = Limits::FULL;
    assert!(guard::waits(&j).is_empty(), "p8 has other-model room");
}

/// Level 1 finds Fable not short (`pi` 0), yet P2 has nothing but
/// Fable-usable quota left (spare 0) and P3 has other-model room.
/// Under balanced and full an Opus pane leaving a spent account does
/// not go to P2; a Fable pane still may.
#[test]
fn sched_guard_holds_while_pi_is_zero_on_an_account_without_spare() {
    let a = [acct(6, 0.002, 0.0, 100.0), acct(2, 0.9, 0.9, 150.0), acct(3, 0.5, 0.1, 150.0)];
    let p = [pane(482, 6, false, 0.0, 0.009), pane(442, 6, true, 0.002, 0.0)];
    for lim in [Limits::BALANCED, Limits::FULL] {
        let mut i = input(&a, &p);
        i.limits = lim;
        i.pi = 0.0;
        let g = Grid::new(&i);
        assert!(!g.admits(&i, 0, 1) && g.admits(&i, 0, 2), "{:?}", lim.profile);
        assert!(g.admits(&i, 1, 1), "a Fable pane uses what only Fable can use");
        let plan = plan(&i, None);
        assert!(plan.switches.iter().all(|x| x.sid != 482 || x.to != 2), "{:?}", plan.switches);
    }
}

/// An account whose renewal passed after its reading is full again
/// though level 1, reading it spent, gave it no spare: with pi at 0 an
/// other-model pane may still go there, as it may while pi is above 0.
#[test]
fn sched_guard_admits_a_renewed_account_while_pi_is_zero() {
    let p = [pane(482, 6, false, 0.0, 0.009)];
    for renewed in [true, false] {
        let mut b = acct(2, 0.5, 0.1, 0.0);
        b.spare = 0.0;
        b.renewed = renewed;
        let a = [acct(6, 0.002, 0.0, 100.0), b];
        for lim in [Limits::BALANCED, Limits::FULL] {
            let mut i = input(&a, &p);
            i.limits = lim;
            i.pi = 0.0;
            assert_eq!(guard::admits(&i, &p[0], &a[1]), renewed, "{:?}", lim.profile);
        }
    }
}
