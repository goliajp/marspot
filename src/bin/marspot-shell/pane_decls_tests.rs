use super::*;

fn flush_all(d: &mut PaneDecls<String>) -> Vec<(u64, String)> {
    let mut sent = Vec::new();
    d.flush(|sid, v| {
        sent.push((sid, v.clone()));
        true
    });
    sent.sort();
    sent
}

#[test]
fn same_value_twice_is_sent_once() {
    let mut d = PaneDecls::new();
    assert!(d.declare(1, "a".to_string()));
    assert_eq!(flush_all(&mut d), vec![(1, "a".to_string())]);
    assert!(!d.declare(1, "a".to_string()));
    assert!(flush_all(&mut d).is_empty());
}

#[test]
fn changed_value_is_sent() {
    let mut d = PaneDecls::new();
    d.declare(1, "a".to_string());
    flush_all(&mut d);
    assert!(d.declare(1, "b".to_string()));
    assert_eq!(flush_all(&mut d), vec![(1, "b".to_string())]);
}

#[test]
fn change_and_change_back_before_a_flush_sends_nothing() {
    let mut d = PaneDecls::new();
    d.declare(1, "a".to_string());
    flush_all(&mut d);
    d.declare(1, "b".to_string());
    d.declare(1, "a".to_string());
    assert!(flush_all(&mut d).is_empty());
}

#[test]
fn new_core_gets_everything_declared_exactly_once() {
    let mut d = PaneDecls::new();
    d.declare(1, "a".to_string());
    d.declare(2, "b".to_string());
    flush_all(&mut d);
    d.core_replaced();
    assert_eq!(
        flush_all(&mut d),
        vec![(1, "a".to_string()), (2, "b".to_string())]
    );
    assert!(flush_all(&mut d).is_empty());
}

#[test]
fn a_send_that_failed_is_sent_after_attach() {
    let mut d = PaneDecls::new();
    d.declare(1, "a".to_string());
    d.flush(|_, _| false);
    d.flush(|_, _| false);
    d.core_replaced();
    assert_eq!(flush_all(&mut d), vec![(1, "a".to_string())]);
}

#[test]
fn a_send_that_failed_is_retried_without_attach() {
    let mut d = PaneDecls::new();
    d.declare(1, "a".to_string());
    d.flush(|_, _| false);
    assert_eq!(flush_all(&mut d), vec![(1, "a".to_string())]);
}

#[test]
fn recede_level_survives_a_restart() {
    let mut d: PaneDecls<u32> = PaneDecls::new();
    d.declare(7, 2);
    d.flush(|_, _| true);
    d.core_replaced();
    let mut sent = Vec::new();
    d.flush(|sid, v| {
        sent.push((sid, *v));
        true
    });
    assert_eq!(sent, vec![(7, 2)]);
}

#[test]
fn retained_out_sessions_are_not_resent() {
    let mut d = PaneDecls::new();
    d.declare(1, "a".to_string());
    d.declare(2, "b".to_string());
    flush_all(&mut d);
    d.retain(|sid| sid == 2);
    d.core_replaced();
    assert_eq!(flush_all(&mut d), vec![(2, "b".to_string())]);
    // a session that comes back is news again
    assert!(d.declare(1, "a".to_string()));
    assert_eq!(flush_all(&mut d), vec![(1, "a".to_string())]);
}

#[test]
fn helper_strip_goes_only_to_a_core_that_takes_it() {
    let mut look = PaneLook::new();
    look.strips.declare(7, HelperStrip::empty(7));
    look.titles.declare(7, "t".into());
    let flush = |look: &mut PaneLook, caps: u32| {
        let mut out = Vec::new();
        look.flush(caps, |t, p| {
            out.push((t, p));
            true
        });
        out
    };
    let sent = flush(&mut look, !CAP_HELPER_STRIP);
    assert_eq!(sent.iter().map(|s| s.0).collect::<Vec<_>>(), [MsgType::PaneTitle]);
    // it says so after its hello
    let sent = flush(&mut look, CAP_HELPER_STRIP);
    assert_eq!(sent.len(), 1);
    assert_eq!(shell_proto::decode_helper_strip(&sent[0].1).unwrap(), HelperStrip::empty(7));
    assert!(flush(&mut look, CAP_HELPER_STRIP).is_empty());
    look.core_replaced();
    assert_eq!(flush(&mut look, 0).len(), 1, "the new core has not said");
    assert_eq!(flush(&mut look, CAP_HELPER_STRIP).len(), 1);
}

