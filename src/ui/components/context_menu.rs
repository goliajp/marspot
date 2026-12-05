//! The context menu's rows and where it stands.
//!
//! A menu is as wide as its longest row asks, opens down and to the
//! right of the point it was asked for, flips to the other side of
//! that point on an axis where it would leave the window, and never
//! covers the title strip.  What is in it and how it is drawn are
//! `context_menu_view`'s.

use marspot_term::layout::Rect;

/// One row in the menu.  `Divider` rows render as a single thin line
/// separator and ignore clicks; `enabled = false` rows render greyed
/// out and ignore clicks too.
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub label: String,
    /// Right-aligned hint (typically a keyboard shortcut like
    /// `⌘C`).  Empty string = no hint.
    pub shortcut_hint: String,
    pub enabled: bool,
    pub divider: bool,
    preview: bool,
    /// Opaque integer the caller assigns to identify this row.  The
    /// component itself doesn't interpret it — `hit_test` returns the
    /// row index, and the caller maps `items[idx].action_tag` to an
    /// `Action` enum it owns.
    pub action_tag: u32,
    /// The rows of the menu this row opens beside it; empty for a row
    /// that acts.  A row of such a menu opens none.
    pub submenu: Vec<MenuItem>,
    /// Said beside a disabled row while the pointer is on it: why it is
    /// off.  Empty: nothing is said.
    pub tooltip: String,
}

impl MenuItem {
    pub fn entry(label: &str, action_tag: u32) -> Self {
        Self {
            label: label.to_string(),
            shortcut_hint: String::new(),
            enabled: true,
            divider: false,
            preview: false,
            action_tag,
            submenu: Vec::new(),
            tooltip: String::new(),
        }
    }
    /// An informational header row that can yield space to the menu's actions.
    pub fn preview(label: &str) -> Self {
        Self { preview: true, ..Self::entry(label, 0).disabled() }
    }
    pub(super) fn is_preview(&self) -> bool {
        self.preview
    }
    pub fn with_shortcut(mut self, hint: &str) -> Self {
        self.shortcut_hint = hint.to_string();
        self
    }
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
    pub fn divider() -> Self {
        Self {
            label: String::new(),
            shortcut_hint: String::new(),
            enabled: false,
            divider: true,
            preview: false,
            action_tag: 0,
            submenu: Vec::new(),
            tooltip: String::new(),
        }
    }
    /// A row that opens `rows` beside it.
    pub fn with_submenu(mut self, rows: Vec<MenuItem>) -> Self {
        self.submenu = rows;
        self
    }
    /// A row that is off, saying `why` while the pointer is on it.
    pub fn disabled_because(mut self, why: &str) -> Self {
        self.enabled = false;
        self.tooltip = why.to_string();
        self
    }
    /// Whether the row opens a menu of its own.
    pub fn opens(&self) -> bool {
        self.enabled && !self.submenu.is_empty()
    }
}

/// A menu made of `groups`: a divider only between two groups that both
/// have rows, so none opens or ends a menu and no two meet.  Every menu
/// is put together here.
pub fn grouped<G: IntoIterator<Item = MenuItem>>(groups: impl IntoIterator<Item = G>) -> Vec<MenuItem> {
    let mut out: Vec<MenuItem> = Vec::new();
    for g in groups {
        let mut rows = g.into_iter().filter(|it| !it.divider).peekable();
        if rows.peek().is_none() {
            continue;
        }
        if !out.is_empty() {
            out.push(MenuItem::divider());
        }
        out.extend(rows);
    }
    out
}

/// `items` neither opens nor ends with a divider, and no two meet.
pub fn dividers_sound(items: &[MenuItem]) -> bool {
    items.first().is_none_or(|i| !i.divider)
        && items.last().is_none_or(|i| !i.divider)
        && items.windows(2).all(|w| !(w[0].divider && w[1].divider))
}

/// What a press lands on: a row that acts, the menu where nothing acts
/// (a divider, a disabled row, its padding), or the window outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuHit {
    Item(usize),
    /// A row of the menu opened beside row `.0`.
    SubItem(usize, usize),
    Frame,
    Outside,
}

