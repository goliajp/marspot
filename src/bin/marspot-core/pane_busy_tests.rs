//! A pane marspot drives drops the person's input until the shell
//! frees it or its bound runs out, and shows a card meanwhile.

use std::time::{Duration, Instant};

use marspot::input::{KeyState, KeyText, LogicalKey, NamedKey};
use marspot::shell_proto::{BusyStep, BusyStepKind, BusyVerb, BusyWhy, encode_pane_busy, encode_pane_free};

use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::context_menu::menu_pick::tests::app_of;

pub(crate) fn busy(started_ms: u64, bound_ms: u32) -> PaneBusy {
    PaneBusy {
        verb: BusyVerb::Restoring,
        why: BusyWhy::MachineRestarted,
        why_a: String::new(),
        why_b: String::new(),
        agent: "claude".into(),
        model: "fable5.2".into(),
        dir: "/w/p".into(),
        steps: vec![
            BusyStep { kind: BusyStepKind::StartShell, arg: "/w/p".into() },
            BusyStep { kind: BusyStepKind::ApplyLaunchArgs, arg: String::new() },
        ],
        current: 0,
        started_ms,
        bound_ms,
    }
}

pub(crate) fn frame_busy(sid: u64, b: &PaneBusy) -> Frame {
    Frame::new(MsgType::PaneBusy, encode_pane_busy(sid, b))
}

fn frame_free(sid: u64, end: BusyEnd) -> Frame {
    Frame::new(MsgType::PaneFree, encode_pane_free(sid, &PaneFree { end, step: 1, detail: String::new() }))
}

fn key(state: KeyState, c: char) -> MarspotKeyEvent {
    let logical = if c == '\r' { LogicalKey::Named(NamedKey::Enter) } else { LogicalKey::Char(c) };
    MarspotKeyEvent { state, logical, text: Some(KeyText::from(c)), ..Default::default() }
}

fn type_text(app: &mut CoreApp, text: &str) {
    for c in text.chars() {
        for state in [KeyState::Pressed, KeyState::Released] {
            app.key(0, key(state, c), Modifiers::default());
        }
    }
}

#[test]
fn a_lock_holds_until_freed_or_until_its_bound_and_only_its_own_pane() {
    let mut b = Busies::default();
    let lock = busy(1_000, 10_000);
    assert!(b.busy(7, lock.clone()));
    assert!(!b.busy(7, lock.clone()), "the same card again is no news");
    assert!(b.locks(7, 5_000) && !b.locks(8, 5_000));
    assert!(!b.locks(7, 11_000), "past its bound it holds nothing, whatever the shell said");
    assert_eq!(b.expire(5_000), Vec::<u64>::new());
    assert_eq!(b.expire(11_000), vec![7]);
    assert!(matches!(b.0.get(&7), Some(State::Failed(Some(_), f)) if f.end == BusyEnd::OverBound), "it says it ran over");

    assert!(b.busy(7, lock.clone()));
    assert_eq!(b.free(7, PaneFree { end: BusyEnd::Done, step: 2, detail: String::new() }), Some(0));
    assert!(b.0.is_empty(), "a sequence that finished leaves nothing up");
    b.busy(7, lock);
    b.free(7, PaneFree { end: BusyEnd::TimedOut, step: 1, detail: "x".into() });
    assert!(!b.locks(7, 5_000), "a failure unlocks");
    assert!(b.card(7, "p", 5_000).is_some_and(|c| c.contains(t(Msg::BusyInputUnlocked))));
}

#[test]
fn the_loop_wakes_for_a_shown_locks_next_second_and_for_any_locks_bound_only() {
    let mut b = Busies::default();
    b.busy(1, busy(1_000, 10_000));
    assert_eq!(b.wait(3_400, |_| true), Some(Duration::from_millis(600)), "the elapsed second turns");
    assert_eq!(b.wait(3_400, |_| false), Some(Duration::from_millis(7_600)), "hidden: only its bound");
    assert!(b.turned(3_400, |_| true));
    assert!(!b.turned(3_900, |_| true), "the same second is drawn once");
    assert!(!b.turned(4_100, |_| false), "a hidden one is not drawn");
    b.free(1, PaneFree { end: BusyEnd::Failed, step: 0, detail: String::new() });
    assert_eq!(b.wait(5_000, |_| true), None, "a failure's card waits on nothing");
}