#[test]
fn helper_strip_end_marker_follows_every_record_once_a_core() {
    let mut look = PaneLook::new();
    for sid in [7, 8] {
        look.strips.declare(sid, HelperStrip::empty(sid));
    }
    let flush = |look: &mut PaneLook, fails: u64| {
        let mut out = Vec::new();
        look.flush(CAP_HELPER_STRIP, |_, p| {
            let root = shell_proto::decode_helper_strip(&p).unwrap().root_sid;
            let ok = root != fails;
            out.extend(ok.then_some(root));
            ok
        });
        out
    };
    assert_eq!(flush(&mut look, 8), [7], "not all of it was declared");
    look.strips_known = true;
    assert_eq!(flush(&mut look, 8), [], "one did not reach the core");
    assert_eq!(flush(&mut look, 0), [8], "nor did the marker");
    assert_eq!(flush(&mut look, 99), [0]);
    look.strips.declare(9, HelperStrip::empty(9));
    assert_eq!(flush(&mut look, 99), [9], "a core is told once");
    look.core_replaced();
    let again = flush(&mut look, 99);
    assert_eq!((again.len(), again.last()), (4, Some(&0)));
}

/// A new core is told again which panes are driven, so its first key
/// for one is dropped too; a failure the old core already showed is
/// not shown again.
#[test]
fn a_new_core_is_told_the_driven_panes_and_not_the_old_failures() {
    use marspot::shell_proto::{decode_pane_busy, BusyEnd, BusyVerb, BusyWhy, PaneBusy, PaneFree};
    let busy = PaneBusy {
        verb: BusyVerb::Restoring,
        why: BusyWhy::None,
        why_a: String::new(),
        why_b: String::new(),
        agent: String::new(),
        model: String::new(),
        dir: String::new(),
        steps: Vec::new(),
        current: 0,
        started_ms: 5,
        bound_ms: 1_000,
    };
    let mut look = PaneLook::new();
    look.busy.declare(1, BusyDecl::Busy(busy.clone()));
    look.busy.declare(2, BusyDecl::Free(PaneFree { end: BusyEnd::TimedOut, step: 0, detail: String::new() }));
    let sent = |look: &mut PaneLook| {
        let mut out = Vec::new();
        look.flush(0, |t, p| {
            out.push((t, p));
            true
        });
        out
    };
    assert_eq!(sent(&mut look).len(), 2);
    assert!(sent(&mut look).is_empty(), "told once");
    look.core_replaced();
    let again = sent(&mut look);
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].0, MsgType::PaneBusy);
    assert_eq!(decode_pane_busy(&again[0].1).unwrap(), (1, busy), "the same card, its start unchanged");
    look.retain(|sid| sid != 1);
    look.core_replaced();
    assert!(sent(&mut look).is_empty(), "a closed pane is told of no more");
}

#[test]
fn a_new_core_is_told_the_running_countdowns_and_not_the_ended_ones() {
    use crate::plugins::pty_op::busy::countdown::CountdownDecl;
    use marspot::shell_proto::{decode_pane_countdown, decode_pane_countdown_end, CountdownEnd, PaneCountdown};
    let c = PaneCountdown { started_ms: 5, secs: 5, latest_ms: 65_005, row: "A1".into(), from: "P1".into(), to: "P2".into() };
    let mut look = PaneLook::new();
    look.countdown.declare(1, CountdownDecl::Count(c.clone()));
    look.countdown.declare(2, CountdownDecl::End(CountdownEnd::Cancelled));
    let sent = |look: &mut PaneLook| {
        let mut out = Vec::new();
        look.flush(0, |t, p| {
            out.push((t, p));
            true
        });
        out
    };
    let first = sent(&mut look);
    assert_eq!(first.len(), 2);
    let end = first.iter().find(|f| f.0 == MsgType::PaneCountdownEnd).expect("the end");
    assert_eq!(decode_pane_countdown_end(&end.1).unwrap(), (2, CountdownEnd::Cancelled));
    look.core_replaced();
    let again = sent(&mut look);
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!((again[0].0, decode_pane_countdown(&again[0].1).unwrap()), (MsgType::PaneCountdown, (1, c)));
}
