//! How far the agent-accounts panel's content is scrolled, and the
//! thin bar that says so while it moves.
//!
//! The bar is shown by the wheel, stays while the wheel keeps going,
//! then fades.  Its look is a pure function of the clock: nothing here
//! is a timer.  The loop is woken once, when the bar has stood still
//! for [`BAR_HOLD`]; frames are asked for only while it fades, and
//! once it is gone nothing asks for any.

use std::time::{Duration, Instant};

use marspot_term::layout::Rect;

use crate::ui::theme::spec::{self, chrome as chrome_spec};

/// How long the bar stays after the last movement of the wheel.
pub const BAR_HOLD: Duration = Duration::from_millis(700);
/// How long it then takes to fade away.
pub const BAR_FADE: Duration = Duration::from_millis(250);

/// The panel's scroll offset, the most it may be, and the bar.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ContentScroll {
    y: f64,
    max: f64,
    /// When the wheel last moved the content; `None` while no bar is
    /// shown.
    moved: Option<Instant>,
}

impl ContentScroll {
    /// How far down the content is, in physical pixels.
    pub fn y(&self) -> f64 {
        self.y
    }

    /// How far down it can go.
    pub fn max(&self) -> f64 {
        self.max
    }

    /// Hold the offset to what `content_h` of content in a view
    /// `view_h` tall allows: after a resize, a change in the number of
    /// accounts, a frame of another size.
    pub fn fit(&mut self, content_h: f64, view_h: f64) {
        self.max = (content_h - view_h).max(0.0);
        self.y = self.y.clamp(0.0, self.max);
        if self.max == 0.0 {
            self.moved = None;
        }
    }

    /// The wheel moved `dy` pixels (down is positive) at `now`.  False
    /// when the content did not move, which leaves the bar as it was
    /// and is nothing to draw again: momentum running on at an end
    /// redraws no still picture.
    pub fn wheel(&mut self, dy: f64, now: Instant) -> bool {
        let y = (self.y + dy).clamp(0.0, self.max);
        if y == self.y {
            return false;
        }
        self.y = y;
        self.moved = Some(now);
        true
    }

    /// How opaque the bar is at `now`: whole while the wheel goes and
    /// for [`BAR_HOLD`] after, then down to nothing over [`BAR_FADE`].
    pub fn bar_alpha(&self, now: Instant) -> f32 {
        let Some(moved) = self.moved else { return 0.0 };
        let still = now.saturating_duration_since(moved);
        if still <= BAR_HOLD {
            return 1.0;
        }
        let gone = (still - BAR_HOLD).as_secs_f32() / BAR_FADE.as_secs_f32();
        (1.0 - gone).max(0.0)
    }

    /// When the loop has to wake for the fade to start; `None` once it
    /// has, or with no bar.
    pub fn bar_wake(&self, now: Instant) -> Option<Instant> {
        self.moved.map(|t| t + BAR_HOLD).filter(|&at| at > now)
    }

    /// Whether the bar is fading at `now`, and frames are owed until it
    /// has gone.
    pub fn bar_fading(&self, now: Instant) -> bool {
        self.moved.is_some_and(|t| now.saturating_duration_since(t) > BAR_HOLD)
    }

    /// Forget a bar that has faded away by `now`.
    pub fn settle(&mut self, now: Instant) {
        if self.moved.is_some() && self.bar_alpha(now) <= 0.0 {
            self.moved = None;
        }
    }

    /// Keep the bar on screen for good, for a picture taken of it.
    #[cfg(test)]
    pub fn pin_bar(&mut self) {
        self.moved = Some(Instant::now() + Duration::from_secs(3_600));
    }

    /// Take the bar away at once, for a picture without it.
    #[cfg(test)]
    pub fn drop_bar(&mut self) {
        self.moved = None;
    }

    /// The bar's thumb at the right edge of `view`, the panel's
    /// content area, or `None` when everything is in view.
    pub fn thumb(&self, view: Rect, frame_right: f64) -> Option<Rect> {
        if self.max <= 0.0 || view.h <= 0.0 {
            return None;
        }
        let inset = spec::px(chrome_spec::SCROLLBAR_INSET);
        let right = spec::snap(frame_right - inset);
        let w = spec::snap(spec::px(chrome_spec::SCROLLBAR_W));
        let (top, bottom) = (spec::snap(view.y_top + inset), spec::snap(view.y_top + view.h - inset));
        let track = (bottom - top).max(0.0);
        let seen = view.h / (view.h + self.max);
        let h = spec::snap((track * seen).max(spec::px(chrome_spec::SCROLLBAR_MIN_THUMB)).min(track));
        let at = spec::snap(top + (track - h) * self.y / self.max);
        Some(Rect { x: right - w, y_top: at, w, h })
    }
}

