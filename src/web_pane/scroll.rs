//! Where a web pane's view of its page is scrolled to.  The compositor
//! thread moves the view itself, at once, and only then tells the
//! content process, so a page whose main thread is busy still scrolls.
//!
//! One `SCROLL` frame is out at a time: wheel movement while one is out
//! adds up here and goes when the next commit comes, so a content
//! process that stopped reading is never sent more than one.  A commit
//! whose scroll differs from the view is the page moving itself (a key,
//! a link to an anchor, a new page) and is followed, unless a scroll of
//! ours is out or waiting: then the content process has not caught up.
//!
//! The view is kept on the page: no further than the list reaches past
//! it, or than the content process itself scrolled, which may be
//! further (a list is as wide as the viewport, its page may not be).

use madcawl_wire::input::MAX_PX;

#[derive(Debug, Default)]
pub struct Scroll {
    /// Where the view is meant to be, device pixels from the page's top left
    want: (f64, f64),
    /// Where it is: `want` kept on the page
    pos: (f64, f64),
    /// How far the list reaches past the view, device pixels
    max: (f64, f64),
    /// Where the content process last said it is scrolled to
    seen: (f64, f64),
    /// Device pixels per CSS px
    scale: f64,
    /// Hundredths of a CSS px not yet sent
    pending: (i32, i32),
    out: bool,
}

impl Scroll {
    pub fn new(scale: u32) -> Scroll {
        Scroll { scale: f64::from(scale) / 100.0, ..Scroll::default() }
    }

    /// A page of `page` device pixels in a view of `view`; whether the
    /// view moved to stay on the page.
    pub fn bounds(&mut self, page: (u32, u32), view: (u32, u32)) -> bool {
        let past = |p: u32, v: u32| f64::from(p.saturating_sub(v));
        self.max = (past(page.0, view.0), past(page.1, view.1));
        self.seen = (0.0, 0.0);
        self.settle()
    }

    pub fn set_scale(&mut self, scale: u32) {
        let s = f64::from(scale) / 100.0;
        let k = s / self.scale;
        self.want = (self.want.0 * k, self.want.1 * k);
        self.seen = (self.seen.0 * k, self.seen.1 * k);
        self.scale = s;
        self.settle();
    }

    fn limit(&self) -> (f64, f64) {
        (self.max.0.max(self.seen.0), self.max.1.max(self.seen.1))
    }

    /// Put the view where it is meant to be, on the page; whether it moved.
    fn settle(&mut self) -> bool {
        let before = self.pos;
        let l = self.limit();
        self.pos = (self.want.0.clamp(0.0, l.0), self.want.1.clamp(0.0, l.1));
        self.pos != before
    }

    /// The wheel moved `dx`, `dy` hundredths of a CSS px; whether the
    /// view moved.
    pub fn wheel(&mut self, dx: i32, dy: i32) -> bool {
        let max = MAX_PX;
        self.pending = ((self.pending.0 + dx).clamp(-max, max), (self.pending.1 + dy).clamp(-max, max));
        let dev = |h: i32| f64::from(h) / 100.0 * self.scale;
        let cap = f64::from(madcawl_wire::display::MAX_DOC) * self.scale;
        self.want = ((self.want.0 + dev(dx)).clamp(0.0, cap), (self.want.1 + dev(dy)).clamp(0.0, cap));
        self.settle()
    }

    /// The scroll to send now, if one may go.
    pub fn take_send(&mut self) -> Option<(i32, i32)> {
        if self.out || self.pending == (0, 0) {
            return None;
        }
        self.out = true;
        Some(std::mem::take(&mut self.pending))
    }

    /// A commit came, the page scrolled to `css`; whether the view moved.
    pub fn commit(&mut self, css: (u32, u32)) -> bool {
        let ours = self.out || self.pending != (0, 0);
        self.out = false;
        self.seen = (f64::from(css.0) * self.scale, f64::from(css.1) * self.scale);
        if !ours && self.css() != css {
            self.want = self.seen;
        }
        if self.pending == (0, 0) {
            // the content process has had every scroll: wheel past an
            // edge is not owed back
            let l = self.limit();
            self.want = (self.want.0.min(l.0), self.want.1.min(l.1));
        }
        self.settle()
    }

    /// The view's top left, whole device pixels.
    pub fn view(&self) -> (i32, i32) {
        (self.pos.0.round() as i32, self.pos.1.round() as i32)
    }

    /// The view's top left, CSS px.
    pub fn css(&self) -> (u32, u32) {
        ((self.pos.0 / self.scale).round() as u32, (self.pos.1 / self.scale).round() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_pane_the_view_moves_at_once_and_stays_on_the_page() {
        let mut s = Scroll::new(200);
        s.bounds((2000, 5000), (1000, 700));
        assert!(s.wheel(0, 31000));
        assert_eq!((s.view(), s.css()), ((0, 620), (0, 310)));
        assert!(s.wheel(15000, -10000));
        assert_eq!(s.css(), (150, 210));
        assert!(s.wheel(-90000, -900000));
        assert_eq!(s.view(), (0, 0));
        assert!(!s.wheel(0, -100), "already at the top");
        s.wheel(0, 10_000_000);
        assert_eq!(s.view(), (0, 4300));
    }

    #[test]
    fn web_pane_one_scroll_is_out_at_a_time_and_the_rest_adds_up() {
        let mut s = Scroll::new(100);
        s.bounds((100, 5000), (100, 500));
        s.wheel(0, 1000);
        assert_eq!(s.take_send(), Some((0, 1000)));
        s.wheel(0, 500);
        s.wheel(0, 700);
        assert_eq!(s.take_send(), None, "the content process has not answered");
        assert!(!s.commit((0, 3)), "a commit while ours were out is not followed");
        assert_eq!(s.take_send(), Some((0, 1200)));
        assert_eq!(s.css(), (0, 22));
    }

    #[test]
    fn web_pane_the_page_moving_itself_is_followed() {
        let mut s = Scroll::new(200);
        s.bounds((2000, 5000), (1000, 700));
        assert!(!s.commit((0, 0)));
        assert!(s.commit((150, 250)), "a key scrolled the page");
        assert_eq!((s.view(), s.css()), ((300, 500), (150, 250)));
        s.wheel(0, 100);
        assert!(!s.commit((0, 0)), "a scroll of ours waits to go");
        s.bounds((1000, 600), (1000, 700));
        assert_eq!(s.view(), (0, 0), "a shorter page pulls the view back");
    }

    #[test]
    fn web_pane_a_page_wider_than_its_list_scrolls_as_far_as_the_content_process_went() {
        let mut s = Scroll::new(100);
        s.bounds((640, 5000), (640, 400));
        s.wheel(15000, -10000);
        assert_eq!(s.css(), (0, 0), "the list is no wider than the view");
        assert_eq!(s.take_send(), Some((15000, -10000)));
        assert!(s.commit((150, 0)), "the page was wider");
        assert_eq!(s.css(), (150, 0));
        s.wheel(900_000, 0);
        s.take_send();
        s.commit((260, 0));
        assert_eq!(s.css(), (260, 0), "no further than the page went");
        s.wheel(-1000, 0);
        assert_eq!(s.css(), (250, 0), "wheel past the edge is not owed back");
    }
}
