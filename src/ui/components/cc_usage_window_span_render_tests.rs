//! A model window on the accounts panel's timeline is drawn as long as
//! the window is, at both display scales; one whose length is not known
//! is drawn as a mark at its reset and nothing before it.

use super::cc_usage_gemini_render_tests::{changed, draw};
use super::density_kit;
use super::panel_snapshot_tests::{accounts_data, ACCOUNTS_NOW};
use crate::render_metal::MetalRenderer;
use crate::ui::components::cc_usage_layout::{cards_and_timeline, content_height, Cell, Shape};
use crate::ui::components::cc_usage_modal::{metric, CcUsageAccountRender, CcUsageRender, CcUsageWindowRender};
use crate::ui::components::cc_usage_paint;
use crate::ui::components::panel_chrome::PanelChrome;
use crate::ui::theme::spec;
use marspot_term::layout::Rect;

const RESET: i64 = ACCOUNTS_NOW + 10 * 3_600;

/// One Claude card, then an account with a single model window that
/// renews ten hours from now, `span` long, with the reading `util`.
fn cards(span: Option<i64>, util: Option<f32>) -> Vec<CcUsageAccountRender> {
    let mut out = vec![accounts_data().0.remove(0)];
    let mut one = out[0].clone();
    one.name = "Gemini 1".into();
    one.windows = vec![CcUsageWindowRender { label: "pro".into(), util, reset_unix: Some(RESET), span_secs: span, reset_hm: "04:00".into() }];
    out.push(one);
    out
}

/// The columns of the model window's timeline row that a full reading
/// colours and no reading leaves as track, left of its reset; and the
/// x of the window's start and of its reset.
fn coloured(renderer: &mut MetalRenderer, span: Option<i64>) -> ((usize, usize), f64, f64) {
    let full = cards(span, Some(1.0));
    let (a, w, rect) = draw(renderer, full.clone());
    let (b, _, _) = draw(renderer, cards(span, None));
    let (cw, ch) = renderer.cell_dims();
    let view = PanelChrome::new(rect, 0.0).content;
    let shape = Shape::of(&full);
    let content_h = content_height(view.w, ch, full.len(), (shape.window_rows, shape.reset_rows));
    let t = cards_and_timeline(Rect { h: content_h, ..view }, Cell { w: cw, h: ch, ascent: 0.0 }, &shape).1.expect("a timeline");
    let (_, updated_label, clock) = accounts_data();
    let cc = CcUsageRender { rect, updated_label, accounts: full, clock, pointer: None, surface: Default::default() };
    let (t0, t1) = cc_usage_paint::plot_span(&cc);
    let x_at = |time: i64| t.x_of((time as f64 - t0) / (t1 - t0));
    let reset_x = x_at(RESET);
    let start_x = x_at(RESET - span.unwrap_or(0));
    let row = Rect { x: t.card.x, y_top: t.row_top(1), w: t.card.w, h: t.row_h };
    assert!(row.y_top + row.h <= view.y_top + view.h + 1e-6, "the row {row:?} is out of view {view:?}");
    // the tag after the bar changes with the reading too; it starts a
    // gap right of the reset
    let in_plot = |x: usize, y: usize| {
        let (x, y) = (x as f64, y as f64);
        x >= row.x && x < reset_x + 1.0 && y >= row.y_top && y < row.y_top + row.h
    };
    let ((x0, x1), _) = changed(&a, &b, w, in_plot).expect("the reading changed the bar");
    ((x0, x1), start_x, reset_x)
}

#[test]
fn chrome_a_model_window_is_drawn_as_long_as_the_feed_says() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        density_kit::at_scale(scale, || {
            let mut lefts = Vec::new();
            for (name, span) in [("5 hours", 5 * 3_600), ("a day", 86_400), ("a week", 7 * 86_400)] {
                let case = format!("{scale}x, {name}");
                let ((x0, x1), start_x, reset_x) = coloured(&mut renderer, Some(span));
                assert!((x0 as f64 - start_x).abs() <= 2.0, "{case}: the bar starts at {x0}, its window at {start_x:.1}");
                assert!((x1 as f64 - reset_x).abs() <= 2.0, "{case}: the bar ends at {x1}, its reset at {reset_x:.1}");
                lefts.push(x0);
            }
            assert!(lefts[0] > lefts[1] && lefts[1] > lefts[2], "{scale}x: longer windows start further back: {lefts:?}");

            let case = format!("{scale}x, unknown length");
            let ((x0, x1), _, reset_x) = coloured(&mut renderer, None);
            assert!((x1 as f64 - reset_x).abs() <= 2.0, "{case}: the mark ends at {x1}, the reset at {reset_x:.1}");
            let mark = spec::px(metric::RESET_MARK_PT);
            assert!(((x1 - x0) as f64) <= mark + 2.0, "{case}: {x0}..{x1} is wider than a mark of {mark:.1}");
        });
    }
}
