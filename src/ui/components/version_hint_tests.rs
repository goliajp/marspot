use super::*;
use crate::ui::components::toolbar_view::version_label;

const OLD: &str = "0.23.0 (core 0.12.900)";

/// The handover is one per process; each test starts from none.
fn fresh() {
    *handover() = None;
}

#[test]
fn a_handover_from_another_version_shows_old_then_new() {
    fresh();
    let t0 = Instant::now();
    assert!(hand_over(OLD, t0));
    let text = with_text(str::to_string).expect("the hint's text");
    assert_eq!(text, format!("{OLD} -> {}", version_label()));
    let mut w = WindowHint::default();
    let (level, cells) = w.at(t0).expect("the first toolbar after the handover shows the hint");
    assert_eq!((level, cells), (0, text.chars().count()), "it starts at full brightness");
}

#[test]
fn nothing_handed_over_shows_nothing() {
    fresh();
    let mut w = WindowHint::default();
    assert_eq!(w.at(Instant::now()), None);
    assert!(!tick(Instant::now()));
    assert_eq!(wait(Instant::now()), None);
    assert!(!hand_over("", Instant::now()), "an empty line is nothing handed over");
    assert_eq!(w.at(Instant::now()), None);
}

#[test]
fn a_restart_on_the_same_version_shows_nothing() {
    fresh();
    assert!(!hand_over(version_label(), Instant::now()));
    assert_eq!(with_text(str::to_string), None);
    assert_eq!(WindowHint::default().at(Instant::now()), None);
}

/// Two breaths over the three seconds, never darker than the depth,
/// starting and ending bright, so the switch to the plain label is not
/// a jump in brightness.
#[test]
fn the_hint_breathes_in_brightness_and_stops_after_three_seconds() {
    fresh();
    let t0 = Instant::now();
    hand_over(OLD, t0);
    let mut w = WindowHint::default();
    let at = |w: &mut WindowHint, ms: u64| w.at(t0 + Duration::from_millis(ms)).map(|(l, _)| l);
    assert_eq!(at(&mut w, 0), Some(0));
    assert_eq!(at(&mut w, 750), Some(LEVELS), "the bottom of the first breath");
    assert_eq!(at(&mut w, 1500), Some(0));
    assert_eq!(at(&mut w, 2250), Some(LEVELS), "the bottom of the second");
    assert!(at(&mut w, 2990).is_some_and(|l| l <= 1));
    assert_eq!(at(&mut w, 3000), None, "three seconds, then the plain label");
    assert!((alpha(LEVELS) - 0.7).abs() < 1e-6 && alpha(0) == 1.0, "a small dip and no more");
}

/// Every window shows it once, each from its own first toolbar; a
/// window that first draws after the handover's opening has passed
/// shows the plain label.
#[test]
fn every_window_shows_it_once_and_a_late_one_does_not() {
    fresh();
    let t0 = Instant::now();
    hand_over(OLD, t0);
    let (mut a, mut b, mut late) = (WindowHint::default(), WindowHint::default(), WindowHint::default());
    assert!(a.at(t0).is_some());
    assert!(b.at(t0 + Duration::from_millis(400)).is_some());
    assert_eq!(a.at(t0 + RUN), None);
    assert!(b.at(t0 + RUN).is_some(), "the second window has its own three seconds");
    assert_eq!(late.at(t0 + OPEN), None);
    let first = a.at(t0 + Duration::from_millis(100)).map(|(l, _)| l);
    assert_eq!(first, Some(level_at(Duration::from_millis(100))), "a window keeps the start it had");
}

/// The loop is woken on the hint's beat while a window shows it, owes
/// one frame for the plain label after, and then nothing: no wake-up
/// and no frame are left behind.
#[test]
fn the_hint_ends_and_leaves_no_wake_up() {
    fresh();
    let t0 = Instant::now();
    hand_over(OLD, t0);
    assert_eq!(wait(t0), None, "no window has shown it yet: the hand over asks for the frame itself");
    let mut w = WindowHint::default();
    w.at(t0);
    assert_eq!(wait(t0), Some(STEP));
    assert!(tick(t0 + Duration::from_millis(500)));
    assert_eq!(wait(t0 + RUN - Duration::from_millis(10)), Some(Duration::from_millis(10)));
    assert_eq!(wait(t0 + RUN), Some(Duration::ZERO), "the frame with the plain label is owed");
    assert!(tick(t0 + RUN), "and asked for");
    assert!(!tick(t0 + RUN + STEP), "after it nothing is");
    assert_eq!(wait(t0 + RUN + STEP), None);
    assert_eq!(wait(t0 + RUN * 10), None);
    assert_eq!(w.at(t0 + RUN + STEP), None);
    assert_eq!(with_text(str::to_string), None, "the handover is gone");
}
