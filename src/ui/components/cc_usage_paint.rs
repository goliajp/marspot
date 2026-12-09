//! The agent-accounts panel: how its timeline is painted.
//!
//! Everything else in the panel is its tree (`cc_usage_view`).  The
//! timeline is a plot, drawn here a part at a time — each part one
//! node of that tree — on the rects `cc_usage_layout` gives it, in the
//! terminal's font.

use std::fmt::Write;

use marspot_term::layout::Rect;

use crate::ui::components::cc_usage_layout::{Cell, Timeline};
use crate::ui::components::cc_usage_modal::{cut_to_columns, metric, timeline_range, CcUsageRender, Clock};
use crate::ui::components::panel_palette as palette;
use crate::ui::core::view::ViewPainter;
use crate::ui::strings::{self, Msg};
use crate::ui::theme::spec;

/// A line of the terminal font, vertically centred in the box
/// `top .. top + h`.
fn mono(p: &mut ViewPainter, cell: Cell, x: f64, top: f64, h: f64, s: &str, color: [f32; 4]) {
    p.text(x as f32, cell.baseline_in(top, h) as f32, s, color);
}

/// How a utilisation is doing: fine, approaching the cap, at it.
pub(crate) fn util_severity(util: f32) -> u8 {
    if util < metric::WARN_AT {
        0
    } else if util < metric::DANGER_AT {
        1
    } else {
        2
    }
}

fn fill(p: &mut ViewPainter, rect: Rect, color: [f32; 4]) {
    p.fill_rounded_rect(rect, color, spec::px(metric::BAR_RADIUS) as f32, (palette::none(), 0.0));
}

/// A usage bar: the track over the whole of `rect`, the colour over
/// the used part of it.  No reading leaves the track alone.
fn paint_bar(p: &mut ViewPainter, rect: Rect, util: Option<f32>) {
    if rect.w < metric::BAR_MIN_PX {
        return;
    }
    fill(p, rect, palette::track());
    let Some(util) = util else { return };
    let w = rect.w * (util as f64).clamp(0.0, 1.0);
    if w >= metric::BAR_MIN_PX {
        fill(p, Rect { w, ..rect }, palette::severity_color(util_severity(util)));
    }
}

/// Width of the mark that stands for a window of unknown length: its
/// reset, with nothing drawn back from it.
pub(crate) const RESET_MARK_PT: f64 = 2.0;

/// The mark of a window whose length is not known, ending at its reset:
/// coloured by its reading, the track's colour without one.
fn paint_reset_mark(p: &mut ViewPainter, rect: Rect, util: Option<f32>) {
    let w = spec::px(RESET_MARK_PT);
    let color = util.map_or(palette::track(), |u| palette::severity_color(util_severity(u)));
    fill(p, Rect { x: rect.x + rect.w - w, w, ..rect }, color);
}

/// Which part of the timeline a node of the panel's tree stands for.
/// Each is shown whole or not at all as the content scrolls, so a row
/// half out of view is left out rather than drawn across the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// The `NOW` label, and the line from it down to the first row.
    Now,
    /// One account's row: its name, its bars and their tags, and the
    /// day rules and the line of the present where they cross it.
    Row(usize),
    /// The dates under the rows.
    Axis,
}

/// The instants the plot runs between: what has to be drawn, out to
/// whole days.  That is the plot's margin, and it puts a dated rule on
/// both sides of every bar end.
pub(crate) fn plot_span(cc: &CcUsageRender) -> (f64, f64) {
    let extents = cc
        .accounts
        .iter()
        .flat_map(|a| a.windows.iter())
        .filter_map(|w| w.reset_unix.map(|r| (w.span_secs.map_or(r, |s| r - s), r)));
    let (t0, t1) = timeline_range(cc.clock.now_unix, extents);
    cc.clock.snap_to_days(t0, t1)
}

/// One part of the timeline, which shows each account's windows as
/// bars from when the window opened to when it renews, on one time
/// axis running `span`, in a panel whose content shows `view` (top
/// and bottom).  `scratch` is what each label is composed in.
pub(crate) fn paint_timeline_part(
    p: &mut ViewPainter,
    cc: &CcUsageRender,
    (t, span, view): (&Timeline, (f64, f64), (f64, f64)),
    cell: Cell,
    part: Part,
    scratch: &mut String,
) {
    let (t0, t1) = span;
    let view = Shown(view.0, view.1);
    let frac = |time: f64| (time - t0) / (t1 - t0);
    let now_x = t.x_of(frac(cc.clock.now_unix as f64));
    // the present: a solid line through every row, named above them
    let now_line = |p: &mut ViewPainter, top: f64, bottom: f64| {
        if let Some((a, b)) = view.cut(top, bottom) {
            p.fill_rounded_rect(
                Rect { x: now_x, y_top: a, w: spec::px(metric::NOW_W), h: b - a },
                palette::now(), 0.0, (palette::none(), 0.0),
            );
        }
    };
    match part {
        Part::Now => {
            now_line(p, t.now_top + cell.h, t.rows_top);
            let label = strings::t(Msg::TimelineNow);
            let w = cell.text_w(label);
            let x = (now_x - w * 0.5).clamp(t.left, (t.right - w).max(t.left));
            view.mono(p, cell, x, (t.now_top, cell.h), label, palette::now());
        }
        Part::Row(row) => {
            let Some(a) = cc.accounts.get(row) else { return };
            let (top, bottom) = (t.row_top(row), t.row_top(row) + t.row_h);
            paint_day_rules(p, t, (cell, &cc.clock), span, (row, view));
            scratch.clear();
            scratch.push_str(&a.name);
            cut_to_columns(scratch, t.name_cols);
            view.mono(p, cell, t.left, (top, t.row_h), scratch, palette::fg());
            for (idx, w) in a.windows.iter().enumerate() {
                // No reset means no extent: the card still names the
                // window, but there is nothing here to draw it against.
                let Some(reset) = w.reset_unix else { continue };
                // A window of unknown length has no start: drawing it a
                // week (or any guessed length) long would state one, so
                // only its reset is marked.
                let end = reset as f64;
                let start = w.span_secs.map_or(end, |s| (reset - s) as f64);
                // The track is the window's whole extent; the colour
                // covers the used part of it.  Whole or not at all, as
                // a card's bars are.
                let bar = t.bar(row, idx, a.windows.len(), cell.h, frac(start), frac(end));
                if view.holds(bar.y_top, bar.h) {
                    match w.span_secs {
                        Some(_) => paint_bar(p, bar, w.util),
                        None => paint_reset_mark(p, bar, w.util),
                    }
                }
                scratch.clear();
                w.write_tag(scratch);
                let x = t.cut_tag(scratch, bar.x + bar.w, cell.w);
                view.mono(p, cell, x, (bar.y_top, bar.h), scratch, palette::fg_sec());
            }
            now_line(p, top, bottom);
        }
        Part::Axis => paint_dates(p, cc, (t, view), cell, span, scratch),
    }
}

