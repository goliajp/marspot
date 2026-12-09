//! The accounts panel scrolled to its end, drawn at both display
//! scales: the last account's row of the timeline is whole inside the
//! panel, nothing is drawn below the frame, and the scrollbar is where
//! the offset says.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use super::super::chrome_snapshot_tests::{pane, scene_rgba};
use super::super::density_kit;
use super::super::panel_snapshot_tests::{accounts_data, ACCOUNTS_NOW};
use crate::cc_usage::login::LoginFacts;
use crate::cc_usage::{CcAccount, CcModelLimit, CcUsage, CcWindow, CodexUsage, CxAccount};
use crate::render_metal::{MetalRenderer, WindowRender};
use crate::session::SessionState;
use crate::ui::components::cc_usage_layout::{cards_and_timeline, content_height, Cell, Shape};
use crate::ui::components::cc_usage_rows;
use crate::ui::components::cc_usage_modal::{self, CcUsageAccountRender, CcUsageRender};
use crate::ui::components::cc_usage_surface::CcUsageSurface;
use crate::ui::components::panel_chrome::PanelChrome;
use marspot_term::layout::Rect;

/// How many of `n` accounts are Codex ones: they come last, as in the
/// panel.
fn codex_count(n: usize) -> usize {
    if n == 2 { 1 } else { 2 }
}

/// A window of the week that resets `hours` from now.
fn week(label: &str, util: f64, hours: i64) -> CcWindow {
    CcWindow { label: label.into(), util: Some(util), reset: Some(ACCOUNTS_NOW + hours * 3_600), span_secs: Some(7 * 86_400) }
}

/// The feeds of `n` accounts, Claude ones then Codex ones, the last
/// Codex one named `last`.
fn feeds(n: usize, last: &str) -> (CcUsage, CodexUsage) {
    let codex = codex_count(n);
    let claude = (0..n - codex).map(|i| {
        let hours = 20 + (i as i64 * 23) % 140;
        let util = (i % 5) as f64 * 0.25;
        CcAccount {
            name: format!("Claude {}", i + 1),
            email: format!("claude{}@example.com", i + 1),
            status: "allowed".into(),
            util_5h: None,
            util_7d: Some(util),
            reset_5h: None,
            reset_7d: Some(ACCOUNTS_NOW + hours * 3_600),
            model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(util * 0.8), reset: Some(ACCOUNTS_NOW + hours * 3_600), span_secs: Some(7 * 86_400) }],
            collected_at: ACCOUNTS_NOW - 60,
            limits_as_of: None,
            as_of_5h: None,
            as_of_7d: None,
            tier: String::new(),
            login: LoginFacts::default(),
            read_at_profile: None,
            account_id: None,
        }
    });
    let codex = (0..codex).map(|i| CxAccount {
        name: if i + 1 == codex { last.to_string() } else { format!("Codex {}", i + 1) },
        email: format!("codex{}@example.com", i + 1),
        status: "allowed".into(),
        // two windows, so its row has a bar on either side of a cut
        windows: vec![week("astra", 0.64, 35 + i as i64 * 40), week("spark", 0.3, 129 - i as i64 * 30)],
        login: LoginFacts::default(),
    });
    (
        CcUsage { generated_at: ACCOUNTS_NOW, accounts: claude.collect() },
        CodexUsage { generated_at: ACCOUNTS_NOW, accounts: codex.collect() },
    )
}

/// `n` accounts as the panel makes their cards from the feeds, the last
/// (a Codex one) named `last`.
fn accounts(n: usize, last: &str) -> Vec<CcUsageAccountRender> {
    let (claude, codex) = feeds(n, last);
    cc_usage_rows::account_cards(Some(&claude), Some(&codex), ACCOUNTS_NOW, |_, _, _| Vec::new())
}

/// One frame of the panel with `n` accounts over two panes, and the
/// panel's frame.
fn draw(renderer: &mut MetalRenderer, surface: &Rc<RefCell<CcUsageSurface>>, n: usize, last: &str) -> (Vec<u8>, usize, Rect) {
    draw_with(renderer, surface, n, |a| *a = accounts(n, last))
}