/// The menu's frame and each row's rectangle, worked out by plain
/// arithmetic: what the tree's layout is held to.  Nothing draws or
/// hit-tests from it.
pub struct ContextMenu {
    pub frame: Rect,
    pub item_rects: Vec<Rect>,
}

// The menu's sizes are the spec's points, here in window units (two to
// the point): multiplied by `scale` in `layout` so the menu stays the
// same physical size at every display density.
use crate::ui::theme::spec::chrome;
const DIVIDER_H_LOGICAL: f64 = 2.0 * chrome::MENU_DIVIDER_H;
const MENU_MAX_W_LOGICAL: f64 = 2.0 * chrome::MENU_MAX_W;
const MENU_MIN_W_LOGICAL: f64 = 2.0 * chrome::MENU_MIN_W;
const SIDE_PAD_LOGICAL: f64 = 2.0 * chrome::MENU_PAD_X;
const TOP_PAD_LOGICAL: f64 = 2.0 * chrome::MENU_PAD_Y;
const BOT_PAD_LOGICAL: f64 = 2.0 * chrome::MENU_PAD_Y;
const ROW_H_LOGICAL: f64 = 2.0 * chrome::MENU_ROW_H;
/// Margin from anchor point to menu edge — keeps the menu from
/// covering the exact pixel under the cursor.
const ANCHOR_OFFSET_LOGICAL: f64 = 2.0;
/// Nominal row-text width for geometry callers without a font cache.
pub(super) fn label_w(s: &str) -> f64 {
    crate::ui::core::text_fit::cells(s) as f64
        * crate::ui::theme::PanelText::Item.pt()
        * 0.52
        * crate::ui::core::ViewPainter::px_per_pt()
}

impl ContextMenu {
    /// Layout a menu anchored at `(anchor_x, anchor_y)` in physical
    /// pixels.  The menu prefers to extend down-right; if it would
    /// overflow the window edge it flips up / left for that axis.
    /// Always stays fully inside the window content area.
    ///
    /// `items` is the caller-built list.  `top_obstruction` carries
    /// the title-strip-y-bottom so the menu never covers the
    /// always-on-top title strip (mirrors `LayoutModal`'s
    /// `top_obstruction` arg).
    pub fn layout(
        window_w: f64,
        window_h: f64,
        scale: f64,
        anchor_x: f64,
        anchor_y: f64,
        top_obstruction: f64,
        items: &[MenuItem],
    ) -> Self {
        let frame = frame_of(window_w, window_h, scale, anchor_x, anchor_y, top_obstruction, items);
        let mut item_rects = Vec::with_capacity(items.len());
        rows_into(frame, scale, items, &mut item_rects);
        Self { frame, item_rects }
    }
}

/// Each row's rectangle in a menu of `items` standing at `frame`, into
/// `out`, which is emptied first.  Full width: the row's own horizontal
/// padding is inside it, and the rect is what a hover band is drawn to.
pub(crate) fn rows_into(frame: Rect, scale: f64, items: &[MenuItem], out: &mut Vec<Rect>) {
    out.clear();
    for (i, rect) in visible_rows(frame, scale, items) {
        // hidden preview rows cannot be pointed at, but action indices
        // still name their items in the original menu
        out.resize(i, Rect::ZERO);
        out.push(rect);
    }
}

pub(super) fn visible_rows(frame: Rect, scale: f64, items: &[MenuItem]) -> impl Iterator<Item = (usize, Rect)> {
    let mut room = frame.h - (TOP_PAD_LOGICAL + BOT_PAD_LOGICAL) * scale;
    let rows_h: f64 = items.iter().map(|it| row_h(it, scale)).sum();
    let preview = items.iter().take_while(|it| it.is_preview()).count();
    // reserve room for actions before filling it with the tail of the preview
    let missing = (rows_h - room - 1e-6).max(0.0);
    let skip = ((missing / (ROW_H_LOGICAL * scale)).ceil() as usize).min(preview);
    items.iter().enumerate().skip(skip).scan(frame.y_top + TOP_PAD_LOGICAL * scale, move |y_top, (i, it)| {
        let h = row_h(it, scale);
        if h > room + 1e-6 {
            return None;
        }
        let row = Rect { y_top: *y_top, h, ..frame };
        *y_top += h;
        room -= h;
        Some((i, row))
    })
}

