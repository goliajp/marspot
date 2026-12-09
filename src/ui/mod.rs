//! Multi-pane UI primitives shared by the two front-ends that drive
//! the full marspot experience: the standalone `marspot` binary
//! (AppKit window, src/main.rs) and `marspot-core` (renders into the
//! shell's IOSurface, input arrives over the control socket).  Both
//! own the same conceptual state — panes, focus, layout mode,
//! sidebar, selection — so the shapes and the tricky pure logic
//! (selection projection / serialisation, scroll math) live here;
//! each front-end keeps only its event plumbing.

/// F3+1.8 — marspot UI kit, organised in three tiers:
///
///   `core/`    — foundation primitives every UI reaches for first
///                (the `View` overlay surface, painter, backdrop)
///   `system/`  — platform-specific chrome
///                (`system::macos::icons`)
///   `components/` — composite widgets built on top of core + system
///                (table, scroll view, modal frame, search
///                overlay, …)
///
/// Scene-private rendering (e.g. the Process Monitor's body row layout)
/// lives next to its scene code in `marspot-core`; the UI kit is for
/// the pieces a second scene would also want.
pub mod core;
pub mod system;
pub mod components;
pub mod strings;
pub mod theme;
pub mod tree;
mod units;
pub use units::Units;

use crate::pane::Pane;
use crate::render::SelectionView;

// F3+3.0 — `LayoutMode` + `PICKER_LAYOUTS` removed.  The grid shape
// is now a free `(cols, rows)` carried in CoreState; the user picks
// it via the `LayoutModal` (toolbar layout button → modal).  Cell
// total = cols × rows; when N sessions < cells extra cells render
// as empty placeholders; when N > cells extras stay alive in the
// sidebar without a main-area cell (unchanged from earlier behaviour).

pub const SIDEBAR_W_LOGICAL: f64 = 224.0;

/// Per-cell title strip height in **logical points** — the band at
/// the top of every 9-grid cell that shows the session label and a
/// SEAM hairline below.  Layout reserves it inside the cell rect;
/// the renderer paints title text + bottom seam.  Tuned to fit one
/// 12-pt monospace line plus 6 pt of breathing room.
pub const CELL_TITLE_PT: f64 = 22.0;

/// Sidebar label cap — at the default 200-pt sidebar and terminal
/// font, 18 cells fit between the status dot and the row's close
/// button (`theme::spec::chrome`).  Anything longer is truncated with
/// `...` (three ASCII dots — same monospace cell width as the rest of
/// the label, plays nicer with the user's preference than `…`).  A
/// pane's code (`#3381`) is never cut: the name in front of it is.  The
/// sidebar cuts whatever still does not fit, without a mark.
pub const MAX_SIDEBAR_LABEL_CHARS: usize = 18;

/// Hard cap on how many sessions marspot permits at once.
///
/// Worked out from the `LayoutModal`'s `GRID_MAX²` (9×9 = 81) — the
/// modal won't offer a shape past this, and the sidebar `[+]` is
/// disabled past it.  Pre-F3+3.0 this was 9 (locked to the fixed
/// Nine grid), then 36 when the grid capped at 6×6.
///
/// It is a **ceiling on live sessions**, not a target: a grid is
/// slots, and empty seats cost nothing.  Reaching it means 81
/// `marspot-session` processes, which is a lot of PTYs — the cap
/// exists so the number is chosen rather than stumbled into.
pub const SESSION_COUNT_HARD_CAP: usize = components::layout_modal::GRID_MAX * components::layout_modal::GRID_MAX;

/// `"1"` … `"81"`, so a pane's number costs nothing to name.
///
/// `render_inner` built these with `(1..=n).map(|n| n.to_string())` every
/// frame for every window -- a `Vec` and one `String` per pane, for text
/// that never changes. The hot-path rule says a frame allocates nothing,
/// and a number from a fixed range is the easiest kind of nothing.
pub const PANE_NUMBER_LABELS: [&str; SESSION_COUNT_HARD_CAP] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30",
    "31", "32", "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44",
    "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58",
    "59", "60", "61", "62", "63", "64", "65", "66", "67", "68", "69", "70", "71", "72",
    "73", "74", "75", "76", "77", "78", "79", "80", "81",
];

