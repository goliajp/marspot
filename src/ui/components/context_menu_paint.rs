//! How the context menu's parts are painted: its frame, its rows, its
//! dividers and the box that says why a row is off.

use std::borrow::Cow;

use crate::font_cache::FontCache;
use crate::font_shape::ShapeOptions;
use crate::frame_build::color::rgba8_of_f32;
use crate::glyph_atlas::GlyphKey;
use crate::ui::components::panel_palette as palette;
use crate::ui::core::ViewPainter;
use crate::ui::theme::PanelText;
use crate::ui::theme::spec::{card, chrome, panel};
use crate::ui::tree::measure::FontMeasure;
use golia_ui_core::text::ELLIPSIS;
use golia_ui_core::{FontSpec, TextMeasure, WidgetState};
use golia_ui_core::scene::{GlyphInstance, UiRectInstance};
use marspot_term::layout::Rect;

/// Between a row's label and its shortcut in the node's text.
pub(super) const HINT_MARK: char = '\u{1f}';
/// The label's ascent as a fraction of its point size: what the row
/// centres the capitals against.
const LABEL_ASCENT_RATIO: f64 = 0.75;

fn label_size_pt() -> f64 {
    GlyphKey::size_q_for(PanelText::Item.pt()) as f64 / 4.0
}

pub(super) fn label_width(font: &mut FontCache, label: &str) -> f64 {
    font.measure_ui_text_at_size(label, PanelText::Item.weight(), ShapeOptions::default(), label_size_pt())
}

pub(super) fn hint_width(hint: &str, cell_w: f64) -> f64 {
    crate::ui::core::text_fit::cells(hint) as f64 * cell_w
}

fn fit_label<'a>(font: &mut FontCache, label: &'a str, room: f64) -> Cow<'a, str> {
    if label_width(font, label) <= room {
        return Cow::Borrowed(label);
    }
    if label_width(font, ELLIPSIS) > room {
        return Cow::Borrowed("");
    }
    let spec = FontSpec::new(label_size_pt(), PanelText::Item.weight());
    let fit = FontMeasure::new(font).fit_prefix(label, spec, room);
    Cow::Owned(format!("{}{ELLIPSIS}", &label[..fit.len]))
}

/// The menu's frame: the fill, the hairline round it and the shadow
/// under it.
pub(crate) fn paint_frame(p: &mut ViewPainter<'_>, r: Rect) {
    p.ui_rects.push(UiRectInstance {
        origin: [r.x as f32, r.y_top as f32],
        size: [r.w as f32, r.h as f32],
        fill: rgba8_of_f32(palette::frame_bg()),
        border: rgba8_of_f32(palette::frame_border()),
        radius: chrome::px(chrome::POPOVER_RADIUS) as f32,
        border_width: panel::BORDER_PX,
        shadow_offset: [0.0, 0.0],
        shadow_color: rgba8_of_f32(palette::frame_shadow()),
        shadow_blur: chrome::px(chrome::POPOVER_SHADOW_BLUR) as f32,
    });
}

/// A divider: the frame's own border colour across the middle of its
/// row.
pub(crate) fn paint_divider(p: &mut ViewPainter<'_>, r: Rect) {
    let pad = chrome::px(chrome::MENU_PAD_X);
    let (from, to) = (r.x + pad, r.x + r.w - pad);
    if from < to {
        let line = Rect { x: from, y_top: r.y_top + r.h * 0.5 - card::SEPARATOR_PX * 0.5, w: to - from, h: card::SEPARATOR_PX };
        p.fill_rounded_rect(line, palette::frame_border(), 0.0, (palette::none(), 0.0));
    }
}

/// Why a disabled row is off: a frame as the menu's, holding one row of
/// text.
pub(crate) fn paint_tip(p: &mut ViewPainter<'_>, r: Rect, why: &str) {
    paint_frame(p, r);
    let pad = chrome::px(chrome::MENU_PAD_Y);
    let h = (r.h - 2.0 * pad).max(0.0);
    if h > 0.0 {
        let row = Rect { y_top: r.y_top + pad, h, ..r };
        paint_row_lit(p, row, why, WidgetState::IDLE);
    }
}