#[test]
fn keys_pastes_and_compositions_for_a_locked_pane_are_dropped_and_the_card_shows() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    let lock = busy(now_ms(), 60_000);
    app.route_pane_control(frame_busy(1, &lock));
    assert!(app.busy_locks(1) && !app.busy_locks(2));
    win!(app, 0).focused_idx = 0;
    type_text(&mut app, "ls");
    app.preedit(0, "に".into());
    assert!(win!(app, 0).ime_preedit.is_empty(), "a composition does not start over a locked pane");
    // Cmd-V: the paste is taken before the pasteboard is read
    let cmd = Modifiers { super_: true, ..Default::default() };
    app.key(0, key(KeyState::Pressed, 'v'), cmd);
    app.key(0, key(KeyState::Released, 'v'), cmd);
    // the context menu's clear scrollback writes into the pane too
    app.dispatch_context_action(0, ContextMenuAction::ClearScrollback, ContextRegion::Pane(0));
    match app.notices.busy.0.get(&1) {
        // a release follows its dropped press without being counted again
        Some(State::Locked(l)) => assert_eq!(l.dropped, 5, "the two presses, the composition, the paste and the clear"),
        _ => panic!("still locked"),
    }
    let card = app.busy_card(Some(1), "devops").expect("a card over it");
    assert!(card.contains(t(Msg::BusyRestoring)) && card.contains(t(Msg::BusyInputLocked)), "{card:?}");
    assert!(app.busy_card(Some(2), "other").is_none());

    app.route_pane_control(frame_free(1, BusyEnd::Done));
    assert!(!app.busy_locks(1) && app.busy_card(Some(1), "devops").is_none(), "done: input back, card gone");
}

#[test]
fn a_failure_leaves_its_card_until_the_next_key_and_a_closed_pane_takes_its_lock_along() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    win!(app, 0).focused_idx = 0;
    app.route_pane_control(frame_busy(1, &busy(now_ms(), 60_000)));
    app.route_pane_control(frame_free(1, BusyEnd::TimedOut));
    let card = app.busy_card(Some(1), "devops").expect("the failure is said");
    assert!(card.contains(t(Msg::BusyEndTimedOut)) && card.contains(t(Msg::BusyInputUnlocked)), "{card:?}");
    // a key into this vacant slot would start a session; the real one is in the test below
    app.busy_failure_seen(0);
    assert!(app.busy_card(Some(1), "devops").is_none(), "a key put it away");

    app.route_pane_control(frame_busy(2, &busy(now_ms(), 60_000)));
    app.close_session(0, 1);
    assert!(app.notices.busy.0.is_empty(), "a closed pane's lock goes with it");
}

#[test]
fn a_lock_whose_shell_went_quiet_comes_off_at_its_bound() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1]);
    // what is left when the shell died mid-sequence: a lock nobody frees
    app.route_pane_control(frame_busy(1, &busy(now_ms().saturating_sub(5_000), 5_200)));
    assert!(app.busy_locks(1));
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.busy_locks(1) && Instant::now() < deadline {
        std::thread::sleep(app.busy_wait().unwrap_or(Duration::from_millis(50)).min(Duration::from_millis(100)));
        app.busy_tick();
    }
    assert!(!app.busy_locks(1), "the bound let it go");
    assert!(app.busy_card(Some(1), "p").is_some_and(|c| c.contains(t(Msg::BusyEndOverBound))));
}

/// Across the real layers: what is typed into a locked pane never
/// reaches its shell, and what is typed after it is freed does.
#[test]
fn keys_typed_into_a_locked_pane_never_reach_a_real_shell() {
    let sb = Sandbox::new();
    let (tx, _rx) = marspot_term::mailbox::channel();
    let sid = marspot_term::session_registry::allocate_next_session_id().unwrap();
    let pane = spawn_l3_pane_with_cwd(60, 16, sid, "", &tx).expect("real L3 spawn (is marspot-session built?)");
    let mut app = crate::window_state_tests::app_in(sb.dir(), vec![crate::window_state_tests::win(1, vec![pane])]);
    app.rebuild_layout(0);
    let screen = |app: &mut CoreApp| {
        let p = &mut win!(app, 0).panes[0];
        p.pump();
        p.screen_rows().into_iter().map(|r| r.text).collect::<Vec<_>>().join("\n")
    };
    // the shell is up once it echoes what is typed
    let deadline = Instant::now() + Duration::from_secs(20);
    while !screen(&mut app).contains("READY") && Instant::now() < deadline {
        win!(app, 0).panes[0].session_mut().forward_inject_input(b"echo READ\"\"Y\r");
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(screen(&mut app).contains("READY"), "the shell never came up");

    app.route_pane_control(frame_busy(sid, &busy(now_ms(), 60_000)));
    type_text(&mut app, "echo LOCKED\r");
    std::thread::sleep(Duration::from_millis(500));
    // a failure: its card stays up until the next key, which goes through
    app.route_pane_control(frame_free(sid, BusyEnd::TimedOut));
    assert!(app.busy_card(Some(sid), "p").is_some());
    type_text(&mut app, "echo FR\"\"EE\r");
    assert!(app.busy_card(Some(sid), "p").is_none(), "the key put the failure's card away");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !screen(&mut app).contains("FREE") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let shown = screen(&mut app);
    assert!(shown.contains("FREE"), "input after the lock reached the shell:\n{shown}");
    assert!(!shown.contains("LOCKED"), "input during the lock reached the shell:\n{shown}");
}
