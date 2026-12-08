//! The update hint in a window with one pane whose header says what the
//! pane shows: the hint does not fit beside that line, so the window
//! shows the plain version label, and nothing on the row overlaps.

use super::toolbar_view::{Toolbar, ToolbarSurface};
use super::toolbar_view_tests::{Frame, Stage};
use super::version_hint;
use super::view_line::ViewLine;
use crate::layout::Layout;
use crate::ui::components::density_kit::at_scale;
use std::time::Instant;

const OLD: &str = "0.23.0 (core 0.12.900)";

fn lone(stage: &Stage, (w, h): (f64, f64), scale: f64) -> Layout {
    Layout::build(w, h, crate::ui::SIDEBAR_W_LOGICAL * scale, crate::HEADER_PT * scale, 0.0, 1, 1, stage.font.cell_w, stage.font.cell_h)
        .with_chrome(scale, 1, None)
}

/// The left and right edges of every glyph in `out`.
fn spans(out: &Frame) -> Vec<(f32, f32)> {
    out.1.iter().filter(|g| g.size[0] > 0.0).map(|g| (g.origin[0], g.origin[0] + g.size[0])).collect()
}

fn falls_back_at(scale: f64) {
    at_scale(scale, || {
        let Some(mut stage) = Stage::new() else { return };
        let window = (1400.0 * scale, 900.0 * scale);
        let l = lone(&stage, window, scale);
        let cell = (stage.font.cell_w as f32, stage.font.cell_h as f32, stage.font.ascent as f32);
        let plain = Toolbar::of(&l, [false; 5], cell);
        let label_x = plain.label.expect("a window with a header has a label").0;
        let t0 = Instant::now();
        version_hint::clear();
        assert!(version_hint::hand_over(OLD, t0));

        // the same window without the line has room for the hint, so
        // what follows is the line's doing
        let free = ToolbarSurface::default().hinted(plain, &l, cell.0, t0, || None);
        assert!(free.hint.is_some(), "{scale}x: the hint does not fit even a bare header");

        let mut view = ViewLine::default();
        view.set(&format!("spg › codex gpt-5 {}  ⌘W", "fix the parser ".repeat(20)));
        let view_right = view.right(&l, cell).expect("a lone pane's header says what it shows");
        let mut surface = ToolbarSurface::default();
        let t = surface.hinted(plain, &l, cell.0, t0, || view.right(&l, cell));
        assert_eq!(t, plain, "{scale}x: the hint was put beside a line it does not fit next to");

        let mut toolbar = Frame::default();
        stage.draw(window, &mut toolbar, &mut |p| surface.frame(p, &t));
        let mut plain_frame = Frame::default();
        stage.draw(window, &mut plain_frame, &mut |p| ToolbarSurface::default().frame(p, &plain));
        assert_eq!(toolbar.1, plain_frame.1, "{scale}x: the toolbar is not drawn as the plain label");

        let mut line = Frame::default();
        stage.draw(window, &mut line, &mut |p| view.paint(p, &l));
        let line_spans = spans(&line);
        assert!(!line_spans.is_empty(), "{scale}x: the view line is not drawn");
        let (x0, x1) = line_spans.iter().fold((f32::MAX, f32::MIN), |(a, b), &(l, r)| (a.min(l), b.max(r)));
        assert!(view_right <= label_x && x1 <= label_x, "{scale}x: the line reaches {view_right} ({x1} inked), past the label at {label_x}");
        for (gl, gr) in spans(&toolbar) {
            assert!(gr <= x0 || gl >= x1, "{scale}x: a toolbar glyph at {gl}..{gr} overlaps the view line at {x0}..{x1}");
        }
        version_hint::clear();
    });
}

#[test]
fn a_hint_that_does_not_fit_beside_the_view_line_falls_back_at_1x() {
    falls_back_at(1.0);
}

#[test]
fn a_hint_that_does_not_fit_beside_the_view_line_falls_back_at_2x() {
    falls_back_at(2.0);
}
