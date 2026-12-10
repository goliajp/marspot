use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::plugins::gemini::Scope;
use crate::plugins::usage::gemini::{Refused, feed_with, standing_in};

const NOW: i64 = 1_795_600_800;
const SID: u64 = 77;
const STARTED: i64 = NOW - 7_200;
const SEEN: i64 = NOW - 3_000;
const RESET_AFTER: &str = "│ Usage limit reached for all Pro models. Your quota will reset after 2h. │\n│ ● 1. Stop │";
const NO_RESET: &str = "│ Usage limit reached for all Pro models. │\n│ ● 1. Stop │";

fn at_unix(t: i64) -> Option<SystemTime> {
    Some(UNIX_EPOCH + Duration::from_secs(t as u64))
}

/// The shell before the restart: it sees the dialog at `SEEN` on a
/// session file last written before it, and hears it into the feed
/// as the plugin does, the reset only when gemini gave it.
fn feed_before(screen: fn(u64) -> Option<String>) -> String {
    let mut p = AllocPass { screen, ..AllocPass::default() };
    let d = p.read(SID, 1, STARTED, at_unix(SEEN - 60), SEEN).dialog.expect("the dialog");
    feed_with(vec![Refused { profile: 1, scope: d.scope, at: d.at, resets: d.stated.then_some(d.resets_at) }], SEEN)
}

fn after_restart(screen: fn(u64) -> Option<String>, feed: &str) -> AllocPass {
    let mut p = AllocPass { screen, ..AllocPass::default() };
    p.dialogs.before = standing_in(feed, NOW);
    p
}

/// A dialog still up after a shell restart is the refusal the feed
/// holds: it keeps the time it was first seen, so a "reset after" in it
/// and the day a refusal with no reset stands do not move later.
#[test]
fn gemini_dialog_still_up_after_a_restart_keeps_its_first_time() {
    let screens: [(fn(u64) -> Option<String>, Option<i64>); 2] = [(|_| Some(RESET_AFTER.into()), Some(SEEN + 7_200)), (|_| Some(NO_RESET.into()), None)];
    for (screen, reset) in screens {
        let feed = feed_before(screen);
        assert_eq!(standing_in(&feed, NOW), [Refused { profile: 1, scope: Scope::Pro, at: SEEN, resets: reset }], "{feed}");
        let mut p = after_restart(screen, &feed);
        let d = p.read(SID, 1, STARTED, at_unix(SEEN - 60), NOW).dialog.expect("still up");
        assert_eq!((d.at, d.stated.then_some(d.resets_at)), (SEEN, reset), "{feed}");
        let d = p.read(SID, 1, STARTED, at_unix(SEEN - 60), NOW + 600).dialog.unwrap();
        assert_eq!(d.at, SEEN, "and on the reads after");
        // what the plugin hears again is that refusal, not a newer one
        let again = feed_with(vec![Refused { profile: 1, scope: d.scope, at: d.at, resets: d.stated.then_some(d.resets_at) }], NOW);
        assert_eq!(standing_in(&again, NOW), standing_in(&feed, NOW));
    }
}

/// With no refusal of its own standing in the feed, a dialog is timed
/// when it is first seen, as before: none at all, another account's,
/// other models, one from before its gemini started, one the session
/// file was written after, or one whose day has passed.
#[test]
fn gemini_dialog_with_no_earlier_refusal_of_its_own_is_timed_when_seen() {
    let screen: fn(u64) -> Option<String> = |_| Some(NO_RESET.into());
    let feed = feed_before(screen);
    let cases: [(&str, String, u8, i64, i64, i64); 6] = [
        ("no feed", String::new(), 1, STARTED, SEEN - 60, NOW),
        ("another account", feed.clone(), 2, STARTED, SEEN - 60, NOW),
        ("other models", feed_with(vec![Refused { profile: 1, scope: Scope::Model("gemini-2.5-flash".into()), at: SEEN, resets: None }], SEEN), 1, STARTED, SEEN - 60, NOW),
        ("a gemini started after it", feed.clone(), 1, SEEN + 60, SEEN - 60, NOW),
        ("a turn written after it", feed.clone(), 1, STARTED, SEEN + 60, NOW),
        ("its day has passed", feed.clone(), 1, STARTED, SEEN - 60, SEEN + 86_400),
    ];
    for (why, feed, profile, started, written, now) in cases {
        let mut p = after_restart(screen, &feed);
        let d = p.read(SID, profile, started, at_unix(written), now).dialog.expect("the dialog");
        assert_eq!(d.at, now, "{why}");
    }
}

static FLAKY_READS: AtomicUsize = AtomicUsize::new(0);

/// The dialog, then a read that fails, then the dialog again.
fn dialog_failed_dialog(_: u64) -> Option<String> {
    (FLAKY_READS.fetch_add(1, Ordering::SeqCst) != 1).then(|| NO_RESET.into())
}

static GONE_READS: AtomicUsize = AtomicUsize::new(0);

/// The dialog, then a screen without it, then the dialog again.
fn dialog_none_dialog(_: u64) -> Option<String> {
    Some(if GONE_READS.fetch_add(1, Ordering::SeqCst) == 1 { "✦ done" } else { NO_RESET }.into())
}