/// [`draw`] of the accounts as `edit` leaves them.
fn draw_with(renderer: &mut MetalRenderer, surface: &Rc<RefCell<CcUsageSurface>>, n: usize, edit: impl FnOnce(&mut Vec<CcUsageAccountRender>)) -> (Vec<u8>, usize, Rect) {
    let panes = [pane("api", "", SessionState::Idle), pane("web", "", SessionState::Idle)];
    let mut rect = None;
    let mut wr = WindowRender::new();
    let (rgba, (w, _), _) = scene_rgba(renderer, &mut wr, None, (1700, 1000), (2, 1), &panes, 1, |r, _, shape| {
        let (_, updated_label, clock) = accounts_data();
        let (cw, ch) = r.cell_dims();
        let l = shape.layout;
        let at = cc_usage_modal::panel_rect(n, 2, l.window_w, l.window_h, cw, ch, l.top_inset);
        rect = Some(at);
        let mut accounts = accounts(n, "Codex A");
        edit(&mut accounts);
        r.set_cc_usage(Some(CcUsageRender { rect: at, updated_label, accounts, clock, pointer: None, surface: Rc::clone(surface) }));
    })
    .expect("a frame");
    (rgba, w as usize, rect.expect("the panel"))
}

/// Where the pixels of two frames of width `w` differ: their rows and
/// columns, first and last, or `None`.
fn changed(a: &[u8], b: &[u8], w: usize) -> Option<((usize, usize), (usize, usize))> {
    let px = (0..a.len() / 4).filter(|i| a[i * 4..i * 4 + 3] != b[i * 4..i * 4 + 3]).map(|i| (i % w, i / w));
    px.fold(None, |s, (x, y)| Some(s.map_or(((x, x), (y, y)), |((x0, x1), (y0, y1)): ((usize, usize), (usize, usize))| ((x0.min(x), x1.max(x)), (y0.min(y), y1.max(y))))))
}

/// What one scale and one number of accounts came to.
struct Seen {
    rect: Rect,
    view: Rect,
    /// The last account's timeline row with the content at the top and
    /// at the end.
    row_at_top: Rect,
    row_at_end: Rect,
    /// Where renaming the last account changed the picture, at the top
    /// and at the end.
    renamed_at_top: Option<((usize, usize), (usize, usize))>,
    renamed_at_end: Option<((usize, usize), (usize, usize))>,
    max: f64,
    tree_max: f64,
    thumb: Option<Rect>,
    bar: Option<((usize, usize), (usize, usize))>,
}

fn look(renderer: &mut MetalRenderer, n: usize) -> Seen {
    let surface = Rc::new(RefCell::new(CcUsageSurface::default()));
    let (a, w, rect) = draw(renderer, &surface, n, "Codex A");
    let (b, _, _) = draw(renderer, &surface, n, "Codex B");
    let renamed_at_top = changed(&a, &b, w);
    let (cw, ch) = renderer.cell_dims();
    let cell = Cell { w: cw, h: ch, ascent: 0.0 };
    let view = PanelChrome::new(rect, 0.0).content;
    let cards = accounts(n, "Codex A");
    let (claude, codex) = feeds(n, "Codex A");
    let (claude, codex) = (claude.accounts.len(), codex.accounts.len());
    assert_eq!((claude, codex), (n - codex_count(n), codex_count(n)));
    assert_eq!(cards.len(), claude + codex, "a card for every Claude and every Codex account");
    assert!(cards[claude..].iter().all(|c| c.name.starts_with("Codex")), "the Codex cards come last");
    let shape = Shape::of(&cards);
    let content_h = content_height(view.w, ch, n, (shape.window_rows, shape.reset_rows));
    let row = |y: f64| {
        let t = cards_and_timeline(Rect { y_top: view.y_top - y, h: content_h, ..view }, cell, &shape).1.expect("a timeline");
        assert_eq!(t.rows, claude + codex, "the chart has a row for every Claude and every Codex account");
        Rect { x: t.left, y_top: t.row_top(n - 1), w: t.plot_x - t.left, h: t.row_h }
    };
    // to the end, with the bar held on screen
    surface.borrow_mut().wheel(1e9, Instant::now());
    surface.borrow_mut().scroll.pin_bar();
    let (a, _, _) = draw(renderer, &surface, n, "Codex A");
    let (b, _, _) = draw(renderer, &surface, n, "Codex B");
    let renamed_at_end = changed(&a, &b, w);
    let s = surface.borrow().scroll;
    let extent = surface.borrow().kept.surface.layout().scroll_extent(super::super::cc_usage_view::SCROLL as usize);
    surface.borrow_mut().scroll.drop_bar();
    let (bare, _, _) = draw(renderer, &surface, n, "Codex A");
    Seen {
        rect,
        view,
        row_at_top: row(0.0),
        row_at_end: row(s.y()),
        renamed_at_top,
        renamed_at_end,
        max: s.max(),
        tree_max: (extent.content_h - extent.viewport_h).max(0.0),
        thumb: s.thumb(view, rect.x + rect.w),
        bar: changed(&a, &bare, w),
    }
}