fn row_h(item: &MenuItem, scale: f64) -> f64 {
    (if item.divider { DIVIDER_H_LOGICAL } else { ROW_H_LOGICAL }) * scale
}

/// Where a menu of `items` anchored at `(anchor_x, anchor_y)` stands
/// and how large it is, device pixels.  `top_obstruction` is the y it
/// must stay under.
pub fn frame_of(
    window_w: f64,
    window_h: f64,
    scale: f64,
    anchor_x: f64,
    anchor_y: f64,
    top_obstruction: f64,
    items: &[MenuItem],
) -> Rect {
    let widest = items.iter().filter(|it| !it.divider).map(|it| {
        label_w(&it.label)
            + if it.shortcut_hint.is_empty() { 0.0 } else { label_w(&it.shortcut_hint) + SIDE_PAD_LOGICAL * scale }
    }).fold(0.0, f64::max);
    frame_with_text(window_w, window_h, scale, (anchor_x, anchor_y), top_obstruction, items, widest)
}

/// Position a frame using the widest row's measured text and shortcut.
pub(super) fn frame_with_text(
    window_w: f64,
    window_h: f64,
    scale: f64,
    (anchor_x, anchor_y): (f64, f64),
    top_obstruction: f64,
    items: &[MenuItem],
    text_w: f64,
) -> Rect {
    let side_pad = SIDE_PAD_LOGICAL * scale;
    let top_pad = TOP_PAD_LOGICAL * scale;
    let bot_pad = BOT_PAD_LOGICAL * scale;
    let anchor_offset = ANCHOR_OFFSET_LOGICAL * scale;
    let min_w = MENU_MIN_W_LOGICAL * scale;
    let max_w = window_w.max(0.0).min(MENU_MAX_W_LOGICAL * scale);
    let menu_w = (text_w + 2.0 * side_pad).max(min_w).min(max_w);
    let rows_h: f64 = items.iter().map(|it| row_h(it, scale)).sum();
    let menu_h = (rows_h + top_pad + bot_pad).min((window_h - top_obstruction).max(0.0));

    // Anchor + axis flip + window clamp.
    let mut x = anchor_x + anchor_offset;
    if x + menu_w > window_w {
        // Try flipping to the left of the cursor.
        let flipped = anchor_x - anchor_offset - menu_w;
        if flipped >= 0.0 {
            x = flipped;
        } else {
            // Neither side fits cleanly: clamp to right edge.
            x = (window_w - menu_w).max(0.0);
        }
    }
    let mut y = anchor_y + anchor_offset;
    if y + menu_h > window_h {
        let flipped = anchor_y - anchor_offset - menu_h;
        if flipped >= top_obstruction {
            y = flipped;
        } else {
            y = (window_h - menu_h).max(top_obstruction);
        }
    }
    if y < top_obstruction {
        y = top_obstruction;
    }
    Rect { x, y_top: y, w: menu_w, h: menu_h }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<MenuItem> {
        vec![
            MenuItem::entry("Copy", 1).with_shortcut("⌘C"),
            MenuItem::entry("Paste", 2).with_shortcut("⌘V"),
            MenuItem::divider(),
            MenuItem::entry("Clear scrollback", 3),
            MenuItem::entry("Close pane", 4),
        ]
    }

    /// Empty groups vanish and dividers stand only between rows.
    #[test]
    fn grouped_puts_dividers_only_between_groups_with_rows() {
        let row = |t| MenuItem::entry("x", t);
        let m = grouped([vec![], vec![row(1)], vec![], vec![MenuItem::divider()], vec![row(2), row(3)], vec![]]);
        assert_eq!(m.iter().map(|i| if i.divider { 0 } else { i.action_tag }).collect::<Vec<_>>(), [1, 0, 2, 3]);
        assert!(dividers_sound(&m));
        assert!(grouped(Vec::<Vec<MenuItem>>::new()).is_empty());
        assert!(!dividers_sound(&[MenuItem::divider(), row(1)]));
        assert!(!dividers_sound(&[row(1), MenuItem::divider()]));
        assert!(!dividers_sound(&[row(1), MenuItem::divider(), MenuItem::divider(), row(2)]));
    }

    #[test]
    fn menu_fits_inside_window_when_anchored_near_corner() {
        let items = sample_items();
        let m = ContextMenu::layout(1920.0, 1080.0, 1.0, 1900.0, 1070.0, 0.0, &items);
        assert!(m.frame.x >= 0.0);
        assert!(m.frame.y_top >= 0.0);
        assert!(m.frame.x + m.frame.w <= 1920.0 + 0.5);
        assert!(m.frame.y_top + m.frame.h <= 1080.0 + 0.5);
    }

    #[test]
    fn menu_respects_top_obstruction() {
        let items = sample_items();
        // Anchor near the top of the window with a 60 pt strip
        // reservation — menu must not cover the strip.
        let m = ContextMenu::layout(1920.0, 1080.0, 1.0, 100.0, 0.0, 60.0, &items);
        assert!(m.frame.y_top >= 60.0);
    }

    /// The menu holds its own rows, and its labels fit, at **both**
    /// densities.
    ///
    /// This one has a foot in each unit by construction: the box is
    /// `logical × scale`, the labels are drawn at `pt × px_per_pt` —
    /// which is what put the labels outside the menu on a display
    /// whose scale is 1 (2026-08-11).  Both are exercised here.
    #[test]
    fn the_menu_holds_its_rows_and_labels_at_every_density() {
        for scale in [1.0f64, 2.0] {
            crate::ui::set_chrome_scale(scale);
            let items = sample_items();
            for (w, h) in [(2160.0 * scale, 1300.0 * scale), (700.0, 500.0)] {
                for (ax, ay) in [(10.0, 10.0), (w - 20.0, h - 20.0), (w * 0.5, h * 0.5)] {
                    let m = ContextMenu::layout(w, h, scale, ax, ay, 0.0, &items);
                    let f = m.frame;
                    assert!(
                        f.x >= -1e-6 && f.y_top >= -1e-6
                            && f.x + f.w <= w + 1e-6 && f.y_top + f.h <= h + 1e-6,
                        "scale {scale} @{ax},{ay}: menu escapes the window",
                    );
                    for (i, r) in m.item_rects.iter().enumerate() {
                        assert!(
                            r.y_top >= f.y_top - 1e-6
                                && r.y_top + r.h <= f.y_top + f.h + 1e-6,
                            "scale {scale}: row {i} outside the menu",
                        );
                    }
                    // The widest label plus its padding has to fit the
                    // frame the estimate produced.
                    let widest = items
                        .iter()
                        .filter(|i| !i.divider)
                        .map(|i| i.label.chars().count())
                        .max()
                        .unwrap_or(0) as f64
                        * label_w("x");
                    assert!(
                        widest <= f.w + 1e-6,
                        "scale {scale}: {widest:.0}px of label in a {:.0}px menu",
                        f.w,
                    );
                }
            }
        }
        crate::ui::set_chrome_scale(1.0);
    }

    #[test]
    fn width_grows_with_longest_label() {
        let mut items = sample_items();
        items[0].label = "x".repeat(200);
        let m = ContextMenu::layout(1920.0, 1080.0, 1.0, 200.0, 200.0, 0.0, &items);
        // Wide label hits the MENU_MAX_W cap.
        assert!((m.frame.w - MENU_MAX_W_LOGICAL).abs() < 0.5);
    }

    /// The menu is measured in points like its labels: a row holds the
    /// same label, with the same room around it, at every scale.
    #[test]
    fn a_menu_row_is_measured_in_points_at_every_scale() {
        use crate::ui::theme::spec::{self, chrome};
        for scale in [1.0, 2.0] {
            crate::ui::components::density_kit::at_scale(scale, || {
                assert_eq!(chrome::px(1.0), 2.0 * crate::ui::chrome_scale(), "two window units to the point");
                assert_eq!(chrome::px(1.0), spec::px(1.0), "the chrome's point is the panels'");
                let m = ContextMenu::layout(4000.0, 4000.0, crate::ui::chrome_scale(), 100.0, 100.0, 0.0, &sample_items());
                assert_eq!(m.item_rects[0].h, chrome::px(chrome::MENU_ROW_H));
                // a label's capitals against the row, both in points
                let cap = spec::px(crate::ui::theme::PanelText::Item.cap());
                assert_eq!(m.item_rects[0].h / cap, chrome::MENU_ROW_H / crate::ui::theme::PanelText::Item.cap());
            });
        }
    }
}