/// The band of the window the panel's content shows, top and bottom.
/// A part of the timeline half in it is drawn, as a card half in it
/// is: its lines cut at the band's edges, each line of text and each
/// bar shown whole or not at all, as glyphs and rounded bars cannot
/// be cut.
#[derive(Debug, Clone, Copy)]
struct Shown(f64, f64);

impl Shown {
    fn holds(&self, top: f64, h: f64) -> bool {
        top >= self.0 - 1e-6 && top + h <= self.1 + 1e-6
    }

    /// `top .. bottom` cut to the band, `None` when none of it is in.
    fn cut(&self, top: f64, bottom: f64) -> Option<(f64, f64)> {
        let (a, b) = (top.max(self.0), bottom.min(self.1));
        (b > a).then_some((a, b))
    }

    /// [`mono`] for a line whole in the band.
    fn mono(&self, p: &mut ViewPainter, cell: Cell, x: f64, (top, h): (f64, f64), s: &str, color: [f32; 4]) {
        if self.holds(top + (h - cell.h) * 0.5, cell.h) {
            mono(p, cell, x, top, h, s, color);
        }
    }
}

/// A dashed rule up through the rows at every midnight: the dashes
/// that start in `row`, in the one rhythm that starts at the first
/// row, so rows drawn one at a time make whole rules.  A dash that
/// comes down from a row not drawn at all (one scrolled wholly out of
/// view) is drawn from the top of the view, and every dash is cut at
/// the view's edges.
///
/// The rules carry each date up into the plot, so a bar's end is read
/// against a date in place.  Dashed and faint because they are
/// reference: the one line that has to stay solid is the present.
fn paint_day_rules(p: &mut ViewPainter, t: &Timeline, (cell, clock): (Cell, &Clock), (t0, t1): (f64, f64), (row, view): (usize, Shown)) {
    let dash = cell.h * metric::GRID_DASH_CELLS;
    let pitch = dash + cell.h * metric::GRID_GAP_CELLS;
    // the first dash starting at or below `y`, counted the same way for
    // every row so that each dash has exactly one
    let first_at = |y: f64| ((y - t.rows_top) / pitch - 1e-9).ceil().max(0.0) as usize;
    let top = t.row_top(row);
    // as the tree finds it: a row with any of it in view is drawn
    let above_drawn = row == 0 || view.cut(t.row_top(row - 1), top).is_some();
    let from = first_at(if above_drawn { top } else { top - dash });
    let to = first_at(t.row_top(row + 1));
    let mut day = t0 as i64;
    while day as f64 <= t1 {
        let x = t.x_of((day as f64 - t0) / (t1 - t0));
        for k in from..to {
            let y = t.rows_top + k as f64 * pitch;
            if let Some((a, b)) = view.cut(y, (y + dash).min(t.rows_bottom())) {
                p.fill_rounded_rect(
                    Rect { x, y_top: a, w: metric::DAY_RULE_PX, h: b - a },
                    palette::grid(), 0.0, (palette::none(), 0.0),
                );
            }
        }
        day = clock.next_day_start(day);
    }
}

/// The date under every day rule that has room for one.
fn paint_dates(p: &mut ViewPainter, cc: &CcUsageRender, (t, view): (&Timeline, Shown), cell: Cell, (t0, t1): (f64, f64), scratch: &mut String) {
    let day_w = t.plot_w * 86_400.0 / (t1 - t0);
    let stride = Timeline::axis_stride(day_w, cell.w);
    // The range starts and ends on midnights, so the first rule is its
    // start and the last its end.
    let mut day = t0 as i64;
    let mut nth = 0usize;
    while day as f64 <= t1 {
        if nth.is_multiple_of(stride) {
            let x = t.x_of((day as f64 - t0) / (t1 - t0));
            let (month, d) = cc.clock.month_day(day);
            scratch.clear();
            let _ = write!(scratch, "{month}/{d}");
            // A date that would cross the card's padding is left out.
            if let Some(lx) = t.centred_label_x(x, cell.text_w(scratch)) {
                view.mono(p, cell, lx, (t.axis_top, cell.h), scratch, palette::fg_muted());
            }
        }
        day = cc.clock.next_day_start(day);
        nth += 1;
    }
}