/// A screen that could not be read is no screen without the dialog: the
/// dialog read after it keeps the time it was first seen.  A screen
/// read without it ends it, and a dialog after that is timed anew.
#[test]
fn gemini_dialog_keeps_its_time_across_a_failed_read_but_not_across_a_screen_without_it() {
    let written = at_unix(SEEN - 60);
    let mut p = AllocPass { screen: dialog_failed_dialog, ..AllocPass::default() };
    assert_eq!(p.read(SID, 1, STARTED, written, SEEN).dialog.map(|d| d.at), Some(SEEN));
    assert!(p.read(SID, 1, STARTED, written, SEEN + 60).dialog.is_none(), "the read failed");
    assert_eq!(p.read(SID, 1, STARTED, written, SEEN + 120).dialog.map(|d| d.at), Some(SEEN));

    let mut p = AllocPass { screen: dialog_none_dialog, ..AllocPass::default() };
    assert_eq!(p.read(SID, 1, STARTED, written, SEEN).dialog.map(|d| d.at), Some(SEEN));
    assert!(p.read(SID, 1, STARTED, written, SEEN + 60).dialog.is_none(), "no dialog on screen");
    assert_eq!(p.read(SID, 1, STARTED, written, SEEN + 120).dialog.map(|d| d.at), Some(SEEN + 120));
}

/// gemini writes nothing while its dialog waits: the same gemini with
/// the dialog of the same models up after its session file was written
/// again answered the first and met a second, timed when it is seen.
#[test]
fn gemini_dialog_after_a_write_is_a_refusal_of_its_own() {
    let mut p = AllocPass { screen: |_| Some(NO_RESET.into()), ..AllocPass::default() };
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), SEEN).dialog.map(|d| d.at), Some(SEEN));
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), SEEN + 60).dialog.map(|d| d.at), Some(SEEN), "no write: the same dialog");
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN + 300), SEEN + 600).dialog.map(|d| d.at), Some(SEEN + 600), "written since: another refusal");
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN + 300), SEEN + 900).dialog.map(|d| d.at), Some(SEEN + 600));
}

/// A session file bound only after the dialog was first seen is not a
/// write after it when its last write came before: the dialog keeps
/// its time; a file written after the dialog makes it another refusal.
#[test]
fn gemini_dialog_keeps_its_time_when_its_session_file_is_found_later() {
    let mut p = AllocPass { screen: |_| Some(NO_RESET.into()), ..AllocPass::default() };
    assert_eq!(p.read(SID, 1, STARTED, None, SEEN).dialog.map(|d| d.at), Some(SEEN));
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), SEEN + 20).dialog.map(|d| d.at), Some(SEEN), "bound later, written before");
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), SEEN + 40).dialog.map(|d| d.at), Some(SEEN));
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN + 30), SEEN + 60).dialog.map(|d| d.at), Some(SEEN + 60), "written since");

    let mut p = AllocPass { screen: |_| Some(NO_RESET.into()), ..AllocPass::default() };
    assert_eq!(p.read(SID, 1, STARTED, None, SEEN).dialog.map(|d| d.at), Some(SEEN));
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN + 10), SEEN + 20).dialog.map(|d| d.at), Some(SEEN + 20), "bound later, written after");
}

/// After a restart, a dialog first read before its session file is
/// bound still takes the refusal the feed holds once the file is found.
#[test]
fn gemini_dialog_after_a_restart_takes_the_feeds_time_once_its_file_is_bound() {
    let feed = feed_before(|_| Some(NO_RESET.into()));
    let mut p = after_restart(|_| Some(NO_RESET.into()), &feed);
    assert_eq!(p.read(SID, 1, STARTED, None, NOW).dialog.map(|d| d.at), Some(NOW), "nothing to match yet");
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), NOW + 20).dialog.map(|d| d.at), Some(SEEN));
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), NOW + 40).dialog.map(|d| d.at), Some(SEEN));
}

/// A refusal in the feed whose stated reset has passed by the time its
/// dialog is read again no longer stands: the dialog then is another
/// refusal, timed when it is seen.
#[test]
fn gemini_dialog_after_a_restart_is_not_the_refusal_whose_reset_has_passed() {
    let screen: fn(u64) -> Option<String> = |_| Some(RESET_AFTER.into());
    let feed = feed_before(screen);
    let mut p = after_restart(screen, &feed);
    assert_eq!(p.dialogs.before.len(), 1, "it stood when the shell started");
    let after_reset = SEEN + 7_200;
    let d = p.read(SID, 1, STARTED, at_unix(SEEN - 60), after_reset).dialog.unwrap();
    assert_eq!((d.at, d.resets_at), (after_reset, after_reset + 7_200));
}

/// The feed keeps the latest refusal of an account and models, so after
/// another pane on the same account was refused later, this pane's own
/// refusal is gone from it.  The dialog takes the earliest refusal that
/// stands after its gemini started and its session file was last
/// written: that later one, still earlier than now.
#[test]
fn gemini_dialog_after_a_restart_takes_the_earliest_standing_refusal_after_its_last_write() {
    let screen: fn(u64) -> Option<String> = |_| Some(NO_RESET.into());
    let later = SEEN + 1_000;
    let newer = feed_with(vec![Refused { profile: 1, scope: Scope::Pro, at: later, resets: None }], later);
    let mut p = after_restart(screen, &newer);
    assert_eq!(p.read(SID, 1, STARTED, at_unix(SEEN - 60), NOW).dialog.unwrap().at, later);

    let refused = |at| Refused { profile: 1, scope: Scope::Pro, at, resets: None };
    let cases = [
        ("both stand: the earlier", vec![refused(later), refused(SEEN)], SEEN - 60, SEEN),
        ("the earlier is before the last write", vec![refused(later), refused(SEEN)], SEEN + 60, later),
        ("the earlier is before its gemini started", vec![refused(later), refused(STARTED - 60)], SEEN - 60, later),
    ];
    for (why, before, written, at) in cases {
        let mut p = AllocPass { screen, ..AllocPass::default() };
        p.dialogs.before = before;
        assert_eq!(p.read(SID, 1, STARTED, at_unix(written), NOW).dialog.unwrap().at, at, "{why}");
    }
}
