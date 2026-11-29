//! A sidebar row's marks beside its name: the status dot, the ring of
//! a kept pane whose agent does not run, a child's tree line.  Sizes are
//! `spec::chrome`'s, in points, so they scale with the display.

use marspot_term::layout::Rect;
use marspot_term::session::SessionState;

use crate::ui::components::panel_palette as palette;
use crate::ui::core::ViewPainter;
use crate::ui::theme::spec::chrome;

/// The dot in its state's colour: filled for a pane shown, a wider
/// ring for one that is not.
pub(super) fn paint_dot(p: &mut ViewPainter, dot: Rect, state: SessionState, hollow: bool) {
    let color = match state {
        SessionState::Active => palette::ok(),
        SessionState::Idle => palette::chrome_icon(),
        SessionState::Exited => palette::danger(),
    };
    let radius = (chrome::px(chrome::SIDEBAR_DOT) * 0.5) as f32;
    if hollow {
        let ring = chrome::px(chrome::SIDEBAR_DOT_RING) as f32;
        let grow = chrome::px(chrome::SIDEBAR_DOT_HOLLOW - chrome::SIDEBAR_DOT) * 0.5;
        let r = Rect { x: dot.x - grow, y_top: dot.y_top - grow, w: dot.w + 2.0 * grow, h: dot.h + 2.0 * grow };
        p.fill_rounded_rect(r, palette::none(), (r.w * 0.5) as f32, (color, ring));
    } else {
        p.fill_rounded_rect(dot, color, radius, (palette::none(), 0.0));
    }
}

/// The ring round the dot of a kept pane whose agent does not run, in
/// the warning colour, clear of the dot and of a hollow dot's ring.
pub(crate) fn kept_ring(dot: Rect) -> Rect {
    let grow = chrome::px(chrome::SIDEBAR_DOT_HOLLOW - chrome::SIDEBAR_DOT) * 0.5 + chrome::px(chrome::SIDEBAR_DOT_RING) * 2.0;
    Rect { x: dot.x - grow, y_top: dot.y_top - grow, w: dot.w + 2.0 * grow, h: dot.h + 2.0 * grow }
}

pub(super) fn paint_kept_ring(p: &mut ViewPainter, dot: Rect) {
    let r = kept_ring(dot);
    p.fill_rounded_rect(r, palette::none(), (r.w * 0.5) as f32, (palette::warn(), chrome::px(chrome::SIDEBAR_DOT_RING) as f32));
}

/// A child's `├` or `└`: down from the row's top under its parent's
/// dot, to the row's middle for the last child and through the row for
/// the others, then across to just short of the child's dot.
pub(super) fn paint_tree_line(p: &mut ViewPainter, row: Rect, dot: Rect, last: bool) {
    let t = chrome::px(chrome::SIDEBAR_TREE_LINE);
    let x = row.x + chrome::px(chrome::SIDEBAR_PAD_X) + (chrome::px(chrome::SIDEBAR_DOT) - t) * 0.5;
    let mid = (row.y_top + (row.h - t) * 0.5).round();
    let down = if last { mid + t - row.y_top } else { row.h };
    p.fill_rect(Rect { x: x.round(), y_top: row.y_top, w: t, h: down }, palette::separator());
    let across = (dot.x - chrome::px(chrome::SIDEBAR_TREE_GAP) - x).max(0.0);
    p.fill_rect(Rect { x: x.round(), y_top: mid, w: across, h: t }, palette::separator());
}