fn inside(((x0, x1), (y0, y1)): ((usize, usize), (usize, usize)), r: Rect) -> bool {
    x0 as f64 >= r.x - 1.0 && (x1 as f64) < r.x + r.w + 1.0 && y0 as f64 >= r.y_top - 1.0 && (y1 as f64) < r.y_top + r.h + 1.0
}

/// 2, 12 and 20 accounts, Claude ones then Codex ones, at 1x and 2x:
/// scrolled to the end, the last (Codex) account's row is whole inside
/// the panel and is drawn there.
#[test]
fn chrome_the_accounts_panel_scrolls_to_its_last_account() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        for n in [2usize, 12, 20] {
            let s = density_kit::at_scale(scale, || look(&mut renderer, n));
            let case = format!("{scale}x, {n} accounts");
            assert!((s.max - s.tree_max).abs() < 1.0, "{case}: the tree scrolls {} and the timeline {}", s.tree_max, s.max);
            let view_bottom = s.view.y_top + s.view.h;
            let end = s.row_at_end;
            assert!(end.y_top >= s.view.y_top - 1e-6 && end.y_top + end.h <= view_bottom + 1e-6, "{case}: the last row {end:?} is not whole in {:?}", s.view);
            let renamed = s.renamed_at_end.unwrap_or_else(|| panic!("{case}: nothing changed when the last account was renamed"));
            let frame_bottom = (s.rect.y_top + s.rect.h) as usize;
            assert!(renamed.1.1 < frame_bottom, "{case}: drawn below the frame at row {}", renamed.1.1);
            let name_rows = renamed.1;
            assert!(
                name_rows.1 as f64 >= end.y_top && (name_rows.1 as f64) < end.y_top + end.h,
                "{case}: the lowest change {name_rows:?} is not on the last row {end:?}",
            );
            if n == 2 {
                assert_eq!(s.max, 0.0, "{case}: two accounts fit");
                assert_eq!((s.thumb, s.bar), (None, None), "{case}: no bar when nothing scrolls");
                continue;
            }
            assert!(s.max > 0.0, "{case}: the content is taller than the panel");
            let top = s.row_at_top;
            assert!(top.y_top + top.h > view_bottom, "{case}: at the top the last row is out of view");
            // the last card, when it is in view: nothing of it below the frame
            if let Some(at_top) = s.renamed_at_top {
                assert!(at_top.1.1 < frame_bottom, "{case}: at the top something is drawn below the frame");
            }
            let thumb = s.thumb.expect("a bar");
            let bar = s.bar.unwrap_or_else(|| panic!("{case}: the bar was not drawn"));
            assert!(inside(bar, thumb), "{case}: the bar's ink {bar:?} is not on its thumb {thumb:?}");
            assert!(thumb.y_top + thumb.h > view_bottom - s.view.h * 0.1, "{case}: at the end the thumb is at the bottom");
        }
    }
}

