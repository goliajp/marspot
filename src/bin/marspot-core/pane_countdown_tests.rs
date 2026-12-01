//! The countdown card before an unasked account move: `c` or a click
//! cancels it, other input goes through and starts it over, a lock or
//! the shell's end takes it down, and nothing wakes the loop for it but
//! its next second while it is shown.

use std::time::{Duration, Instant};

use marspot::input::{KeyState, KeyText, LogicalKey};
use marspot::shell_proto::{decode_countdown_cancel, decode_countdown_shown, encode_pane_countdown, encode_pane_countdown_end, CountdownEnd};
use marspot::ui::strings::{self, Arg};

use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::context_menu::menu_pick::tests::app_of;
use crate::notices::pane_busy::tests::{busy, frame_busy};

fn count(started_ms: u64) -> PaneCountdown {
    PaneCountdown { started_ms, secs: 5, latest_ms: started_ms + 60_000, row: "A1".into(), from: "P6".into(), to: "P9".into() }
}

fn frame(sid: u64, c: &PaneCountdown) -> Frame {
    Frame::new(MsgType::PaneCountdown, encode_pane_countdown(sid, c))
}

fn key(app: &mut CoreApp, c: char, mods: Modifiers) {
    for state in [KeyState::Pressed, KeyState::Released] {
        app.key(0, MarspotKeyEvent { state, logical: LogicalKey::Char(c), text: Some(KeyText::from(c)), ..Default::default() }, mods);
    }
}

fn sent(app: &CoreApp, t: MsgType) -> Vec<Vec<u8>> {
    app.pending_to_shell.iter().filter(|f| f.0 == t).map(|f| f.1.clone()).collect()
}

fn shown_card(app: &mut CoreApp, sid: u64) -> Option<String> {
    app.countdown_cards_refresh(0, win!(app, 0).panes.len());
    app.notices.countdown.text(sid).map(String::from)
}

#[test]
fn the_wait_is_the_next_second_while_shown_and_only_the_grace_while_hidden() {
    let mut n = Countdowns::default();
    assert_eq!(n.wait(0, |_| true), None, "no countdown: nothing to wake for");
    n.start(1, count(1_000));
    assert_eq!(n.wait(2_400, |_| true), Some(Duration::from_millis(600)), "the second turns");
    assert_eq!(n.wait(2_400, |_| false), Some(Duration::from_millis(3_600 + GRACE_MS)), "hidden: only when it comes down");
    assert_eq!(n.wait(6_500, |_| true), Some(Duration::from_millis(GRACE_MS - 500)), "counted out: only the grace");
    assert!(n.turned(2_400, |_| true) && !n.turned(2_400, |_| false), "a hidden card is not drawn again");
    n.card(1, 2_400);
    assert!(!n.turned(2_900, |_| true), "the same second is drawn once");
    assert!(n.turned(3_000, |_| true));
    assert_eq!(n.expire(6_000 + GRACE_MS - 1), Vec::<u64>::new());
    assert_eq!(n.expire(6_000 + GRACE_MS), vec![1], "the shell never said: it comes down by itself");
}

#[test]
fn a_key_starts_the_count_over_but_never_past_the_latest_end() {
    let mut n = Countdowns::default();
    n.start(1, count(1_000));
    n.typed(1, 3_000);
    assert_eq!(n.0[&1].ends(), 8_000);
    n.typed(1, 59_000);
    assert_eq!(n.0[&1].ends(), 61_000, "the latest end the shell gave");
    n.typed(1, 70_000);
    assert_eq!(n.0[&1].ends(), 61_000);
}

#[test]
fn c_cancels_other_keys_go_through_and_a_modified_or_composed_c_does_not_cancel() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    win!(app, 0).focused_idx = 0;
    let c = count(pane_busy::now_ms());
    app.route_pane_control(frame(1, &c));
    let shown: Vec<(u64, u64)> = sent(&app, MsgType::CountdownShown).iter().map(|p| decode_countdown_shown(p).unwrap()).collect();
    assert_eq!(shown, vec![(1, c.started_ms)], "the shell hears it was drawn");
    let text = shown_card(&mut app, 1).expect("a card over pane 1");
    assert!(text.contains(&strings::text(Arg::CountdownOut("P6"))), "{text:?}");
    assert!(shown_card(&mut app, 2).is_none());

    // asked of the countdown alone: a key let through would start a session in this vacant slot
    let press = |c: char| MarspotKeyEvent { state: KeyState::Pressed, logical: LogicalKey::Char(c), text: Some(KeyText::from(c)), ..Default::default() };
    assert!(!app.countdown_takes_key(0, &press('x'), Modifiers::default()), "another key goes to the pane");
    assert!(!app.countdown_takes_key(0, &press('c'), Modifiers { control: true, ..Default::default() }), "ctrl-c is the program's");
    win!(app, 0).ime_preedit = "か".into();
    assert!(!app.countdown_takes_key(0, &press('c'), Modifiers::default()), "a c being composed is the composition's");
    win!(app, 0).ime_preedit.clear();
    assert!(app.notices.countdown.has(1) && sent(&app, MsgType::CountdownCancel).is_empty(), "none of those cancels");

    key(&mut app, 'c', Modifiers::default());
    let cancels: Vec<_> = sent(&app, MsgType::CountdownCancel).iter().map(|p| decode_countdown_cancel(p).unwrap()).collect();
    assert_eq!(cancels, vec![(1, CancelBy::Key)]);
    assert!(shown_card(&mut app, 1).is_none(), "the card came down at once");
    assert_eq!(app.countdown_wait(), None, "and nothing waits on it");
}

