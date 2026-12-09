//! Gemini accounts read from the feed are drawn in the accounts panel
//! at both display scales: a change to the last one's reading shows in
//! its own timeline row, inside the panel's frame.

use std::cell::RefCell;
use std::rc::Rc;

use super::chrome_snapshot_tests::{pane, scene_rgba};
use super::density_kit;
use super::panel_snapshot_tests::{accounts_data, ACCOUNTS_NOW};
use crate::cc_usage;
use crate::gemini_usage;
use crate::render_metal::{MetalRenderer, WindowRender};
use crate::session::SessionState;
use crate::ui::components::cc_usage_layout::{cards_and_timeline, content_height, Cell, Shape};
use crate::ui::components::cc_usage_modal::{self, CcUsageAccountRender, CcUsageRender};
use crate::ui::components::cc_usage_rows;
use crate::ui::components::cc_usage_surface::CcUsageSurface;
use crate::ui::components::panel_chrome::PanelChrome;
use marspot_term::layout::Rect;

/// One Claude card, then the cards of a Gemini feed with `read`
/// accounts read, each refused Pro until some hours from now.
fn cards(read: usize) -> Vec<CcUsageAccountRender> {
    let row = |n: usize| {
        let reset = ACCOUNTS_NOW + (10 + n as i64 * 7) * 3_600;
        format!(
            r#"{{"name":"Gemini {n}","status":"allowed","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[{{"label":"Pro","utilization":1,"reset":{reset},"window_minutes":1440}}],"collected_at":"2026-11-10T05:55:14+00:00"}}"#
        )
    };
    let rows: Vec<String> = (1..=read).map(row).collect();
    let body = format!(r#"{{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{}]}}"#, rows.join(","));
    let gemini = gemini_usage::rows(cc_usage::parse(&body).expect("the feed parses")).expect("accounts read");
    let mut out = vec![accounts_data().0.remove(0)];
    out.extend(cc_usage_rows::account_cards(None, Some(&gemini), ACCOUNTS_NOW, |_, _, _| Vec::new()));
    out
}

/// A frame of the panel with `accounts`, and its frame.
pub(super) fn draw(renderer: &mut MetalRenderer, accounts: Vec<CcUsageAccountRender>) -> (Vec<u8>, usize, Rect) {
    let surface = Rc::new(RefCell::new(CcUsageSurface::default()));
    let panes = [pane("api", "", SessionState::Idle), pane("web", "", SessionState::Idle)];
    let n = accounts.len();
    let mut rect = None;
    let mut wr = WindowRender::new();
    let (rgba, (w, _), _) = scene_rgba(renderer, &mut wr, None, (1700, 1000), (2, 1), &panes, 1, |r, _, shape| {
        let (_, updated_label, clock) = accounts_data();
        let (cw, ch) = r.cell_dims();
        let l = shape.layout;
        let at = cc_usage_modal::panel_rect(n, 2, l.window_w, l.window_h, cw, ch, l.top_inset);
        rect = Some(at);
        r.set_cc_usage(Some(CcUsageRender { rect: at, updated_label, accounts, clock, pointer: None, surface }));
    })
    .expect("a frame");
    (rgba, w as usize, rect.expect("the panel"))
}

/// The columns and rows, first and last, where `a` and `b` differ.
pub(super) fn changed(a: &[u8], b: &[u8], w: usize, keep: impl Fn(usize, usize) -> bool) -> Option<((usize, usize), (usize, usize))> {
    let px = (0..a.len() / 4).filter(|i| a[i * 4..i * 4 + 3] != b[i * 4..i * 4 + 3]).map(|i| (i % w, i / w)).filter(|&(x, y)| keep(x, y));
    px.fold(None, |s, (x, y)| Some(s.map_or(((x, x), (y, y)), |((x0, x1), (y0, y1)): ((usize, usize), (usize, usize))| ((x0.min(x), x1.max(x)), (y0.min(y), y1.max(y))))))
}

#[test]
fn chrome_gemini_accounts_read_are_drawn_on_the_timeline() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        for read in [1usize, 2] {
            let case = format!("{scale}x, {read} gemini");
            density_kit::at_scale(scale, || {
                let base = cards(read);
                let n = base.len();
                assert_eq!(n, 1 + read, "{case}: a card per Gemini account read");
                let mut low = base.clone();
                low[n - 1].windows[0].util = Some(0.1);
                let (a, w, rect) = draw(&mut renderer, base.clone());
                let (b, _, _) = draw(&mut renderer, low);
                let (cw, ch) = renderer.cell_dims();
                let view = PanelChrome::new(rect, 0.0).content;
                let shape = Shape::of(&base);
                let content_h = content_height(view.w, ch, n, (shape.window_rows, shape.reset_rows));
                let t = cards_and_timeline(Rect { h: content_h, ..view }, Cell { w: cw, h: ch, ascent: 0.0 }, &shape).1.expect("a timeline");
                assert_eq!(t.rows, n, "{case}: a timeline row per account");
                let row = Rect { x: t.card.x, y_top: t.row_top(n - 1), w: t.card.w, h: t.row_h };
                assert!(row.y_top + row.h <= view.y_top + view.h + 1e-6, "{case}: the last row {row:?} is out of view {view:?}");
                let all = changed(&a, &b, w, |_, _| true).unwrap_or_else(|| panic!("{case}: the reading changed nothing"));
                let frame_bottom = (rect.y_top + rect.h) as usize;
                assert!(all.1.1 < frame_bottom && all.0.1 < (rect.x + rect.w) as usize, "{case}: drawn outside the frame: {all:?}");
                let in_row = |x: usize, y: usize| {
                    let (x, y) = (x as f64, y as f64);
                    x >= row.x && x < row.x + row.w && y >= row.y_top && y < row.y_top + row.h
                };
                assert!(changed(&a, &b, w, in_row).is_some(), "{case}: the timeline row of the last Gemini account did not change");
            });
        }
    }
}

