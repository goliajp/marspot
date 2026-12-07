//! A live switch that went and then failed: recorded as failed, tried
//! again no sooner than the cool-down, and given up after a few in a row.

use std::sync::atomic::Ordering;

use super::super::super::stop_paying::COOL_DOWN;
use super::super::MAX_FAILURES;
use super::*;

const COOL_S: i64 = COOL_DOWN.as_secs() as i64;

/// How many switches were asked for since the last call.
fn begins(w: &World) -> usize {
    let mut n = 0;
    while let Some(a) = w.asks.next() {
        n += usize::from(a == Ask::Begin { sid: SID, codex: CODEX, kind: crate::plugins::peerbus::moving::MoveKind::Allocation });
    }
    n
}

/// Peerbus lets the asked switch go, and the shell follows it.
fn let_go(w: &mut World) {
    moving::post(SID, CODEX, go(w));
    w.plugin.follow_switches(&w.host);
}

#[test]
fn codex_auto_switch_records_a_failed_live_switch_as_failed_and_waits_the_cool_down() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    w.host.refuse.store(true, Ordering::Relaxed);
    w.pass(Some(vec![WANT]), NOW);
    assert_eq!(begins(&w), 1);
    let_go(&mut w);
    assert_eq!(w.host.logged("codex.auto_switch.failed"), ["sid=487 why=switch_failed"]);
    let said = w.host.said();
    let failed = "to=P1 why=out mode=live thread=1 argv=1 switching=0 cool_down=0 told=0 locks=1 held=- decision=failed:switch_failed";
    assert_eq!(said, [failed], "recorded as failed, not as switched");
    replays(&said);
    w.host.refuse.store(false, Ordering::Relaxed);
    for t in [NOW + RECHECK_S, NOW + 5 * RECHECK_S, NOW + COOL_S - 1] {
        assert!(w.pass(None, t).is_empty() && begins(&w) == 0, "not tried again at +{}s", t - NOW);
    }
    w.pass(None, NOW + COOL_S);
    assert_eq!(begins(&w), 1, "tried again once the cool-down is over");
    let_go(&mut w);
    let said = w.host.said();
    assert!(said.len() == 1 && said[0].ends_with("held=- decision=switch"), "the second try is said: {said:?}");
    assert_eq!(*w.host.submitted.lock().unwrap(), ["codex.profile_switch"]);
}

#[test]
fn codex_auto_switch_holds_a_move_after_repeated_failures() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    w.host.refuse.store(true, Ordering::Relaxed);
    let mut t = NOW;
    w.pass(Some(vec![WANT]), t);
    let (mut tries, mut lines, mut gave_up) = (Vec::new(), Vec::new(), Vec::new());
    // once a minute for an hour, the allocation still wanting the same move
    for _ in 0..60 {
        if begins(&w) > 0 {
            tries.push(t);
            let_go(&mut w);
            gave_up.extend(w.host.logged("codex.auto_switch.gave_up"));
            lines.extend(w.host.said());
        }
        t += RECHECK_S;
        lines.extend(w.pass(Some(vec![WANT]), t));
    }
    assert_eq!(tries.len(), usize::from(MAX_FAILURES), "tried up to the cap, then held: {tries:?}");
    assert!(tries.windows(2).all(|p| p[1] - p[0] >= COOL_S), "never more often than the cool-down: {tries:?}");
    assert_eq!(lines.len(), usize::from(MAX_FAILURES), "{lines:?}");
    assert!(lines.iter().all(|l| l.ends_with("decision=failed:switch_failed")), "no failed try recorded as a switch: {lines:?}");
    replays(&lines);
    assert_eq!(gave_up, [format!("sid=487 to=P1 failures={MAX_FAILURES}")]);
    assert!(w.host.submitted.lock().unwrap().is_empty());
    // the allocation wants something else, then this move again: a new move, tried at once
    w.pass(Some(Vec::new()), t + 1);
    w.pass(Some(vec![WANT]), t + 2);
    assert_eq!(begins(&w), 1);
}

#[test]
fn codex_auto_switch_hears_of_a_switch_whose_codex_went_before_it_began() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    w.pass(Some(vec![WANT]), NOW);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, kind: crate::plugins::peerbus::moving::MoveKind::Allocation }));
    w.plugin.panes.remove(&SID);
    let_go(&mut w);
    assert_eq!(w.host.logged("switch.no_pane").len(), 1);
    assert_eq!(w.host.logged("codex.auto_switch.failed"), ["sid=487 why=switch_failed"]);
    assert!(w.host.submitted.lock().unwrap().is_empty());
}