/// Where a change to the last account's first window, and one to its
/// second, show inside its timeline row, with the view's bottom edge
/// between the row's two bars.  Also the row and the view.
fn half_row(renderer: &mut MetalRenderer, n: usize) -> (Ink, Ink, Rect, Rect) {
    let surface = Rc::new(RefCell::new(CcUsageSurface::default()));
    let (_, w, rect) = draw(renderer, &surface, n, "Codex A");
    let (cw, ch) = renderer.cell_dims();
    let view = PanelChrome::new(rect, 0.0).content;
    let shape = Shape::of(&accounts(n, "Codex A"));
    let content_h = content_height(view.w, ch, n, (shape.window_rows, shape.reset_rows));
    let t = cards_and_timeline(Rect { h: content_h, ..view }, Cell { w: cw, h: ch, ascent: 0.0 }, &shape).1.expect("a timeline");
    let first = t.bar(n - 1, 0, 2, ch, 0.0, 1.0);
    let cut_at = first.y_top + first.h + ch * cc_usage_modal::metric::TIMELINE_BAR_GAP_CELLS * 0.5;
    surface.borrow_mut().wheel(cut_at - (view.y_top + view.h), Instant::now());
    let y = surface.borrow().scroll.y();
    let row = Rect { x: t.card.x, y_top: t.row_top(n - 1) - y, w: t.card.w, h: t.row_h };
    let util = |window: usize, u: f32| move |a: &mut Vec<CcUsageAccountRender>| a[n - 1].windows[window].util = Some(u);
    let (low, _, _) = draw_with(renderer, &surface, n, util(0, 0.1));
    let (high, _, _) = draw_with(renderer, &surface, n, util(0, 0.9));
    let (other, _, _) = draw_with(renderer, &surface, n, util(1, 0.1));
    let (other_high, _, _) = draw_with(renderer, &surface, n, util(1, 0.9));
    let within = |a: &[u8], b: &[u8]| {
        let (x0, x1) = (row.x.max(0.0) as usize, (row.x + row.w) as usize);
        let (y0, y1) = (row.y_top.max(0.0) as usize, ((row.y_top + row.h) as usize).min(a.len() / 4 / w));
        let px = (y0..y1).flat_map(|py| (x0..x1).map(move |px| (px, py))).filter(|&(px, py)| a[(py * w + px) * 4..(py * w + px) * 4 + 3] != b[(py * w + px) * 4..(py * w + px) * 4 + 3]);
        px.fold(None, |s, (x, y)| Some(s.map_or(((x, x), (y, y)), |((x0, x1), (y0, y1)): ((usize, usize), (usize, usize))| ((x0.min(x), x1.max(x)), (y0.min(y), y1.max(y))))))
    };
    (within(&low, &high), within(&other, &other_high), row, view)
}

/// The columns and rows a change was seen in, first and last.
type Ink = Option<((usize, usize), (usize, usize))>;

/// A timeline row half in view is drawn as a card half in view is: the
/// bar wholly inside the view is there, the one across its edge is
/// left out, and nothing of the row reaches below the view.
#[test]
fn chrome_a_timeline_row_half_in_view_is_cut_at_the_edge() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        let (first, second, row, view) = density_kit::at_scale(scale, || half_row(&mut renderer, 20));
        let view_bottom = view.y_top + view.h;
        assert!(row.y_top < view_bottom && row.y_top + row.h > view_bottom, "{scale}x: the row {row:?} is not across the view's bottom {view_bottom}");
        let first = first.unwrap_or_else(|| panic!("{scale}x: the bar inside the view was not drawn"));
        assert!((first.1.1 as f64) < view_bottom, "{scale}x: the row is drawn down to {}, below the view at {view_bottom}", first.1.1);
        assert_eq!(second, None, "{scale}x: the bar across the view's edge was drawn");
    }
}
