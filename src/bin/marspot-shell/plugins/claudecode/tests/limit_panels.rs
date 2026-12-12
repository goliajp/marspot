//! The usage-limit panel claude 2.1.339 opens at the bottom of a pane:
//! read off the screen, counted as a refusal, and closed by the run
//! that goes before a switch, never by choosing a paid option.

use super::support::{FakeHost, TestHome};
use crate::plugins::claudecode::limit_panel::{Looked, Panel, Panels, Verdict, close_first, close_op_reading, panel};
use crate::plugins::claudecode::limit_reset::local_zone;
use std::sync::{Arc, Mutex};
use crate::plugins::claudecode::refusal::{Window, last_quota_refusal};
use crate::plugins::pty_op::OpOutcome;
use crate::plugins::pty_op::tests::quiet_tests::keys_drive::{KeysRan, run_keys};
use marspot_agent::state::Activity;
use marspot_proc::ProcId;

/// 2026-12-12 05:00 UTC: the recorded panel's reset (Dec 14) is ahead.
const NOW: i64 = 1_797_051_600;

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
pub(super) fn recorded(cursor: usize) -> String {
    with_above(ABOVE, cursor)
}

pub(super) fn with_above(above: &str, cursor: usize) -> String {
    let rows: Vec<String> = OPTIONS
        .iter()
        .enumerate()
        .map(|(i, o)| format!(" {} {}. {o}", if i + 1 == cursor { '❯' } else { ' ' }, i + 1))
        .collect();
    format!("{above}  What do you want to do?\n\n{}\n\n  Enter to confirm · Esc to cancel\n\n", rows.join("\n"))
}

/// The same panel on a 30-column pane: the limit line, the long option
/// and the hint wrap onto rows of their own.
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
        assert_eq!(p.limit.as_deref(), Some("You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)"));
        assert_eq!(p.reset.as_deref(), Some("Dec 14 at 6am"));
    }
}

