//! A usage-limit panel whose reset names only a clock time ("resets
//! 3pm") is judged against the time a look first found it up, not the
//! time of the look: a panel left up a day past its reset is not taken
//! for the next day's limit.

use super::limit_panels::{claude, frame, recorded, with_above};
use crate::plugins::LogLevel;
use crate::plugins::claudecode::limit_panel::Panels;
use crate::plugins::claudecode::limit_panel::first::{FirstSeen, PANELS_FILE, Row, decode};
use crate::plugins::claudecode::limit_reset::{Reset, local, reset_at, reset_seen};
use crate::plugins::claudecode::refusal::Window;

const H: i64 = 3_600;

#[path = "limit_panel_turns.rs"]
mod turns;

#[path = "limit_panel_credits.rs"]
mod credits;

/// claude's input box, the panel closed.
const COMPOSER: &str = "────────────\n❯ \n────────────\n  ? for shortcuts\n";

/// The recorded panel as a session limit resetting at `clock`, worded
/// without a day in its limit line and its wait option.
fn session_panel(clock: &str) -> String {
    recorded(1)
        .replace("weekly limit · resets Dec 14 at 6am (Asia/Tokyo)", &format!("session limit · resets {clock}"))
        .replace("Dec 14 at 6am", clock)
}

/// The recorded panel with no limit line above it: only the wait option
/// words the reset.
fn bare_panel(clock: &str) -> String {
    with_above("", 1).replace("Dec 14 at 6am", clock)
}

fn log() -> Vec<(LogLevel, &'static str, String)> {
    Vec::new()
}

#[test]
fn an_hour_only_panel_seen_fresh_counts() {
    let two = local(2026, 11, 9, 14, 0);
    let log = &mut log();
    let r = Panels::default().shown(3, claude(1), true, None, two, || None, frame(1, &session_panel("3pm")), log);
    assert_eq!(r.map(|r| (r.at, r.window)), Some((two, Window::FiveHour)));
    let r = Panels::default().shown(3, claude(1), true, Some("opus-5-5"), two, || None, frame(1, &bare_panel("3pm")), log);
    assert_eq!(r.map(|r| (r.model, r.window)), Some(("opus-5-5".to_string(), Window::FiveHour)));
}

/// First found an hour after its 3pm reset, the panel is no refusal;
/// read again 19 hours on, its frame redrawn, it is still the 3pm that
/// passed, though the next 3pm is then only 4 hours ahead.  Without a
/// limit line, a panel first found at 2pm while the pane's model is
/// unknown is no refusal either once the model is known 20 hours on.
#[test]
fn the_same_hour_only_panel_20_hours_later_is_no_refusal() {
    let log = &mut log();
    let four = local(2026, 11, 9, 16, 0);
    let screen = session_panel("3pm");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(3, claude(1), true, None, four, || None, frame(1, &screen), log), None);
    assert_eq!(panels.shown(3, claude(1), true, None, four + 19 * H, || None, frame(2, &screen), log), None, "11am the next day");
    let two = local(2026, 11, 9, 14, 0);
    let bare = bare_panel("3pm");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(4, claude(1), true, None, two, || None, frame(1, &bare), log), None, "model unknown");
    let r = panels.shown(4, claude(1), true, Some("opus-5-5"), two + 20 * H, || None, frame(1, &bare), log);
    assert_eq!(r, None, "10am the next day");
}

/// A panel closed and drawn again is a new limit: its reset is read
/// from the look that finds it again.  So is the panel of another claude
/// in the pane.
#[test]
fn a_panel_drawn_again_is_read_afresh() {
    let log = &mut log();
    let four = local(2026, 11, 9, 16, 0);
    let screen = session_panel("3pm");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(3, claude(1), true, None, four, || None, frame(1, &screen), log), None);
    assert_eq!(panels.shown(3, claude(1), true, None, four + H, || None, frame(2, COMPOSER), log), None);
    let r = panels.shown(3, claude(1), true, None, four + 19 * H, || None, frame(3, &screen), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour));
    let mut panels = Panels::default();
    assert_eq!(panels.shown(3, claude(1), true, None, four, || None, frame(1, &screen), log), None);
    assert!(panels.shown(3, claude(2), true, None, four + 19 * H, || None, frame(2, &screen), log).is_some());
}

/// A "1am" reset across midnight: found at 11pm it is a refusal, also
/// when the model becomes known at half past midnight; first found at
/// 11pm and judged 20 hours on (7pm, the next 1am 6 hours ahead) it is
/// not.  Found at 2am it is past, and read again at 10pm still is.
#[test]
fn an_hour_only_reset_across_midnight() {
    let log = &mut log();
    let eleven = local(2026, 11, 9, 23, 0);
    let screen = session_panel("1am");
    let r = Panels::default().shown(3, claude(1), true, None, eleven, || None, frame(1, &screen), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour));
    let bare = bare_panel("1am");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(4, claude(1), true, None, eleven, || None, frame(1, &bare), log), None);
    let r = panels.shown(4, claude(1), true, Some("opus-5-5"), eleven + 90 * 60, || None, frame(1, &bare), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour), "half past midnight");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(4, claude(1), true, None, eleven, || None, frame(1, &bare), log), None);
    assert_eq!(panels.shown(4, claude(1), true, Some("opus-5-5"), eleven + 20 * H, || None, frame(1, &bare), log), None, "7pm");
    let two = local(2026, 11, 10, 2, 0);
    let mut panels = Panels::default();
    assert_eq!(panels.shown(5, claude(1), true, None, two, || None, frame(1, &screen), log), None);
    assert_eq!(panels.shown(5, claude(1), true, None, two + 20 * H, || None, frame(2, &screen), log), None, "10pm");
}

