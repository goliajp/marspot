//! The usage-limit panel claude 2.1.339 opens at the bottom of a pane:
//! read off the screen, counted as a refusal, and closed by the run
//! that goes before a switch, never by choosing a paid option.

use crate::plugins::claudecode::limit_panel::{NOT_UP, Panel, Panels, close_op, panel};
use crate::plugins::claudecode::refusal::Window;
use crate::plugins::pty_op::OpOutcome;
use crate::plugins::pty_op::tests::quiet_tests::keys_drive::{KeysRan, run_keys};
use marspot_proc::ProcId;

const ABOVE: &str = "\
✗ Agent \"luna round 2 executor\" failed: … You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo) …
  ⎿ You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)

> Message from @marspot: marspot: 账号 P2 拒绝了这个会话，这个窗格将在 60
秒后切换到账号 P8。切换会结束正在进行的回合、后台任务和后台子代理。对…
(ctrl+o to expand)
Background update waiting while this panel is open
──────────────────────────────────────────────────────────────────────
";

const OPTIONS: [&str; 3] =
    ["Stop and wait for limit to reset", "Wait here, then continue automatically at Dec 14 at 6am", "Switch to usage credits"];

/// The recorded screen (2026-12-09, a pane about 70 columns wide) with
/// the cursor on option `cursor`.
fn recorded(cursor: usize) -> String {
    let rows: Vec<String> = OPTIONS
        .iter()
        .enumerate()
        .map(|(i, o)| format!(" {} {}. {o}", if i + 1 == cursor { '❯' } else { ' ' }, i + 1))
        .collect();
    format!("{ABOVE}  What do you want to do?\n\n{}\n\n  Enter to confirm · Esc to cancel\n\n", rows.join("\n"))
}

/// The same panel on a 30-column pane: the long option and the hint
/// wrap onto rows of their own.
const NARROW: &str = "\
  ⎿ You've hit your weekly
  limit · resets Dec 14 at
  6am (Asia/Tokyo)
──────────────────────────────
  What do you want to do?

 ❯ 1. Stop and wait for limit
   to reset
   2. Wait here, then
   continue automatically at
   Dec 14 at 6am
   3. Switch to usage credits

  Enter to confirm · Esc to
  cancel
";

/// What claude shows with the panel closed: the conversation and its
/// input box.
const COMPOSER: &str = "  ⎿ You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)\n\n────────────\n❯ \n────────────\n  ? for shortcuts\n";

#[test]
fn the_recorded_panel_is_read_with_its_cursor_on_each_option() {
    for cursor in 1..=3u8 {
        let p = panel(&recorded(cursor as usize)).unwrap_or_else(|| panic!("cursor on {cursor}"));
        assert_eq!(p.cursor, Some(cursor));
        assert_eq!(p.stop, 1);
        assert!(p.limit.as_deref().is_some_and(|l| l.contains("weekly limit")), "{p:?}");
    }
}

/// At 80 columns the message above wraps elsewhere and the panel's
/// rows are as wide as their text; at 30 the options and hint wrap.
#[test]
fn the_panel_is_read_at_80_columns_and_wrapped_on_a_narrow_pane() {
    let wide = recorded(2).replace(
        "60\n秒后切换到账号 P8。切换会结束正在进行的回合、后台任务和后台子代理。对…",
        "60 秒后切换到账号 P8。切换会结束正在进行\n的回合、后台任务和后台子代理。对…",
    );
    assert_eq!(panel(&wide).map(|p| (p.cursor, p.stop)), Some((Some(2), 1)));
    let p = panel(NARROW).expect("the wrapped panel");
    assert_eq!((p.cursor, p.stop), (Some(1), 1));
}

/// A transcript quoting the panel has claude's input box under the
/// quote; text that only mentions the lines is not the panel either.
#[test]
fn conversation_quoting_the_panel_is_not_the_panel() {
    let quoted = format!("⏺ The pane showed:\n{}\n{COMPOSER}", recorded(1));
    assert_eq!(panel(&quoted), None);
    let no_hint = recorded(1).replace("  Enter to confirm · Esc to cancel\n", "");
    assert_eq!(panel(&no_hint), None);
    let no_stop = recorded(1).replace("Stop and wait for limit to reset", "Stop");
    assert_eq!(panel(&no_stop), None);
    assert_eq!(panel(COMPOSER), None);
}

/// No login screen: the switch rules' login hold (P4a) is not taken
/// for it, so nothing holds the switch while it is up.
#[test]
fn the_panel_does_not_hold_a_switch_as_a_login() {
    assert_eq!(marspot_adapters::login::screen_state("claude", &recorded(1)), None);
    assert_eq!(marspot_adapters::login::screen_state("claude", NARROW), None);
}

#[test]
fn the_panel_is_a_refusal_of_the_account_it_names() {
    let r = panel(&recorded(1)).unwrap().refusal(1_800_000_000);
    assert_eq!((r.at, r.model.as_str(), r.logged_out, r.window), (1_800_000_000, "", false, Window::Week));
    let five = recorded(1).replace("weekly limit", "session limit");
    assert_eq!(panel(&five).unwrap().refusal(5).window, Window::FiveHour);
    let fable = recorded(1).replace("weekly limit", "Fable limit");
    assert_eq!(panel(&fable).unwrap().refusal(5).model, "fable");
    // its limit line scrolled away: the account's week
    let bare = Panel { cursor: Some(1), stop: 1, limit: None };
    assert_eq!(bare.refusal(7).window, Window::Week);
}