#[cfg(test)]
#[path = "cc_usage_scroll_render_tests.rs"]
mod render_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::components::density_kit::at_scale;

    fn scrolled(content_h: f64, view_h: f64) -> ContentScroll {
        let mut s = ContentScroll::default();
        s.fit(content_h, view_h);
        s
    }

    #[test]
    fn the_offset_stays_inside_what_the_content_allows() {
        let t0 = Instant::now();
        let mut s = scrolled(1000.0, 400.0);
        assert!(s.wheel(250.0, t0));
        assert_eq!(s.y(), 250.0);
        s.wheel(10_000.0, t0);
        assert_eq!(s.y(), 600.0, "to the end and no further");
        s.wheel(-10_000.0, t0);
        assert_eq!(s.y(), 0.0);
        s.wheel(600.0, t0);
        // a taller window, fewer accounts: the end comes up to meet it
        s.fit(1000.0, 700.0);
        assert_eq!((s.y(), s.max()), (300.0, 300.0));
        s.fit(300.0, 700.0);
        assert_eq!((s.y(), s.max()), (0.0, 0.0));
        assert_eq!(s.bar_alpha(t0), 0.0, "nothing to scroll, no bar");
    }

    /// Momentum at either end moves nothing: no frame is asked for and
    /// the bar's fade is not put off.
    #[test]
    fn the_wheel_at_an_end_does_nothing() {
        let t0 = Instant::now();
        let mut s = scrolled(1000.0, 400.0);
        assert!(!s.wheel(-30.0, t0), "already at the top");
        assert_eq!((s.bar_alpha(t0), s.bar_wake(t0)), (0.0, None), "no bar for a move that did not happen");
        assert!(s.wheel(10_000.0, t0));
        let later = t0 + BAR_HOLD / 2;
        assert!(!s.wheel(40.0, later), "already at the end");
        assert_eq!(s.bar_wake(later), Some(t0 + BAR_HOLD), "the hold still ends when it did");
        assert_eq!(s.y(), 600.0);
    }

    #[test]
    fn content_that_fits_does_not_scroll_or_show_a_bar() {
        let t0 = Instant::now();
        let mut s = scrolled(400.0, 400.0);
        assert!(!s.wheel(50.0, t0), "nothing to draw again");
        assert_eq!(s.y(), 0.0);
        assert_eq!((s.bar_alpha(t0), s.bar_wake(t0), s.bar_fading(t0)), (0.0, None, false));
        let view = Rect { x: 0.0, y_top: 0.0, w: 300.0, h: 400.0 };
        assert_eq!(s.thumb(view, 300.0), None);
    }

    /// The bar stands while the wheel moves and a hold after, fades,
    /// and then nothing is left that wakes the loop or asks for frames.
    #[test]
    fn the_bar_fades_once_and_then_nothing_is_scheduled() {
        let t0 = Instant::now();
        let mut s = scrolled(1000.0, 400.0);
        s.wheel(40.0, t0);
        assert_eq!(s.bar_alpha(t0 + BAR_HOLD), 1.0);
        assert_eq!(s.bar_wake(t0), Some(t0 + BAR_HOLD), "one wake, when the hold ends");
        assert!(!s.bar_fading(t0 + BAR_HOLD / 2), "no frames during the hold");
        // another tick of the wheel starts the hold again
        let t1 = t0 + BAR_HOLD / 2;
        s.wheel(40.0, t1);
        assert_eq!(s.bar_wake(t0 + BAR_HOLD), Some(t1 + BAR_HOLD));
        let mid = t1 + BAR_HOLD + BAR_FADE / 2;
        assert!(s.bar_fading(mid) && s.bar_wake(mid).is_none());
        assert!((s.bar_alpha(mid) - 0.5).abs() < 0.01, "{}", s.bar_alpha(mid));
        s.settle(mid);
        assert!(s.bar_fading(mid), "still there half way");
        let end = t1 + BAR_HOLD + BAR_FADE;
        assert_eq!(s.bar_alpha(end), 0.0);
        s.settle(end);
        assert_eq!((s.bar_wake(end), s.bar_fading(end + BAR_FADE)), (None, false), "gone, nothing owed");
        assert_eq!(s.y(), 80.0, "the offset outlives the bar");
    }

    #[test]
    fn the_thumb_runs_the_length_of_the_view_and_scales_with_the_screen() {
        let at = |k: f64, y: f64| {
            at_scale(k, || {
                let mut s = scrolled(3000.0 * k, 1000.0 * k);
                s.wheel(y * k, Instant::now());
                let view = Rect { x: 100.0 * k, y_top: 200.0 * k, w: 800.0 * k, h: 1000.0 * k };
                s.thumb(view, 920.0 * k).unwrap()
            })
        };
        for k in [1.0, 2.0] {
            let (top, end) = (at(k, 0.0), at(k, 2000.0));
            let inset = at_scale(k, || spec::px(chrome_spec::SCROLLBAR_INSET));
            assert_eq!(top.y_top, 200.0 * k + inset, "{k}x: at the top of the view");
            assert_eq!(end.y_top + end.h, 1200.0 * k - inset, "{k}x: at the bottom at the end");
            assert_eq!(top.x + top.w, 920.0 * k - inset, "{k}x: inside the frame's right edge");
            assert_eq!(top.w, chrome_spec::SCROLLBAR_W * 2.0 * k, "{k}x: as thin as a pane's");
            let track = 1000.0 * k - 2.0 * inset;
            assert!((top.h - track / 3.0).abs() <= k, "{k}x: a third of the track, {}", top.h);
        }
        let (one, two) = (at(1.0, 700.0), at(2.0, 700.0));
        assert_eq!([two.x, two.y_top, two.w, two.h], [one.x * 2.0, one.y_top * 2.0, one.w * 2.0, one.h * 2.0]);
    }
}