/// Truncate a sidebar label to at most `max_chars` total characters,
/// replacing the dropped tail with three ASCII dots.  Counts
/// Unicode scalars, not bytes, so multi-byte characters survive
/// uniformly.  Reserves three trailing slots for `...`.
pub fn truncate_for_sidebar(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    // of two panes with one name the code is the only difference, so
    // the dots go before it
    let code = s.rsplit_once('#').map(|(_, c)| c).filter(|c| c.len() == 4 && c.bytes().all(|b| b.is_ascii_digit()));
    let tail = code.map(|c| format!("#{c}")).unwrap_or_default();
    let head: String = s.chars().take(max_chars - 3 - tail.len()).collect();
    format!("{head}...{tail}")
}

/// Live text selection inside one session's grid.  Column is the
/// grid column index; `abs` is "rows up from the current live grid's
/// bottom" — 0 = live bottom row, `rows-1` = live top row, then
/// `rows..=rows+scrollback_len-1` walks scrollback from newest to
/// oldest.  This anchors the selection to *content* (modulo PTY churn,
/// which shifts content into scrollback as new lines come in) instead
/// of to the *viewport*, so scrolling preserves the selection and the
/// user can extend it across the viewport edge into scrollback.
/// `anchor` is where the drag started, `focus` is the current cursor
/// position; serialise/render normalise so the pair always reads
/// top-left → bottom-right.  `mode` is sticky for the duration of one
/// drag (locked at mouse_down based on the Option modifier).
#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub session_idx: usize,
    pub anchor: (u16, u32),
    pub focus: (u16, u32),
    pub mode: SelectionMode,
}

/// Linewise: cross-row drags take the first row from `anchor.col` to
/// the end, middle rows entirely, the last row from start to
/// `focus.col` — the iTerm2 / Terminal.app default, ideal for prose.
/// Blockwise: each row is sliced to `[min(anchor.col, focus.col),
/// max(...)]`, so the user can carve out a rectangle inside multi-
/// column output (ls, top, htop) without dragging the column-aligned
/// padding along with it.  Triggered by Option+drag at mouse_down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMode {
    Linewise,
    Blockwise,
}

/// The display's backing scale, as everything marspot draws must use it.
///
/// **The rule.** Every pixel number in this program was tuned by eye
/// on a display whose `backingScaleFactor` is 1 — so every one of them
/// is a *logical point*, and the physical size it should occupy is
/// `that number × this`.  Terminal cell, panel text, menu rows, modal
/// padding: all of it, one multiplier.
///
/// At 1 that is the identity, which is why adopting the rule changed
/// nothing on the display it was tuned on (verified: the panel
/// snapshots came out byte-identical).  At 2 — any retina Mac —
/// everything doubles **together**, which is the point: the previous
/// arrangement doubled the boxes and left their contents alone.
///
/// Measured 2026-08-11, one menu at both scales before the rule:
///
/// | | scale 1 | scale 2 |
/// |---|---|---|
/// | menu box | 180 × 184 px | 356 × 368 px |
/// | row pitch | 26 px | 52 px |
/// | **label ink** | **12 px** | **12 px** |
///
/// One value for the process, not one per window: the renderer keeps a
/// single `FontCache` and a single terminal cell size, so two windows
/// on displays of different densities are already outside what this
/// architecture expresses.  Set it before the renderer is built.
///
/// The value is kept by the layout (`marspot_term::layout::density`),
/// which sizes the window with it; this is the same number under the
/// name the interface uses.
///
/// Physical pixels per window unit.
pub fn chrome_scale() -> f64 {
    marspot_term::layout::density()
}

/// Physical pixels per point of a panel and of interface text: two
/// window units.  At scale 1 this is the 2 that panels were drawn at
/// before the display's scale was taken into account.
pub fn px_per_pt() -> f64 {
    2.0 * chrome_scale()
}

/// Adopt the display's backing scale.  Ignores nonsense (0, negative,
/// NaN) rather than letting it reach the layout — a bad scale there
/// collapses every rect in the app to nothing.
pub fn set_chrome_scale(scale: f64) {
    if scale.is_finite() && (0.5..=4.0).contains(&scale) {
        marspot_term::layout::set_density(scale);
        // the first thing the process learns about its display, and so
        // the earliest the chrome's icons can be got ready for it
        system::macos::icons::warm();
    }
}

