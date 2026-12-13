//! The allocation's codex moves judged by the switch rules: a codex
//! started by hand or switched from the menu stays (B1, B2 × P1, P2), a
//! resting move waits for the turn (B2 × P3) where a move off a spent
//! account does not (B1 × P3), and a live move counts down first and a
//! cancel holds it.  The card says a notice went only when one did.

use marspot::shell_proto::{BusyStepKind, CancelBy};

use super::super::super::pane::PaneCodex;
use super::super::super::switch::{switch_card, By};
use super::*;
use crate::plugins::pty_op::busy::countdown as wire;

const REST: Want = Want { why: "plan", ..WANT };

fn run(w: &mut World, wants: Option<Vec<Want>>, now: i64) {
    w.plugin.rules_inbox(&w.host);
    w.plugin.auto_switch(&w.host, wants, now);
}

fn begun(w: &World) -> bool {
    let mut any = false;
    while let Some(a) = w.asks.next() {
        any |= matches!(a, Ask::Begin { sid: SID, .. });
    }
    any
}

fn rule(w: &World, what: &str) -> bool {
    w.host.logged("svc.switch.rule").iter().any(|l| l.contains(what))
}

fn turn_running(w: &World) {
    let h = w.home.path().join(".codex-profile-2");
    let v = ThreadView { codex: CODEX, home: h, thread: THREAD.into(), idle: false, turn_running: true, ends: Default::default(), resume_unconfirmed_until: None };
    publish_threads([(SID, v)].into_iter().collect());
}

#[test]
fn a_codex_started_by_hand_is_not_moved_until_its_hold_ends() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    w.plugin.guard.saw(&w.host, SID, CODEX, Some(2), Some("shell".into()), None);
    run(&mut w, Some(vec![WANT]), NOW);
    assert!(!begun(&w), "held");
    assert!(rule(&w, "agent=codex row=B1 col=P1 verdict=hold why=started_by_hand"), "{:?}", w.host.logged("svc.switch.rule"));
    // another process in its place ends the hold
    let other = ProcId { pid: CODEX.pid - 1, start_us: 2 };
    w.plugin.guard.saw(&w.host, SID, other, Some(2), None, None);
    assert!(w.host.logged("svc.switch.person").iter().any(|l| l.contains("col=P1 on=0 why=exited")));
    run(&mut w, None, NOW + RECHECK_S);
    assert!(begun(&w), "judged as any pane once the hold ended");
}

#[test]
fn a_menu_switch_is_a_pick_that_no_allocation_move_takes() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    let dir = w.home.path().join(".codex-profile-1");
    w.plugin.switch_profile(&w.host, SID, 1, dir);
    assert!(begun(&w), "the person's switch is asked for");
    // the switch ended; its cool-down is the B rows' input and is not what holds here
    w.plugin.switches = Default::default();
    assert!(w.host.logged("svc.switch.person").iter().any(|l| l.contains("col=P2 on=1 why=picked account=P1")));
    for want in [WANT, REST] {
        run(&mut w, Some(vec![want]), NOW);
        w.plugin.auto.pending.clear();
    }
    assert!(!begun(&w));
    assert!(rule(&w, "row=B1 col=P2 verdict=hold why=picked") && rule(&w, "row=B2 col=P2 verdict=hold"));
}

#[test]
fn a_running_turn_holds_a_resting_move_but_not_a_move_off_a_spent_account() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    turn_running(&w);
    run(&mut w, Some(vec![REST]), NOW);
    assert!(!begun(&w) && rule(&w, "row=B2 col=P3 verdict=hold why=at_work"));
    w.plugin.auto.pending.clear();
    run(&mut w, Some(vec![WANT]), NOW + 1);
    assert!(begun(&w) && rule(&w, "row=B1 col=P3 verdict=countdown"));
}

#[test]
fn a_live_move_counts_down_and_a_cancel_holds_it() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    run(&mut w, Some(vec![WANT]), NOW);
    assert!(!begun(&w), "not before the count ran out");
    assert!(w.host.logged("svc.switch.countdown.shown").iter().any(|l| l.contains("row=B1 from=P2 to=P1 secs=5")));
    wire::cancelled(SID, CancelBy::Key);
    run(&mut w, None, NOW + 1);
    assert!(w.host.logged("svc.switch.retry.scheduled").iter().any(|l| l.contains(&format!("sid={SID} row=B1 n=1"))));
    run(&mut w, None, NOW + RECHECK_S + 1);
    assert!(!begun(&w), "a cancel holds the row");
}

#[test]
fn only_the_credits_rule_says_it_told_the_session() {
    let pane = PaneCodex { sid: SID, codex: CODEX, shell_pid: 1, profile: Some(2), argv: None };
    let noticed = |by| switch_card(&pane, (by, 1), None, None, THREAD).steps.iter().any(|s| s.kind == BusyStepKind::NoticeSent);
    assert!(noticed(By::Credits));
    assert!(!noticed(By::Plan), "the allocation's move sends no notice");
    assert!(!noticed(By::Menu));
}
