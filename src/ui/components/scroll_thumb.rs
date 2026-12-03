//! The thumb of a scrolling panel's bar, shared by every panel that
//! scrolls.  The panel works out where the thumb is and how far it has
//! faded; this draws it.  The rect is physical pixels.

use marspot_term::layout::Rect;

use crate::ui::components::panel_palette as palette;
use crate::ui::core::ViewPainter;

/// The thumb at `thumb`, a pill, at `alpha` of its colour: a bar that
/// is fading out passes less than 1.
pub fn paint(p: &mut ViewPainter, thumb: Rect, alpha: f32) {
    let mut ink = palette::scroll_thumb();
    ink[3] *= alpha;
    p.fill_rounded_rect(thumb, ink, (thumb.w * 0.5) as f32, (palette::none(), 0.0));
}