/// Scroll prefs: direction from the environment, speed from the
/// settings file.
///
///   MARSPOT_SCROLL_INVERT=1   flip direction (read once — it names
///                             the machine, and machines do not change
///                             which way their mouse works mid-run)
///   MARSPOT_SCROLL_FACTOR=<f> multiplier; overrides the setting
///
/// The factor is read **per gesture** rather than cached, which is
/// what lets the settings panel change it with the wheel already under
/// the user's finger.  A wheel event is not a hot path; a lock here
/// costs nothing measurable.
pub fn scroll_config() -> (bool, f64) {
    use std::sync::OnceLock;
    static INVERT: OnceLock<bool> = OnceLock::new();
    static ENV_FACTOR: OnceLock<Option<f64>> = OnceLock::new();
    let invert = *INVERT.get_or_init(|| {
        std::env::var("MARSPOT_SCROLL_INVERT")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    });
    let env_factor = *ENV_FACTOR.get_or_init(|| {
        std::env::var("MARSPOT_SCROLL_FACTOR")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|f| *f > 0.0 && *f < 100.0)
    });
    let factor = env_factor.unwrap_or_else(|| crate::settings::get().scroll_factor as f64);
    (invert, factor)
}

/// A wheel or trackpad delta as rows of content under the given
/// `(invert, factor)` from [`scroll_config`].  Positive is toward the
/// older end: a pane's history, the top of a panel.  AppKit's delta
/// already follows the user's natural-scroll preference, so with it on
/// or off the content moves as it does in native macOS apps.
///
/// Panes and panels both convert through this one function, so the
/// user's direction and speed come out the same over either.  A
/// trackpad's delta is pixels; a wheel's is lines of three rows.
pub fn wheel_rows(dy_phys: f64, precise: bool, cell_h: f64, (invert, factor): (bool, f64)) -> f64 {
    let sign: f64 = if invert { -1.0 } else { 1.0 };
    let rows = if precise { dy_phys / cell_h } else { dy_phys * 3.0 };
    sign * factor * rows
}

/// Wheel/trackpad delta → signed line count for `apply_scroll_lines`.
/// Returns 0 when the gesture is below half a line (caller skips the
/// redraw).
pub fn scroll_lines(dy_phys: f64, precise: bool, cell_h: f64) -> i32 {
    let lines_f = wheel_rows(dy_phys, precise, cell_h, scroll_config());
    if lines_f.abs() < 0.5 {
        0
    } else {
        lines_f as i32
    }
}

/// Project a content-anchored `Selection` into viewport coordinates
/// for the renderer.  Coords are abs (rows up from this pane's
/// current live bottom); project to viewport rows using this pane's
/// view_offset, clip to the visible band, and only return Some when
/// at least one row lands on screen.  This is what makes scrolling
/// preserve the selection visual: as view_offset changes the painted
/// rows shift in lockstep with the content under them.
pub fn selection_view_for_pane(
    pane: &Pane,
    sel: &Selection,
    pane_idx: usize,
) -> Option<SelectionView> {
    if sel.session_idx != pane_idx {
        return None;
    }
    let pane_vo = pane.view_offset() as i64;
    // `grid()` (not `terminal().grid()`) so this works for L3 panes too:
    // their mirror is the window L3 published at `view_offset()`, so the
    // abs→viewport mapping below lines up with what's on screen.
    let g_rows = pane.session().grid().rows() as i64;
    let last = g_rows - 1;
    let abs_to_vp = |abs: u32| -> i64 {
        // vp = (rows-1) + vo - abs
        last + pane_vo - abs as i64
    };
    let a_vp = abs_to_vp(sel.anchor.1);
    let f_vp = abs_to_vp(sel.focus.1);
    // Both ends above viewport (vp < 0) or both below (vp > last)
    // → nothing on screen.
    if (a_vp < 0 && f_vp < 0) || (a_vp > last && f_vp > last) {
        return None;
    }
    // Clip each end to the visible band.  For linewise selections, a
    // vp clamped past the top also forces col to the left edge (and
    // past bottom to the right edge), so the painted band extends
    // visually to "the rest of the visible area".  Blockwise must
    // keep the col unchanged — the rectangle's width is defined by
    // the anchor/focus cols regardless of which rows are currently
    // on-screen.
    let blockwise = sel.mode == SelectionMode::Blockwise;
    let max_col_clamp = pane.session().grid().cols().saturating_sub(1);
    let clip = |col: u16, vp: i64| -> (u16, u16) {
        if vp < 0 {
            (if blockwise { col } else { 0 }, 0)
        } else if vp > last {
            (
                if blockwise { col } else { max_col_clamp },
                last as u16,
            )
        } else {
            (col, vp as u16)
        }
    };
    Some(SelectionView {
        anchor: clip(sel.anchor.0, a_vp),
        focus: clip(sel.focus.0, f_vp),
        blockwise,
    })
}