/// Seen once, the refusal stands at the time it was first seen while
/// the same claude runs; a new claude in the pane starts clean, and
/// conversation text quoting the panel makes none.
#[test]
fn a_panel_seen_stays_a_refusal_of_that_claude_only() {
    let (a, b) = (ProcId { pid: 10, start_us: 1 }, ProcId { pid: 11, start_us: 2 });
    let mut seen = Panels::default();
    let (r, new) = seen.saw(3, a, Some(&recorded(1)), 100);
    assert_eq!((r.map(|r| r.at), new.is_some()), (Some(100), true));
    let (r, new) = seen.saw(3, a, Some(COMPOSER), 200);
    assert_eq!((r.map(|r| r.at), new), (Some(100), None), "closed, the account is no less out");
    assert_eq!(seen.saw(3, b, Some(COMPOSER), 300).0, None, "the claude that replaced it was not refused");
    let quoted = format!("{}\n{COMPOSER}", recorded(3));
    assert_eq!(seen.saw(4, a, Some(&quoted), 300).0, None);
    seen.retain(|sid| sid != 3);
    assert_eq!(seen.saw(3, a, None, 400).0, None);
}

/// The transcript's own refusal is the better record and wins.
#[test]
fn a_transcript_refusal_is_kept_over_the_panel() {
    let own = panel(&recorded(1)).unwrap().refusal(42);
    let mut log = Vec::new();
    let got = Panels::default().or_shown(Some(own.clone()), 9, ProcId { pid: 1, start_us: 1 }, false, &mut log);
    assert_eq!(got, Some(own));
    assert!(log.is_empty());
}

/// A claude that takes Esc as the panel's cancel: back to its input box.
fn esc_closes(k: &[u8], _: &str) -> Option<String> {
    (k == b"\x1b").then(|| COMPOSER.to_string())
}

fn entered(r: &KeysRan) -> bool {
    r.keys.iter().any(|k| k.as_slice() == b"\r")
}

#[test]
fn the_run_closes_the_panel_with_esc_wherever_its_cursor_is() {
    for cursor in 1..=3 {
        let r = run_keys(close_op(8), &recorded(cursor), esc_closes);
        assert_eq!(r.keys, vec![b"\x1b".to_vec()], "cursor on {cursor}");
        assert_eq!(r.outcome, Some(OpOutcome::Done), "cursor on {cursor}: {:?}", r.logs);
        assert_eq!(panel(&r.screen), None);
    }
}

/// A panel Esc does not close: Enter only on the stop option.
#[test]
fn enter_goes_only_to_the_stop_option() {
    let stays = |k: &[u8], screen: &str| match k {
        b"\x1b" => Some(screen.to_string()),
        b"\r" if panel(screen).is_some_and(|p| p.cursor == Some(1)) => Some(COMPOSER.to_string()),
        b"\r" => panic!("Enter on a panel whose cursor is not on its stop option"),
        _ => None,
    };
    let r = run_keys(close_op(8), &recorded(1), stays);
    assert_eq!(r.keys, vec![b"\x1b".to_vec(), b"\r".to_vec()], "{:?}", r.logs);
    assert_eq!(r.outcome, Some(OpOutcome::Done), "{:?}", r.logs);
    for cursor in [2, 3] {
        let r = run_keys(close_op(8), &recorded(cursor), stays);
        assert!(!entered(&r), "cursor on {cursor}: {:?}", r.keys);
        assert!(matches!(r.outcome, Some(OpOutcome::Failed { .. })), "cursor on {cursor}: {:?}", r.outcome);
        assert!(panel(&r.screen).is_some(), "left up for the person");
    }
    // a cursor the screen does not show is not on the stop option
    let hidden = recorded(1).replace('❯', " ");
    assert!(!entered(&run_keys(close_op(8), &hidden, stays)));
}

/// Esc that draws nothing at all: the run ends, nothing entered.
#[test]
fn a_deaf_panel_is_left_with_nothing_entered() {
    let r = run_keys(close_op(8), &recorded(2), |_, _| None);
    assert_eq!(r.keys, vec![b"\x1b".to_vec()]);
    assert!(matches!(r.outcome, Some(OpOutcome::Failed { .. })), "{:?}", r.outcome);
}

/// The panel gone before the run looks, or only quoted in the
/// conversation: no key at all, and the run ends at its first look.
#[test]
fn no_panel_on_screen_gets_no_key() {
    for screen in [COMPOSER.to_string(), format!("{}\n{COMPOSER}", recorded(3))] {
        let r = run_keys(close_op(8), &screen, |_, _| panic!("a key went in"));
        assert!(r.keys.is_empty());
        let ended = matches!(&r.outcome, Some(OpOutcome::Failed { err, .. }) if err == NOT_UP);
        assert!(ended, "{:?} {:?}", r.outcome, r.logs);
    }
}