/// A row: the band behind it while the pointer or the keyboard is on
/// it, or while its menu beside is open (`open`), its label, and its
/// shortcut against the right edge.
pub(crate) fn paint_row(p: &mut ViewPainter<'_>, r: Rect, text: &str, state: WidgetState, open: bool) {
    paint_row_lit(p, r, text, WidgetState { hovered: state.hovered || open, ..state });
}

/// A row: the band behind it while the pointer is on it, its label,
/// and its shortcut against the right edge.
fn paint_row_lit(p: &mut ViewPainter<'_>, r: Rect, text: &str, state: WidgetState) {
    let (label, hint) = text.split_once(HINT_MARK).unwrap_or((text, ""));
    let pad = chrome::px(chrome::MENU_PAD_X);
    let inset = chrome::px(chrome::POPOVER_ROW_INSET);
    if (state.hovered || state.focused) && r.w > 2.0 * inset {
        let band = Rect { x: r.x + inset, y_top: r.y_top, w: r.w - 2.0 * inset, h: r.h };
        p.fill_rounded_rect(band, palette::row_hover(), chrome::px(chrome::POPOVER_ROW_RADIUS) as f32, (palette::none(), 0.0));
    }
    let hint_w = hint_width(hint, p.cell_w as f64);
    let hint_x = r.x + r.w - pad - hint_w;
    let label_right = if hint.is_empty() { r.x + r.w - pad } else { hint_x - pad };
    let shown = fit_label(p.font, label, (label_right - r.x - pad).max(0.0));
    let first = p.glyphs.len();

    // The label is prose, in the role every panel sets an item in.
    // Its capitals are centred on the row from the top of its em box:
    // `centre - (ascent - cap / 2)`, then down by the ascent the font
    // itself reports.
    let role = PanelText::Item;
    let px = ViewPainter::px_per_pt();
    let size_pt = label_size_pt();
    let top = r.y_top + r.h * 0.5 - (LABEL_ASCENT_RATIO * role.pt() - role.cap() * 0.5) * px;
    let opts = ShapeOptions::default();
    if let Some(at) = p.font.shape_ui_kept(&shown, role.weight(), opts, size_pt) {
        let face = p.font.shaped_ui(&shown, at, opts).first().map_or(0, |g| g.font_id as usize);
        let ascent = (p.font.font_ascent(face) * px) as f32;
        let fg = if state.disabled { palette::disabled_fg() } else { palette::fg() };
        p.ui_text_at((r.x + pad) as f32, top as f32 + ascent, &shown, size_pt, role.weight(), fg);
    }
    if !hint.is_empty() {
        let top = r.y_top + (r.h - p.cell_h as f64) * 0.5;
        p.text(hint_x as f32, top as f32 + p.ascent, hint, palette::fg_muted());
    }

    // Advance widths exclude glyph bearings and rasterisation padding.
    // Crop the quads as well so ink cannot cross the card's border.
    clip_glyphs(p.glyphs, first, r);
}

fn clip_glyphs(glyphs: &mut Vec<GlyphInstance>, first: usize, r: Rect) {
    let lower = [r.x as f32, r.y_top as f32];
    let upper = [(r.x + r.w) as f32, (r.y_top + r.h) as f32];
    let mut keep = first;
    for index in first..glyphs.len() {
        let mut g = glyphs[index];
        if (0..2).all(|i| g.origin[i] < upper[i] && g.origin[i] + g.size[i] > lower[i]) {
            for i in 0..2 {
                let start = g.origin[i].max(lower[i]);
                let end = (g.origin[i] + g.size[i]).min(upper[i]);
                let uv = g.uv1[i] - g.uv0[i];
                g.uv1[i] = g.uv0[i] + uv * ((end - g.origin[i]) / g.size[i]);
                g.uv0[i] += uv * ((start - g.origin[i]) / g.size[i]);
                g.origin[i] = start;
                g.size[i] = end - start;
            }
            glyphs[keep] = g;
            keep += 1;
        }
    }
    glyphs.truncate(keep);
}
