//! The update hint drawn in a whole window, at display scale 1 and 2:
//! its frames while it shows and after, against the frame of a window
//! that was never handed a version.

use super::chrome_snapshot_tests::{pane, scene_rgba};
use super::density_kit::at_scale;
use super::toolbar_view::{clear_of, Toolbar};
use super::version_hint::{self, clock_at, LEVELS, RUN};
use crate::layout::Layout;
use crate::render_metal::{MetalRenderer, WindowRender};
use crate::session::SessionState;
use std::time::{Duration, Instant};

type Frame = (Vec<u8>, (u32, u32), Layout);

fn draw(renderer: &mut MetalRenderer, wr: &mut WindowRender) -> Frame {
    let panes = [
        pane("smix", "P1 3f9c2a1e", SessionState::Active),
        pane("devops", "", SessionState::Idle),
        pane("insight-mono", "", SessionState::Exited),
        pane("alt", "", SessionState::Idle),
    ];
    scene_rgba(renderer, wr, None, (1600, 1000), (2, 2), &panes, 1, |_, _, _| {}).expect("a frame")
}

/// The pixels of `f` inside `[x0, x1) × [y0, y1)`, row by row.
fn area(f: &Frame, (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> Vec<u8> {
    let w = f.1.0 as usize;
    (y0..y1).flat_map(|y| f.0[(y * w + x0) * 4..(y * w + x1) * 4].iter().copied()).collect()
}

/// How far `a` is from `b`, summed over every channel.
fn distance(a: &[u8], b: &[u8]) -> u64 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum()
}

/// How far the pixels of `f` in columns `xs` of rows `ys` are from the
/// header's own colour, read at the window's right edge on each row.
fn ink(f: &Frame, (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> u64 {
    let w = f.1.0 as usize;
    let px = |x: usize, y: usize| &f.0[(y * w + x) * 4..(y * w + x) * 4 + 4];
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| distance(px(x, y), px(w - 1, y))).sum()
}

fn holds_at(scale: f64) {
    at_scale(scale, || {
        let Ok(mut renderer) = MetalRenderer::new_headless() else {
            eprintln!("SKIPPED: no Metal device");
            return;
        };
        let plain = draw(&mut renderer, &mut WindowRender::new());
        let (w, h) = (plain.1.0 as usize, plain.1.1 as usize);
        let l = &plain.2;
        let font = renderer.font_mut();
        let cell = (font.cell_w as f32, font.cell_h as f32, font.ascent as f32);
        let label_x = Toolbar::of(l, [false; 5], cell).label.expect("a header").0;
        let clear = clear_of(l, None);

        // the hint reads only this clock: how long a frame takes to draw
        // moves no frame along the breath
        let t0 = Instant::now();
        clock_at(Some(t0));
        assert!(version_hint::hand_over("0.23.0 (core 0.12.900)", t0));
        let cells = version_hint::with_text(|t| t.chars().count()).unwrap();
        let hint_x = Toolbar::of(l, [false; 5], cell)
            .with_hint(0, cells, cell.0, clear)
            .hint
            .expect("the hint fits a window this wide")
            .0;
        assert!(hint_x >= clear && hint_x < label_x);
        let mut wr = WindowRender::new();
        let bright = draw(&mut renderer, &mut wr);
        clock_at(Some(t0 + Duration::from_millis(750)));
        let dim = draw(&mut renderer, &mut wr);
        clock_at(Some(t0 + RUN + Duration::from_millis(100)));
        let after = draw(&mut renderer, &mut wr);
        clock_at(None);

        let header = l.top_inset.ceil() as usize;
        let row = (0, header);
        let clear_px = clear.floor() as usize;
        for (what, f) in [("bright", &bright), ("dim", &dim), ("after", &after)] {
            // the buttons, the sidebar, the panes: all where and as they were
            assert_eq!(area(f, (0, clear_px), row), area(&plain, (0, clear_px), row), "{what} at {scale}x: the toolbar's buttons moved or changed");
            assert_eq!(area(f, (0, w), (header, h)), area(&plain, (0, w), (header, h)), "{what} at {scale}x: below the header changed");
        }
        let grown = (hint_x.floor() as usize, label_x.floor() as usize);
        assert!(distance(&area(&bright, grown, row), &area(&plain, grown, row)) > 0, "{scale}x: the hint is not drawn left of the label");
        let label = (hint_x.floor() as usize, w);
        let (lit, dimmed) = (ink(&bright, label, row), ink(&dim, label, row));
        assert!(dimmed < lit, "{scale}x: the bottom of a breath ({dimmed}) is not dimmer than its top ({lit}); {LEVELS} steps");
        assert!(after.0 == plain.0, "{scale}x: after the hint the window is not as it would have been without one");
    });
}

#[test]
fn the_hint_keeps_the_toolbar_in_place_at_1x() {
    holds_at(1.0);
}

#[test]
fn the_hint_keeps_the_toolbar_in_place_at_2x() {
    holds_at(2.0);
}
