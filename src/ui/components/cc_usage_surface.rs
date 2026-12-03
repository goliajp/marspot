//! The agent-accounts panel's surface: the tree kept between frames,
//! how far its content is scrolled, and the scrollbar over it.

use std::time::Instant;

use crate::ui::components::cc_usage_layout::{cards_and_timeline, content_height, Cell, Shape};
use crate::ui::components::cc_usage_modal::{CcUsageAccountRender, CcUsageRender, Clock};
use crate::ui::components::cc_usage_paint::{self as paint, Part};
use crate::ui::components::cc_usage_scroll::ContentScroll;
use crate::ui::components::cc_usage_view::{describe, SCROLL, TIMELINE_AXIS, TIMELINE_NOW, TIMELINE_ROW};
use crate::ui::components::panel_chrome::PanelChrome;
use crate::ui::components::panel_palette as palette;
use crate::ui::core::ViewPainter;
use crate::ui::tree::kept::Place;
use crate::ui::tree::KeptSurface;
use marspot_term::layout::Rect;

/// What the panel was last described from.
struct Described {
    frame: Rect,
    backdrop_top: f64,
    cell: (f64, f64, f64),
    updated_label: String,
    accounts: Vec<CcUsageAccountRender>,
    clock: Clock,
}

/// The accounts panel's surface.
#[derive(Default)]
pub struct CcUsageSurface {
    pub kept: KeptSurface,
    described: Option<Described>,
    data_rev: u64,
    scratch: String,
    /// What the timeline's labels are composed in.
    labels: String,
    /// How far the content is scrolled, held to what the last frame
    /// could show.
    pub scroll: ContentScroll,
}

impl CcUsageSurface {
    /// The wheel moved `dy` pixels over the panel at `now`; true when
    /// that is to be drawn.
    pub fn wheel(&mut self, dy: f64, now: Instant) -> bool {
        self.scroll.wheel(dy, now)
    }

    /// Add the panel to the frame `p` is painting.
    pub fn frame(&mut self, p: &mut ViewPainter<'_>, cc: &CcUsageRender, top_inset: f64) {
        self.frame_at(p, cc, top_inset, Instant::now());
    }

    /// [`Self::frame`] with the scrollbar as it is at `now`.
    pub fn frame_at(&mut self, p: &mut ViewPainter<'_>, cc: &CcUsageRender, top_inset: f64, now: Instant) {
        let cell = Cell { w: p.cell_w as f64, h: p.cell_h as f64, ascent: p.ascent as f64 };
        let key = (cell.w, cell.h, cell.ascent);
        let same = self.described.as_ref().is_some_and(|d| {
            d.frame == cc.rect
                && d.backdrop_top == top_inset
                && d.cell == key
                && d.clock == cc.clock
                && d.updated_label == cc.updated_label
                && d.accounts == cc.accounts
        });
        if !same {
            // the copy kept from last time is refreshed where it is
            let d = self.described.get_or_insert_with(|| Described {
                frame: cc.rect,
                backdrop_top: 0.0,
                cell: key,
                updated_label: String::new(),
                accounts: Vec::new(),
                clock: cc.clock,
            });
            (d.frame, d.backdrop_top, d.cell, d.clock) = (cc.rect, top_inset, key, cc.clock);
            d.updated_label.clone_from(&cc.updated_label);
            d.accounts.clone_from(&cc.accounts);
            self.data_rev += 1;
        }
        let size = (cc.rect.w, cc.rect.h);
        let at = Place { data_rev: self.data_rev, origin: (cc.rect.x, cc.rect.y_top), avail: size };
        // the frame may have changed size and the accounts in number
        // since the wheel last moved: the offset is held to this frame
        let view = PanelChrome::new(cc.rect, top_inset).content;
        let shape = Shape::of(&cc.accounts);
        let content_h = content_height(view.w, cell.h, shape.accounts, (shape.window_rows, shape.reset_rows));
        self.scroll.fit(content_h, view.h);
        self.kept.surface.interaction.set_scroll(SCROLL as usize, self.scroll.y());
        // the timeline is drawn on the rects the layout gives it in
        // the window, moved up by the scroll as its nodes are
        let full = Rect { y_top: view.y_top - self.scroll.y(), h: content_h, ..view };
        let timeline = (!cc.accounts.is_empty()).then(|| cards_and_timeline(full, cell, &shape).1).flatten();
        let span = paint::plot_span(cc);
        let shown = (view.y_top, view.y_top + view.h);
        let labels = &mut self.labels;
        let mut inside = |p: &mut ViewPainter<'_>, tag: u32, data: [u32; 2]| {
            let part = match tag {
                TIMELINE_NOW => Part::Now,
                TIMELINE_ROW => Part::Row(data[0] as usize),
                TIMELINE_AXIS => Part::Axis,
                _ => return,
            };
            if let Some(t) = &timeline {
                paint::paint_timeline_part(p, cc, (t, span, shown), cell, part, labels);
            }
        };
        let scratch = &mut self.scratch;
        self.kept.frame_with(
            p,
            at,
            cc.pointer,
            |ui, fm| describe(ui, fm, size, top_inset, cc, cell, scratch),
            &mut inside,
        );
        self.paint_bar(p, view, cc.rect, now);
    }

    /// The scrollbar, over everything else, as opaque as it is at
    /// `now`; forgotten once it has faded.
    fn paint_bar(&mut self, p: &mut ViewPainter<'_>, view: Rect, frame: Rect, now: Instant) {
        self.scroll.settle(now);
        let alpha = self.scroll.bar_alpha(now);
        let Some(thumb) = self.scroll.thumb(view, frame.x + frame.w).filter(|_| alpha > 0.0) else { return };
        let mut ink = palette::scroll_thumb();
        ink[3] *= alpha;
        p.fill_rounded_rect(thumb, ink, (thumb.w * 0.5) as f32, (palette::none(), 0.0));
    }
}