#[test]
fn a_click_on_the_card_cancels_and_a_click_elsewhere_does_not() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    app.route_pane_control(frame(2, &count(pane_busy::now_ms())));
    assert!(!app.countdown_press(0, 1.0, 1.0));
    let r = app.countdown_card_at(0, 1, 2).expect("the card stands over pane 2");
    assert!(app.countdown_press(0, r.x + r.w / 2.0, r.y_top + r.h / 2.0));
    let cancels: Vec<_> = sent(&app, MsgType::CountdownCancel).iter().map(|p| decode_countdown_cancel(p).unwrap()).collect();
    assert_eq!(cancels, vec![(2, CancelBy::Click)]);
    assert!(!app.notices.countdown.has(2));
}

#[test]
fn a_lock_the_shells_end_or_a_closed_pane_take_the_card_down() {
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[1, 2]);
    let now = pane_busy::now_ms();
    app.route_pane_control(frame(1, &count(now)));
    app.route_pane_control(frame_busy(1, &busy(now, 60_000)));
    assert!(!app.notices.countdown.has(1), "the lock replaced it");
    app.route_pane_control(frame(2, &count(now)));
    app.route_pane_control(Frame::new(MsgType::PaneCountdownEnd, encode_pane_countdown_end(2, CountdownEnd::Done)));
    assert!(!app.notices.countdown.has(2), "the shell ended it");
    app.route_pane_control(frame(2, &count(now)));
    app.close_session(0, 1);
    assert!(app.notices.countdown.0.is_empty(), "a closed pane's card goes with it");
}

fn screen(app: &mut CoreApp) -> String {
    let p = &mut win!(app, 0).panes[0];
    p.pump();
    p.screen_rows().into_iter().map(|r| r.text).collect::<Vec<_>>().join("\n")
}

/// A real shell in the only pane, up and answering, and its id.
fn real_shell(sb: &Sandbox) -> (CoreApp, u64) {
    let (tx, _rx) = marspot_term::mailbox::channel();
    let sid = marspot_term::session_registry::allocate_next_session_id().unwrap();
    let pane = spawn_l3_pane_with_cwd(60, 16, sid, "", &tx).expect("real L3 spawn (is marspot-session built?)");
    let mut app = crate::window_state_tests::app_in(sb.dir(), vec![crate::window_state_tests::win(1, vec![pane])]);
    app.rebuild_layout(0);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !screen(&mut app).contains("READY") && Instant::now() < deadline {
        win!(app, 0).panes[0].session_mut().forward_inject_input(b"echo READ\"\"Y\r");
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(screen(&mut app).contains("READY"), "the shell never came up");
    (app, sid)
}

/// A search bar open over the pane reads the c: the count runs on.
#[test]
fn a_c_typed_into_the_search_bar_is_the_bars_and_not_a_cancel() {
    let sb = Sandbox::new();
    let (mut app, sid) = real_shell(&sb);
    app.route_pane_control(frame(sid, &count(pane_busy::now_ms())));
    win!(app, 0).panes[0].search = Some(marspot::pane::PaneSearch::open());
    key(&mut app, 'c', Modifiers::default());
    assert!(app.notices.countdown.has(sid), "the count runs on");
    assert!(sent(&app, MsgType::CountdownCancel).is_empty());
    assert_eq!(win!(app, 0).panes[0].search.as_ref().map(|s| s.bar.query.as_str()), Some("c"));
}

/// Across the real layers: the `c` that cancels never reaches the
/// pane's shell, and what is typed around it does.
#[test]
fn the_cancelling_c_never_reaches_a_real_shell_and_other_keys_do() {
    let sb = Sandbox::new();
    let (mut app, sid) = real_shell(&sb);
    app.route_pane_control(frame(sid, &count(pane_busy::now_ms())));
    for c in "printf 'Q".chars() {
        key(&mut app, c, Modifiers::default());
    }
    assert!(app.notices.countdown.has(sid), "no c yet");
    key(&mut app, 'c', Modifiers::default());
    assert!(!app.notices.countdown.has(sid), "the c cancelled");
    for c in "Z\\n'\r".chars() {
        key(&mut app, c, Modifiers::default());
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    let printed = |s: &str| s.lines().any(|l| l.trim() == "QZ");
    while !printed(&screen(&mut app)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let shown = screen(&mut app);
    assert!(printed(&shown) && !shown.contains("QcZ"), "the keys around the c went in, the c did not:\n{shown}");
}