/// One Claude card, then the Gemini card the shell writes once gemini
/// refused a model without saying when it resets, and all Pro models
/// until a time it gave.
fn refused_cards() -> Vec<CcUsageAccountRender> {
    let reset = ACCOUNTS_NOW + 6 * 3_600;
    let body = format!(
        r#"{{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{{"name":"Gemini 1","status":"rejected","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[{{"label":"gemini-2.5-pro","utilization":1,"reset":null,"window_minutes":1440,"as_of":"2026-11-10T05:50:00+00:00"}},{{"label":"pro models","utilization":1,"reset":{reset},"window_minutes":1440,"as_of":"2026-11-10T05:55:00+00:00"}}],"collected_at":"2026-11-10T05:55:00+00:00"}}]}}"#
    );
    let gemini = gemini_usage::rows(cc_usage::parse(&body).expect("the feed parses")).expect("one account refused");
    let mut out = vec![accounts_data().0.remove(0)];
    out.extend(cc_usage_rows::account_cards(None, Some(&gemini), ACCOUNTS_NOW, |_, _, _| Vec::new()));
    out
}

#[test]
fn chrome_a_gemini_refusal_with_no_reset_given_is_drawn_inside_the_panel() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        density_kit::at_scale(scale, || {
            let base = refused_cards();
            assert_eq!(base.len(), 2, "{scale}x: the Claude card and the refused Gemini account");
            let labels: Vec<(&str, Option<i64>)> = base[1].windows.iter().map(|w| (w.label.as_str(), w.reset_unix)).collect();
            assert_eq!(labels, [("gemini-2.5-pro", None), ("pro models", Some(ACCOUNTS_NOW + 6 * 3_600))], "{scale}x: no reset is made up");
            let mut low = base.clone();
            low[1].windows[0].util = Some(0.1);
            let (a, w, rect) = draw(&mut renderer, base);
            let (b, _, _) = draw(&mut renderer, low);
            let all = changed(&a, &b, w, |_, _| true).unwrap_or_else(|| panic!("{scale}x: the window with no reset is not drawn"));
            let frame_bottom = (rect.y_top + rect.h) as usize;
            assert!(all.1.1 < frame_bottom && all.0.1 < (rect.x + rect.w) as usize, "{scale}x: drawn outside the frame: {all:?}");
        });
    }
}