/// Serialise the selected text out of the pane's grid.  Returns
/// `None` when the selection resolves to nothing (empty grid, or
/// all-blank rows).  Trailing whitespace on each row is dropped so a
/// selection that overshoots the line's text doesn't carry a run of
/// spaces; multi-row selections join with `\n`.
/// Serialise an in-process pane's selection to clipboard text.  Delegates
/// to the pure `grid_selection_text` (shared with the L3 session process,
/// which answers L2's `GetSelectionText` over the wire with the same
/// logic).  L3-backed panes have no in-process scrollback to read here —
/// the container requests their text from the session process instead, so
/// this must not be called for them.
pub fn selection_text(pane: &Pane, sel: &Selection) -> Option<String> {
    debug_assert!(
        !pane.is_l3(),
        "selection_text on an L3 pane — request from the session process instead"
    );
    crate::render::grid_selection_text(
        pane.session().grid(),
        sel.anchor,
        sel.focus,
        sel.mode == SelectionMode::Blockwise,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inversion and speed act on a panel exactly as on a pane, for a
    /// trackpad's pixels and a wheel's lines: the panel's content goes
    /// the way a pane's does and as many rows.
    #[test]
    fn a_panel_scrolls_as_a_pane_under_every_inversion_and_speed() {
        use crate::ui::components::scroll_view::wheel_px;
        let cell_h = 16.0;
        for invert in [false, true] {
            for factor in [0.5, 1.0, 2.5] {
                for (dy, precise) in [(48.0, true), (-48.0, true), (2.0, false), (-1.0, false)] {
                    let cfg = (invert, factor);
                    let rows = wheel_rows(dy, precise, cell_h, cfg);
                    let base = wheel_rows(dy, precise, cell_h, (false, 1.0));
                    assert_eq!(rows, if invert { -factor } else { factor } * base);
                    // a pane toward its history (rows > 0) shows what is
                    // above; a panel then pulls its content down
                    let px = wheel_px(dy, precise, cell_h, cfg);
                    assert!(rows != 0.0 && px.signum() == -rows.signum(), "{cfg:?} {dy} {precise}");
                    assert!((px.abs() - rows.abs() * cell_h).abs() < 1e-9, "{cfg:?} {dy} {precise}");
                }
            }
        }
        // a notch of a mouse wheel is three rows, a trackpad's pixels are pixels
        assert_eq!(wheel_px(-1.0, false, cell_h, (false, 1.0)), 3.0 * cell_h);
        assert_eq!(wheel_px(-5.0, true, cell_h, (false, 1.0)), 5.0);
        assert_eq!(wheel_px(-5.0, true, cell_h, (true, 2.0)), -10.0);
    }

    /// Panes that share a long name differ only in their codes, and
    /// each code is whole in the sidebar.
    #[test]
    fn a_shared_long_name_keeps_each_code_in_the_sidebar() {
        let panes = [
            crate::pane_name::PaneRef { sid: 1, cwd: "/w/golia-claude-configs".into(), code: Some(1024), shadow: false, name: None },
            crate::pane_name::PaneRef { sid: 2, cwd: "/x/golia-claude-configs".into(), code: Some(9906), shadow: false, name: None },
            crate::pane_name::PaneRef { sid: 3, cwd: "/w/marspot".into(), code: Some(3381), shadow: false, name: None },
        ];
        let labels: Vec<String> = crate::pane_name::assign(&panes).into_iter().map(|(_, n)| truncate_for_sidebar(&n, MAX_SIDEBAR_LABEL_CHARS)).collect();
        assert_eq!(labels, ["golia-clau...#1024", "golia-clau...#9906", "marspot"]);
        assert!(labels.iter().all(|l| l.chars().count() <= MAX_SIDEBAR_LABEL_CHARS));
        // a short shared name is drawn whole, and a long name with no
        // code is cut at its end as before
        assert_eq!(truncate_for_sidebar("spg#1024", MAX_SIDEBAR_LABEL_CHARS), "spg#1024");
        assert_eq!(truncate_for_sidebar("golia-claude-configs", MAX_SIDEBAR_LABEL_CHARS), "golia-claude-co...");
        assert_eq!(truncate_for_sidebar("a-very-long-name#12", MAX_SIDEBAR_LABEL_CHARS), "a-very-long-nam...");
    }
}
