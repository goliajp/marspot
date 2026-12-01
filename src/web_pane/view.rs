//! One web pane on the compositor thread: its compositor, holding the
//! list shown (a checked copy) and the atlases bound, the textures it
//! draws into in turn, and where the view is scrolled.
//!
//! A texture is drawn into only when it is not the one published and
//! a finished window frame has shown a newer picture, so the window's
//! frame never samples a texture being drawn; `draw` waits for the GPU,
//! so a texture is whole when it is published.  Two textures are made
//! at first; when both are taken, a picture published and the one
//! before it not yet known to be off screen, a third is made, so a
//! scroll right after a page's own redraw does not wait a window frame
//! for its texture.  With all `MAX_TARGETS` taken the drawing waits for
//! the window to finish a frame, which wakes the thread.  Textures are let go of after the pane has been
//! hidden for `RELEASE_AFTER`, and drawn again, from the list held,
//! when it is shown.

use std::time::{Duration, Instant};

use madcawl_compositor::{Compositor, DrawError, Limits, MAX_COVER, View as Rect};
use madcawl_wire::dlist::Header;
use madcawl_wire::dlist_check::ListError;

use super::gpu::{self, Device, Queue, Texture};
use super::link::{failed, End};
use super::lists::ListLive;
use super::scroll::Scroll;
use super::Shared;

pub const RELEASE_AFTER: Duration = Duration::from_secs(30);
/// A frame skipped after one over the caps is drawn again after this,
/// a frame at 120 Hz.
pub const SKIP_RETRY: Duration = Duration::from_micros(8333);
/// Textures a pane draws into at most.
pub const MAX_TARGETS: usize = 3;

/// The caps a pane's frames are drawn under, the cover cap made finite
/// and at most the compositor's own.
pub fn limits(max_cover: f32) -> Limits {
    let max_cover = if max_cover.is_finite() && max_cover > 0.0 { max_cover.min(MAX_COVER) } else { MAX_COVER };
    Limits { max_cover, ..Limits::default() }
}

pub(super) struct View {
    comp: Compositor,
    /// None, two, or `MAX_TARGETS` once two were not enough
    targets: Vec<Texture>,
    /// The view, device pixels
    size: (u32, u32),
    published: Option<usize>,
    /// The frame last published on each texture
    on: [u64; MAX_TARGETS],
    frame: u64,
    pub(super) scroll: Scroll,
    /// There is something to draw that is not published
    dirty: bool,
    has_list: bool,
    shown: bool,
    retry: Option<Instant>,
    hidden_at: Option<Instant>,
    /// When the oldest wheel movement not yet drawn came
    scroll_since: Option<Instant>,
    /// Since then: draws over the caps skipped, and passes that found no
    /// texture free
    scroll_waits: [u32; 2],
}

impl View {
    pub(super) fn new(device: &Device, queue: &Queue, size: (u32, u32), scale: u32) -> Result<View, End> {
        let raw = |p: *const std::ffi::c_void| p as madcawl_compositor::Id;
        // SAFETY: a live device and a live queue made on it
        let mut comp = unsafe {
            Compositor::new(raw(objc2::rc::Retained::as_ptr(device).cast()), raw(objc2::rc::Retained::as_ptr(queue).cast()))
        }
        .map_err(|e| failed("no compositor", e))?;
        comp.limits = limits(MAX_COVER);
        let (targets, published, on, frame, dirty, has_list, shown) = (Vec::new(), None, [0; MAX_TARGETS], 0, false, false, true);
        let scroll = Scroll::new(scale);
        Ok(View { comp, targets, size, published, on, frame, scroll, dirty, has_list, shown, retry: None, hidden_at: None, scroll_since: None, scroll_waits: [0; 2] })
    }

    /// Draw from `live`'s atlases from now on; until a list of it is
    /// set there is nothing new to draw.
    pub(super) fn bind(&mut self, live: &ListLive, size: (u32, u32), scale: u32) -> Result<(), End> {
        self.comp.unbind_atlases();
        self.has_list = false;
        if size != self.size {
            // textures of the new size are made at the next drawing
            (self.targets, self.published, self.on) = (Vec::new(), None, [0; MAX_TARGETS]);
            self.size = size;
        }
        self.scroll.set_scale(scale);
        for i in 0..madcawl_wire::atlas::PER_PANE as usize {
            let (ptr, len) = live.atlas(i);
            // SAFETY: the atlas stays mapped while `live` lives, and the
            // pane unbinds before it lets go of `live`
            unsafe { self.comp.bind_atlas(i, ptr, len) }.map_err(|e| failed("an atlas", e))?;
        }
        Ok(())
    }

    pub(super) fn unbind(&mut self) {
        self.comp.unbind_atlases();
        self.has_list = false;
    }

    /// Take `list` as the list shown, copied and checked.
    pub(super) fn set_list(&mut self, list: &[u8]) -> Result<Header, ListError> {
        let h = self.comp.set_list(list)?;
        self.has_list = true;
        self.scroll.bounds((h.width, h.height), self.size);
        self.dirty = true;
        Ok(h)
    }

    pub(super) fn wheel(&mut self, dx: i32, dy: i32, at: Instant) {
        if self.scroll.wheel(dx, dy) {
            self.scroll_since.get_or_insert(at);
            self.dirty = true;
        }
    }

    pub(super) fn follow(&mut self, css: (u32, u32)) {
        self.dirty |= self.scroll.commit(css);
    }

    pub(super) fn shown(&self) -> bool {
        self.shown
    }

    pub(super) fn set_shown(&mut self, on: bool, now: Instant) {
        self.shown = on;
        self.hidden_at = (!on).then_some(now);
    }