/// A claude that went back to work closed its panel: the same hour-only
/// panel drawn the next day, its frame never read in between, is first
/// seen then, not when the old one was.
#[test]
fn a_panel_drawn_after_the_claude_worked_is_first_seen_afresh() {
    let log = &mut log();
    let four = local(2026, 11, 9, 16, 0);
    let screen = session_panel("3pm");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(3, claude(1), true, None, four, || None, frame(1, &screen), log), None);
    panels.working(3);
    let next_two = four + 22 * H;
    let r = panels.shown(3, claude(1), true, None, next_two, || None, frame(2, &screen), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour), "2pm the next day, an hour before its reset");
    let mut panels = Panels::default();
    assert_eq!(panels.shown(3, claude(1), true, None, four, || None, frame(1, &screen), log), None);
    assert_eq!(panels.shown(3, claude(1), true, None, next_two, || None, frame(2, &screen), log), None, "no work in between: still the old panel");
}

/// A dated reset is read at the look whenever the panel was first seen;
/// an hour-only one at the time it was first seen.
#[test]
fn reset_seen_moves_only_an_hour_only_reset() {
    let dec14 = local(2026, 11, 14, 6, 0);
    for now in [dec14 - 3 * 86_400, dec14 + 60, dec14 - 9 * 86_400] {
        assert_eq!(reset_seen("Dec 14 at 6am", now - 20 * H, now), reset_at("Dec 14 at 6am", now));
    }
    let three = local(2026, 11, 9, 15, 0);
    assert_eq!(reset_seen("3pm", three - H, three - H / 2), Some(Reset::At(three)));
    assert_eq!(reset_seen("3pm", three - H, three), Some(Reset::Past), "at the reset it has passed");
    assert_eq!(reset_seen("3pm", three - H, three + 20 * H), Some(Reset::Past));
    assert_eq!(reset_at("3pm", three + 20 * H), Some(Reset::At(three + 86_400)), "read at the look alone: the next day's");
}

/// Panels keeping their first sightings in `file`, read back as a new
/// shell would.
fn kept(file: &std::path::Path) -> Panels {
    let mut panels = Panels::at(FirstSeen::at(file.to_path_buf()));
    panels.first.load();
    panels
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("marspot-limit-first-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A panel first found an hour past its 3pm reset, then the shell
/// restarts (a silent update): read again 19 hours on by the new shell,
/// it is still the 3pm that passed.  The pane closed, its row goes.
#[test]
fn a_restart_keeps_when_the_panel_was_first_seen() {
    let dir = scratch("restart");
    let file = dir.join(PANELS_FILE);
    let log = &mut log();
    let four = local(2026, 11, 9, 16, 0);
    let screen = session_panel("3pm");
    let mut panels = kept(&file);
    assert_eq!(panels.shown(3, claude(1), true, None, four, || None, frame(1, &screen), log), None);
    panels.retain(|_| true, log);
    assert!(log.iter().all(|(level, ..)| !matches!(level, LogLevel::Warn)), "{log:?}");
    let mut after = kept(&file);
    assert_eq!(after.shown(3, claude(1), true, None, four + 19 * H, || None, frame(7, &screen), log), None, "11am the next day, after a restart");
    after.retain(|sid| sid != 3, log);
    let r = kept(&file).shown(3, claude(1), true, None, four + 19 * H, || None, frame(7, &screen), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour), "the pane's row went with it");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file of another shape, or none, starts empty: the panel is read
/// from the look, as before there was a file.
#[test]
fn a_file_not_written_by_this_starts_empty() {
    let dir = scratch("corrupt");
    let file = dir.join(PANELS_FILE);
    let two = local(2026, 11, 9, 14, 0);
    let screen = session_panel("3pm");
    let row = |sid: u64| format!("{sid}\t1\t1\t{}\t3pm\n", two - 20 * H);
    let many: String = (0..600).map(row).collect();
    for text in [String::new(), row(3), format!("limit_panels\t0\n{}", row(3)), format!("limit_panels\t1\n{}3\tx\n", row(3)), format!("limit_panels\t1\n{many}")] {
        std::fs::write(&file, text).unwrap();
        let r = kept(&file).shown(3, claude(1), true, None, two, || None, frame(1, &screen), &mut log());
        assert_eq!(r.map(|r| r.window), Some(Window::FiveHour));
    }
    assert!(decode(&format!("limit_panels\t1\n{many}")).is_none(), "more rows than panes");
    std::fs::write(&file, format!("limit_panels\t1\n{}", row(3))).unwrap();
    assert_eq!(kept(&file).shown(3, claude(1), true, None, two, || None, frame(1, &screen), &mut log()), None, "the row read back");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A panel naming no reset time keeps its row across a restart: the
/// empty reset is written and read back as the same key.
#[test]
fn a_panel_with_no_reset_time_is_read_back() {
    let dir = scratch("empty-reset");
    let file = dir.join(PANELS_FILE);
    let mut first = FirstSeen::at(file.clone());
    first.first(3, (claude(1), Some(String::new())), 100, None);
    first.retain(|_| true, &mut log());
    let rows = decode(&std::fs::read_to_string(&file).unwrap()).expect("the file it wrote");
    assert_eq!(rows.get(&3), Some(&Row { key: (claude(1), Some(String::new())), first: 100, turn: None }));
    std::fs::remove_dir_all(&dir).unwrap();
}