/// At 80 columns the message above wraps elsewhere and the panel's
/// rows are as wide as their text; at 30 the options, the hint and the
/// limit line wrap, and are read joined.
#[test]
fn the_panel_is_read_at_80_columns_and_wrapped_on_a_narrow_pane() {
    let wide = recorded(2).replace(
        "60\n秒后切换到账号 P8。切换会结束正在进行的回合、后台任务和后台子代理。对…",
        "60 秒后切换到账号 P8。切换会结束正在进行\n的回合、后台任务和后台子代理。对…",
    );
    assert_eq!(panel(&wide).map(|p| (p.cursor, p.stop)), Some((Some(2), 1)));
    let p = panel(NARROW).expect("the wrapped panel");
    assert_eq!((p.cursor, p.stop), (Some(1), 1));
    assert_eq!(p.limit.as_deref(), Some("You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)"));
    assert_eq!(p.reset.as_deref(), Some("Dec 14 at 6am"));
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

/// A cursor on two rows (a stale frame drawn over a new one) or options
/// not numbered 1, 2, 3 in order: the cursor is unknown, so no Enter.
#[test]
fn a_cursor_is_read_only_from_one_row_of_options_in_order() {
    let two = recorded(1).replace("   3. Switch", " ❯ 3. Switch");
    assert_eq!(panel(&two).map(|p| p.cursor), Some(None));
    let gap = recorded(1).replace("   2. Wait here", "   4. Wait here");
    assert_eq!(panel(&gap).map(|p| p.cursor), Some(None));
    let stays = |k: &[u8], screen: &str| (k == b"\x1b").then(|| screen.to_string());
    assert!(!entered(&run_close(&two, stays)), "two cursors: no Enter");
}

#[test]
fn the_panel_is_a_refusal_of_the_account_it_names() {
    let r = panel(&recorded(1)).unwrap().refusal(NOW, Some("opus-5-5")).unwrap();
    assert_eq!((r.at, r.model.as_str(), r.logged_out, r.window), (NOW, "", false, Window::Week));
    let five = recorded(1).replace("weekly limit", "session limit");
    assert_eq!(panel(&five).unwrap().refusal(NOW, None).unwrap().window, Window::FiveHour);
    let fable = recorded(1).replace("weekly limit", "Fable limit");
    assert_eq!(panel(&fable).unwrap().refusal(NOW, None).unwrap().model, "fable");
}

/// On a narrow pane the model or the window wraps onto the next row:
/// read joined, a Fable cap is still Fable's and a session limit still
/// the five-hour window, not the account's week.
#[test]
fn a_wrapped_limit_line_keeps_its_model_and_window() {
    let fable = NARROW.replace("hit your weekly\n  limit", "hit your Fable\n  limit");
    let r = panel(&fable).unwrap().refusal(NOW, Some("opus-5-5")).unwrap();
    assert_eq!((r.model.as_str(), r.window), ("fable", Window::Week));
    let five = NARROW.replace("hit your weekly\n  limit", "hit your session\n  limit");
    let r = panel(&five).unwrap().refusal(NOW, None).unwrap();
    assert_eq!((r.model.as_str(), r.window), ("", Window::FiveHour));
}

/// Only claude's own result line `⎿`, the nearest above the panel,
/// counts: a background agent's failure and an older result do not.
/// Unread, the panel refuses only the pane's own model, and with that
/// unknown, nothing.
#[test]
fn a_limit_line_not_read_refuses_only_the_panes_model() {
    let agent_only = "✗ Agent \"x\" failed: … You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo) …\n\n";
    let older = "  ⎿ You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)\n\n⏺ Bash(ls)\n  ⎿ done\n\n";
    for above in [agent_only, older, ""] {
        let p = panel(&with_above(above, 1)).unwrap();
        assert_eq!(p.limit, None, "{above:?}");
        let r = p.refusal(NOW, Some("opus-5-5")).unwrap();
        assert_eq!((r.model.as_str(), r.window), ("opus-5-5", Window::Week), "{above:?}");
        assert!(!r.applies_to(Some("fable-5-2")), "other models of the account stay open");
        assert_eq!(p.refusal(NOW, None), None, "no model known: no refusal");
    }
    let bare = Panel { cursor: Some(1), stop: 1, limit: None, reset: None, zone: None };
    assert_eq!(bare.refusal(7, None), None);
}

/// An hour in local time, as claude words it: `6am`, `6:30pm`.
fn worded(at: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (mon, day, h, m) = marspot::cc_usage::local_mdhm(at);
    let half = if h < 12 { "am" } else { "pm" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    let clock = if m == 0 { format!("{h12}{half}") } else { format!("{h12}:{m:02}{half}") };
    format!("{} {day} at {clock}", MONTHS[mon as usize - 1])
}

/// A panel still up after its reset, read again after a restart, is no
/// refusal; one whose reset is ahead is.  The wait option names the
/// reset when the limit line is gone.
#[test]
fn a_panel_past_its_reset_is_no_refusal() {
    let at = NOW - NOW % 60;
    for (reset, refused) in [(at - 3_600, false), (at + 3_600, true), (at + 6 * 86_400, true)] {
        let screen = here(&recorded(1)).replace("Dec 14 at 6am", &worded(reset));
        let p = panel(&screen).unwrap();
        assert_eq!(p.refusal(at, None).is_some(), refused, "{:?}", p.reset);
        let no_line = with_above("", 1).replace("Dec 14 at 6am", &worded(reset));
        let p = panel(&no_line).unwrap();
        assert_eq!(p.refusal(at, Some("opus-5-5")).is_some(), refused, "{:?}", p.reset);
    }
}

pub(super) fn claude(pid: i32) -> ProcId {
    ProcId { pid, start_us: pid as u64 }
}

/// A look at a frame with sequence `seq` showing `screen`, which must
/// not happen when the pane was last read at `seq` already.
pub(super) fn frame(seq: u64, screen: &str) -> impl FnOnce(Option<u64>) -> Looked + '_ {
    move |seen| (seen != Some(seq)).then(|| (seq, Some(screen.to_string())))
}

/// Seen once, the refusal stands at the time it was first seen while
/// the same claude runs; a new claude in the pane starts clean, and
/// conversation text quoting the panel makes none.
#[test]
fn a_panel_seen_stays_a_refusal_of_that_claude_only() {
    let (a, b) = (claude(10), claude(11));
    let mut seen = Panels::default();
    let log = &mut Vec::new();
    let r = seen.shown(3, a, true, None, NOW, || None, frame(1, &recorded(1)), log);
    assert_eq!(r.map(|r| r.at), Some(NOW));
    assert_eq!(log.iter().filter(|l| l.1 == "limit_panel.seen").count(), 1);
    let r = seen.shown(3, a, true, None, NOW + 100, || None, |_| panic!("a seen panel is not read again"), log);
    assert_eq!(r.map(|r| r.at), Some(NOW), "closed, the account is no less out");
    assert_eq!(seen.shown(3, b, true, None, NOW, || None, frame(2, COMPOSER), log), None, "the claude that replaced it was not refused");
    let quoted = format!("{}\n{COMPOSER}", recorded(3));
    assert_eq!(seen.shown(4, a, true, None, NOW, || None, frame(1, &quoted), log), None);
    seen.retain(|sid| sid != 3, log);
    assert_eq!(seen.shown(3, a, true, None, NOW, || None, |_| None, log), None);
}

/// A frame read once is not read again until it changes; the pane
/// leaving forgets it.
#[test]
fn an_unchanged_frame_is_read_once() {
    let mut seen = Panels::default();
    let log = &mut Vec::new();
    let reads = std::cell::Cell::new(0);
    let mut look = |seq: u64, screen: &str| {
        let screen = screen.to_string();
        seen.shown(5, claude(1), true, None, NOW, || None, |last| (last != Some(seq)).then(|| { reads.set(reads.get() + 1); (seq, Some(screen)) }), log)
    };
    for _ in 0..3 {
        assert_eq!(look(7, COMPOSER), None);
    }
    assert_eq!(reads.get(), 1);
    // a panel past its reset is no refusal, and not read again either
    let stale = here(&recorded(1)).replace("Dec 14 at 6am", &worded(NOW - 600));
    for _ in 0..3 {
        assert_eq!(look(8, &stale), None);
    }
    assert_eq!(reads.get(), 2);
    assert!(look(9, &recorded(1)).is_some());
    assert_eq!(reads.get(), 3);
}

/// The transcript's own refusal is the better record and wins.
#[test]
fn a_transcript_refusal_is_kept_over_the_panel() {
    let own = panel(&recorded(1)).unwrap().refusal(NOW, None).unwrap();
    let mut log = Vec::new();
    let got = Panels::default().or_shown(Some(own.clone()), 9, claude(1), None, None, None, &mut log);
    assert_eq!(got, Some(own));
    assert!(log.is_empty());
}

/// What claude 2.1.339 wrote when the panel came up (2026-12-08, a
/// pane of luna's, trimmed): the queued notice as a user record, then
/// the refusal as an assistant record of its own.
const TAIL_2_1_339: &str = concat!(
    r#"{"isSidechain":false,"type":"user","message":{"role":"user","content":"<task-notification>…</task-notification>"},"timestamp":"2026-12-08T21:39:45.900Z"}"#,
    "\n",
    r#"{"isSidechain":false,"type":"assistant","timestamp":"2026-12-08T21:39:46.150Z","message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)"}]},"apiError":"usage_limit_reached","error":"rate_limit","isApiErrorMessage":true,"apiErrorStatus":429,"version":"2.1.339"}"#,
    "\n",
    r#"{"type":"queue-operation","operation":"enqueue","timestamp":"2026-12-08T21:39:46.839Z","content":"<task-notification>…"}"#,
    "\n",
);

/// With the panel up the transcript ends on claude's refusal: the pane
/// is not working, so the panel is read whenever that record has left
/// the window; and while it is in the window it is the refusal.  A pane
/// still working is not read.
#[test]
fn a_panel_up_is_read_on_a_pane_not_working() {
    let activity = marspot_adapters::claude::activity::activity_of(Some(TAIL_2_1_339), false);
    assert_eq!(activity, Activity::AwaitingUser);
    let own = last_quota_refusal(TAIL_2_1_339).expect("2.1.339 records the refusal");
    assert_eq!((own.at, own.window), (1_796_765_986, Window::Week));
    let mut seen = Panels::default();
    let log = &mut Vec::new();
    assert_eq!(seen.shown(6, claude(1), false, None, NOW, || None, |_| panic!("a working pane is read"), log), None);
    assert!(seen.shown(6, claude(1), true, None, NOW, || None, frame(1, &recorded(1)), log).is_some());
}

/// A claude that takes Esc as the panel's cancel: back to its input box.
pub(super) fn esc_closes(k: &[u8], _: &str) -> Option<String> {
    (k == b"\x1b").then(|| COMPOSER.to_string())
}

fn entered(r: &KeysRan) -> bool {
    r.keys.iter().any(|k| k.as_slice() == b"\r")
}

#[test]
fn the_run_closes_the_panel_with_esc_wherever_its_cursor_is() {
    for cursor in 1..=3 {
        let r = run_close(&recorded(cursor), esc_closes);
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
    let r = run_close(&recorded(1), stays);
    assert_eq!(r.keys, vec![b"\x1b".to_vec(), b"\r".to_vec()], "{:?}", r.logs);
    assert_eq!(r.outcome, Some(OpOutcome::Done), "{:?}", r.logs);
    for cursor in [2, 3] {
        let r = run_close(&recorded(cursor), stays);
        assert!(!entered(&r), "cursor on {cursor}: {:?}", r.keys);
        assert!(matches!(r.outcome, Some(OpOutcome::Failed { .. })), "cursor on {cursor}: {:?}", r.outcome);
        assert!(panel(&r.screen).is_some(), "left up for the person");
    }
    // a cursor the screen does not show is not on the stop option
    let hidden = recorded(1).replace('❯', " ");
    assert!(!entered(&run_close(&hidden, stays)));
}

/// Esc that draws nothing at all: the run ends, nothing entered.
#[test]
fn a_deaf_panel_is_left_with_nothing_entered() {
    let r = run_close(&recorded(2), |_, _| None);
    assert_eq!(r.keys, vec![b"\x1b".to_vec()]);
    assert!(matches!(r.outcome, Some(OpOutcome::Failed { .. })), "{:?}", r.outcome);
}

/// The panel gone before the run looks, or only quoted in the
/// conversation: no key at all, and the run ends done, with no failure
/// card over the pane.
#[test]
fn no_panel_on_screen_gets_no_key() {
    for screen in [COMPOSER.to_string(), format!("{}\n{COMPOSER}", recorded(3))] {
        let r = run_close(&screen, |_, _| panic!("a key went in"));
        assert!(r.keys.is_empty());
        assert_eq!(r.outcome, Some(OpOutcome::Done), "{:?}", r.logs);
    }
}

/// A pane with no session entry to read before a switch gets no
/// closing run: that run reads the screen through the same entry.
#[test]
fn a_switch_on_a_pane_with_no_session_entry_queues_no_close() {
    let home = TestHome::new("limit-panel-unread");
    let host = FakeHost::new(home.join("state"));
    close_first(&host, 987_654_321, 8);
    assert!(host.submitted.lock().unwrap().is_empty());
    assert!(host.logged.lock().unwrap().iter().any(|(e, _)| e == "limit_panel.unread"));
}

/// `screen` with its reset worded in this machine's zone, as claude on
/// this machine words it.
fn here(screen: &str) -> String {
    match local_zone() {
        Some(z) => screen.replace("(Asia/Tokyo)", &format!("({z})")),
        None => screen.replace(" (Asia/Tokyo)", ""),
    }
}

/// The close run on a pane showing `screen`, its live frame the same
/// screen as the program redraws it.
pub(super) fn run_close(screen: &str, answer: impl FnMut(&[u8], &str) -> Option<String>) -> KeysRan {
    let live = Arc::new(Mutex::new(screen.to_string()));
    let read = live.clone();
    run_live(screen, move || Ok(Some(read.lock().unwrap().clone())), mirrored(live, answer))
}

/// `answer`, its redraws also put in `live`.
fn mirrored(live: Arc<Mutex<String>>, mut answer: impl FnMut(&[u8], &str) -> Option<String>) -> impl FnMut(&[u8], &str) -> Option<String> {
    move |k, s| {
        let next = answer(k, s);
        if let Some(n) = &next {
            *live.lock().unwrap() = n.clone();
        }
        next
    }
}

fn run_live(
    screen: &str,
    live: impl Fn() -> std::io::Result<Option<String>> + Send + Sync + 'static,
    answer: impl FnMut(&[u8], &str) -> Option<String>,
) -> KeysRan {
    run_keys(close_op_reading(8, live), screen, answer)
}

/// A limit line read that words no account limit ("fast limit", which
/// the transcript scan does not count either) is no refusal: the pane's
/// model is not refused for a week in its place.
#[test]
fn a_limit_line_that_is_no_account_limit_refuses_nothing() {
    let fast = recorded(1).replace("weekly limit", "fast limit");
    let p = panel(&fast).unwrap();
    assert!(p.limit.as_deref().is_some_and(|l| l.contains("fast limit")));
    assert_eq!(p.verdict(NOW, Some("Asia/Tokyo")), Verdict::None);
    assert_eq!(p.refusal(NOW, Some("opus-5-5")), None);
}

/// The limit line `recorded` shows, as a session limit resetting at the
/// hour `at` is in, worded without a day.
fn hour_only(at: i64) -> String {
    let worded = worded(at);
    let clock = worded.rsplit(" at ").next().unwrap();
    recorded(1).replace("weekly limit · resets Dec 14 at 6am (Asia/Tokyo)", &format!("session limit · resets {clock}"))
}

/// An hour-only reset 1 to 18 hours past: the next time of that hour is
/// further ahead than a five-hour window reaches, so the panel is an
/// old one, not a fresh refusal.
#[test]
fn an_hour_only_reset_long_past_is_no_refusal() {
    let at = NOW - NOW % 3_600;
    for past in [13 * 3_600, 17 * 3_600, 3_600] {
        let p = panel(&hour_only(at - past)).unwrap();
        assert!(p.reset.as_deref().is_some_and(|r| !r.contains(' ')), "{:?}", p.reset);
        assert_eq!(p.refusal(at, None), None, "{past} s past");
    }
    let p = panel(&hour_only(at + 2 * 3_600)).unwrap();
    assert_eq!(p.refusal(at, None).map(|r| r.window), Some(Window::FiveHour));
}

/// A reset worded in another zone than this machine's is not read as
/// local time: the panel counts as a refusal however its time compares.
#[test]
fn a_reset_in_another_zone_is_not_judged_past() {
    let at = NOW - NOW % 60;
    let screen = recorded(1).replace("Dec 14 at 6am", &worded(at - 3_600));
    let p = panel(&screen).unwrap();
    assert_eq!(p.zone.as_deref(), Some("Asia/Tokyo"));
    assert!(p.refusal_in(at, None, Some("Europe/Paris")).is_some());
    assert!(p.refusal_in(at, None, None).is_some(), "a zone not known here");
    assert_eq!(p.refusal_in(at, None, Some("Asia/Tokyo")), None);
}

/// Without a limit line, a reset the wait option puts within six hours
/// is the five-hour window's; further, the week's.
#[test]
fn a_panel_without_a_limit_line_takes_its_window_from_the_wait_option() {
    let at = NOW - NOW % 60;
    for (ahead, window) in [(2 * 3_600, Window::FiveHour), (6 * 3_600, Window::FiveHour), (3 * 86_400, Window::Week)] {
        let screen = with_above("", 1).replace("Dec 14 at 6am", &worded(at + ahead));
        let r = panel(&screen).unwrap().refusal(at, Some("opus-5-5")).unwrap();
        assert_eq!((r.model.as_str(), r.window), ("opus-5-5", window), "{ahead} s ahead");
    }
}

/// A panel with no limit line on a pane whose model is not known yet is
/// read again on the next scan, its frame unchanged, and refuses the
/// model once it is known; the wait is logged once.
#[test]
fn a_panel_waiting_for_the_model_is_read_again() {
    let mut seen = Panels::default();
    let log = &mut Vec::new();
    let screen = with_above("", 1);
    for _ in 0..3 {
        assert_eq!(seen.shown(5, claude(1), true, None, NOW, || None, frame(4, &screen), log), None);
    }
    assert_eq!(log.iter().filter(|l| l.1 == "limit_panel.model_unknown").count(), 1);
    let r = seen.shown(5, claude(1), true, Some("opus-5-5"), NOW, || None, frame(4, &screen), log);
    assert_eq!(r.map(|r| r.model), Some("opus-5-5".to_string()));
}

/// Enter goes in only when the live frame shows the panel too with the
/// cursor on the stop option: a replayed screen that drops the input box
/// can show a panel claude has already closed.
#[test]
fn enter_waits_for_the_live_frame_to_agree() {
    let stays = |k: &[u8], screen: &str| (k == b"\x1b").then(|| screen.to_string());
    let unreadable = run_live(&recorded(1), || Ok(None), stays);
    assert!(!entered(&unreadable), "{:?}", unreadable.logs);
    assert!(matches!(unreadable.outcome, Some(OpOutcome::Failed { .. })), "{:?}", unreadable.outcome);
    let failed = run_live(&recorded(1), || Err(std::io::Error::other("no entry")), stays);
    assert!(!entered(&failed));
    assert!(matches!(failed.outcome, Some(OpOutcome::Failed { .. })), "{:?}", failed.outcome);
    let elsewhere = run_live(&recorded(1), || Ok(Some(recorded(3))), stays);
    assert!(!entered(&elsewhere));
    assert!(matches!(elsewhere.outcome, Some(OpOutcome::Failed { .. })), "{:?}", elsewhere.outcome);
    let closed = run_live(&recorded(1), || Ok(Some(COMPOSER.to_string())), stays);
    assert!(!entered(&closed));
    assert_eq!(closed.outcome, Some(OpOutcome::Done), "{:?}", closed.logs);
}