    /// When the thread must wake for this pane without being asked.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let release = self.hidden_at.filter(|_| !self.targets.is_empty()).map(|t| t + RELEASE_AFTER);
        [release, self.retry].into_iter().flatten().min()
    }

    /// Let go of the textures of a pane hidden long enough.
    pub(super) fn tick(&mut self, now: Instant, shared: &Shared) {
        if self.retry.is_some_and(|t| t <= now) {
            self.retry = None;
        }
        if !self.targets.is_empty() && self.hidden_at.is_some_and(|t| t + RELEASE_AFTER <= now) {
            self.targets = Vec::new();
            self.published = None;
            self.on = [0; MAX_TARGETS];
            self.comp.release();
            self.dirty = true;
            shared.unshow();
        }
    }

    /// The texture to draw into next, if one is free: not published, and
    /// never drawn (0) or a finished frame showed a newer picture than the
    /// one on it (`drawn`); a frame still sampling the picture `drawn` names
    /// may be on any texture until a newer one has been shown.
    fn free(&self, drawn: u64) -> Option<usize> {
        free_of(self.published, &self.on[..self.targets.len()], drawn)
    }

    /// A texture to draw into: a free one, made when none is yet or
    /// there are fewer than `MAX_TARGETS`.
    fn take_target(&mut self, device: &Device, drawn: u64) -> Result<Option<usize>, End> {
        let want = match self.targets.len() {
            0 => 2,
            n if n < MAX_TARGETS && self.free(drawn).is_none() => n + 1,
            _ => return Ok(self.free(drawn)),
        };
        let (w, h) = self.size;
        let t = Instant::now();
        while self.targets.len() < want {
            self.targets.push(gpu::target(device, w, h).map_err(|e| failed("no page texture", e))?);
        }
        crate::lx_info!("web_pane.textures", "page textures made", count = want, w = w, h = h, us = t.elapsed().as_micros() as u64);
        Ok(self.free(drawn))
    }

    /// Draw and publish, if there is something new, the pane is shown, a
    /// texture is free and no skipped frame is waiting.
    pub(super) fn draw(&mut self, device: &Device, shared: &Shared, session: u64) -> Result<(), End> {
        if !self.dirty || !self.has_list || !self.shown || self.retry.is_some() {
            return Ok(());
        }
        let Some(k) = self.take_target(device, shared.drawn())? else {
            self.scroll_waits[1] += u32::from(self.scroll_since.is_some());
            return Ok(());
        };
        let target = self.targets[k].clone();
        let (x, y) = self.scroll.view();
        let rect = Rect { scroll_x: x, scroll_y: y, width: self.size.0, height: self.size.1 };
        let began = Instant::now();
        // SAFETY: a live render target of the compositor's device, BGRA8, the view's size
        let stats = match unsafe { self.comp.draw(rect, target.raw()) } {
            Ok(s) => s,
            Err(DrawError::NoList) => return Ok(()),
            Err(e) => return Err(failed("drawing the page", e)),
        };
        if stats.skipped {
            self.scroll_waits[0] += u32::from(self.scroll_since.is_some());
            self.retry = Some(Instant::now() + SKIP_RETRY);
            return Ok(());
        }
        self.frame += 1;
        self.on[k] = self.frame;
        self.published = Some(k);
        self.dirty = false;
        shared.show(self.frame, target, self.size, self.scroll.css());
        if let Some(at) = self.scroll_since.take()
            && super::dev_url().is_some()
        {
            crate::lx_info!("web_pane.scroll", "a scroll was drawn", session = session, latency_us = at.elapsed().as_micros() as u64,
                draw_us = began.elapsed().as_micros() as u64, textures = self.targets.len(),
                skips = self.scroll_waits[0], no_free = self.scroll_waits[1]);
            self.scroll_waits = [0; 2];
        }
        Ok(())
    }
}

fn free_of(published: Option<usize>, on: &[u64], drawn: u64) -> Option<usize> {
    (0..on.len()).find(|&k| published != Some(k) && (on[k] == 0 || on[k] < drawn))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_pane_a_texture_a_frame_may_still_sample_is_not_drawn_into() {
        // nothing drawn yet: either texture
        assert_eq!(free_of(None, &[0, 0], 0), Some(0));
        // picture 5 on texture 0 shown by a finished frame, 6 published on 1:
        // a later frame may still be sampling 5, so nothing is free
        assert_eq!(free_of(Some(1), &[5, 6], 5), None);
        // once a frame showed 6, texture 0 is free
        assert_eq!(free_of(Some(1), &[5, 6], 6), Some(0));
        // the first picture published, the other texture never drawn
        assert_eq!(free_of(Some(0), &[1, 0], 0), Some(1));
        // the published texture is never chosen
        assert_eq!(free_of(Some(0), &[7, 6], 8), Some(1));
        // a third texture, never drawn, is free while the other two are not
        assert_eq!(free_of(Some(1), &[5, 6, 0], 5), Some(2));
        // with three, the one under the picture shown is free
        assert_eq!(free_of(Some(2), &[5, 6, 7], 6), Some(0));
    }

    #[test]
    fn web_pane_the_cover_cap_is_finite_and_at_most_the_compositors() {
        assert_eq!(limits(f32::NAN).max_cover, MAX_COVER);
        assert_eq!(limits(f32::INFINITY).max_cover, MAX_COVER);
        assert_eq!(limits(-1.0).max_cover, MAX_COVER);
        assert_eq!(limits(MAX_COVER * 4.0).max_cover, MAX_COVER);
        assert_eq!(limits(2.0).max_cover, 2.0);
    }
}
