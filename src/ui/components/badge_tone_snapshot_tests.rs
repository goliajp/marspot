//! Pane badges in their three tones, at both display scales: plain, a
//! warning, a problem.  Baselines
//! `bench/ui/snapshots/chrome_badge_tones{,.2x}.png`.

use super::super::density_kit;
use super::{pane, snapshot};
use crate::session::SessionState;

#[test]
pub(super) fn chrome_snapshot_badge_tones() {
    let panes = [
        pane("api", "P2@fable·max", SessionState::Idle),
        pane("web", "\u{11}P6@fable·max", SessionState::Active),
        pane("ops", "\u{12}P7@opus", SessionState::Idle),
    ];
    assert_eq!(crate::shell_proto::badge_tone(panes[1].badge), (1, "P6@fable·max"));
    assert_eq!(crate::shell_proto::badge_tone(panes[2].badge), (2, "P7@opus"));
    snapshot("chrome_badge_tones", (1500, 500), (3, 1), &panes, 1, |_, _, _| {});
}

#[test]
fn chrome_snapshot_badge_tones_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_badge_tones);
}

/// A two-digit account number is drawn whole in the badge at both
/// display scales: against `P1@opus`, the badge `P10@opus` changes the
/// first three of its cells and none of `@opus`, which a badge cut to a
/// fixed width would.
#[test]
fn chrome_a_two_digit_account_badge_is_drawn_whole() {
    let Ok(mut renderer) = crate::render_metal::MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        let (cols, cell_w) = density_kit::at_scale(scale, || {
            let mut draw = |badge: &'static str| {
                let panes = [pane("api", badge, SessionState::Idle), pane("web", "P2@opus", SessionState::Idle)];
                let mut wr = crate::render_metal::WindowRender::new();
                let (rgba, (w, _), _) = super::scene_rgba(&mut renderer, &mut wr, None, (1500, 500), (2, 1), &panes, 1, |_, _, _| {}).expect("a frame");
                (rgba, w as usize)
            };
            let ((one, w), (ten, _)) = (draw("P1@opus"), draw("P10@opus"));
            let cols: Vec<usize> = (0..one.len() / 4).filter(|i| one[i * 4..i * 4 + 3] != ten[i * 4..i * 4 + 3]).map(|i| i % w).collect();
            (cols, renderer.cell_dims().0)
        });
        let (lo, hi) = (cols.iter().min().copied().expect("the badges differ"), cols.iter().max().copied().unwrap());
        let cells = (hi - lo + 1) as f64 / cell_w;
        assert!((2.8..=3.3).contains(&cells), "at {scale}x the change spans {cells:.2} cells, not P10's first three");
    }
}

/// The columns two frames of width `w` differ in, first and last.
fn changed_columns(a: &[u8], b: &[u8], w: usize) -> Option<(usize, usize)> {
    let cols = (0..a.len() / 4).filter(|i| a[i * 4..i * 4 + 3] != b[i * 4..i * 4 + 3]).map(|i| i % w);
    cols.fold(None, |s, c| Some(s.map_or((c, c), |(lo, hi): (usize, usize)| (lo.min(c), hi.max(c)))))
}

/// One frame of two panes with `open` drawn over it, at the display
/// scale in force, and the renderer's cell width.
fn frame(renderer: &mut crate::render_metal::MetalRenderer, open: impl FnOnce(&mut crate::render_metal::MetalRenderer, &crate::frame_build::chrome::ChromeShape<'_>)) -> (Vec<u8>, usize) {
    let panes = [pane("api", "P10@opus", SessionState::Idle), pane("web", "P2@opus", SessionState::Idle)];
    let mut wr = crate::render_metal::WindowRender::new();
    let (rgba, (w, _), _) = super::scene_rgba(renderer, &mut wr, None, (1700, 1300), (2, 1), &panes, 1, |r, _, shape| open(r, shape)).expect("a frame");
    (rgba, w as usize)
}

/// The badge menu's row for account 10 is drawn whole at both display
/// scales: against the row for account 1 it adds one cell, the `0`,
/// inside the menu.
#[test]
fn chrome_the_menu_row_for_profile_ten_is_drawn_whole() {
    use crate::ui::components::context_menu_view::MenuRender;
    use crate::ui::components::{ContextMenu, MenuItem};
    use crate::ui::strings::{text, Arg};
    let Ok(mut renderer) = crate::render_metal::MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        let (span, menu, cell_w) = density_kit::at_scale(scale, || {
            let mut menu = None;
            let mut draw = |n: u8| {
                frame(&mut renderer, |r, shape| {
                    let l = shape.layout;
                    let items = vec![MenuItem::entry(&text(Arg::ProfileRow { n: 2, current: true }), 0), MenuItem::entry(&text(Arg::ProfileRow { n, current: false }), 1), MenuItem::entry(&text(Arg::SwitchToProfile(10)), 2)];
                    let s = crate::ui::chrome_scale();
                    let m = ContextMenu::layout(l.window_w, l.window_h, s, 420.0 * s, 150.0 * s, l.top_inset, &items);
                    menu = Some((m.item_rects[1].x, m.item_rects[1].x + m.item_rects[1].w));
                    r.set_context_menu(Some(MenuRender::new((420.0 * s, 150.0 * s), l.top_inset, items)));
                })
            };
            let ((one, w), (ten, _)) = (draw(1), draw(10));
            (changed_columns(&one, &ten, w), menu.expect("a menu"), renderer.cell_dims().0)
        });
        let (lo, hi) = span.expect("the rows differ");
        let cells = (hi - lo + 1) as f64 / cell_w;
        assert!((0.4..=1.2).contains(&cells), "at {scale}x the row for P10 changes {cells:.2} cells, not one");
        assert!(lo as f64 >= menu.0 && (hi as f64) < menu.1, "at {scale}x the 0 of P10 at {lo}..{hi} is outside the row {menu:?}");
    }
}

/// The ink two frames of width `w` differ by inside `area` (x0, x1,
/// y0, y1): its columns and its rows, first and last.
fn changed_in(a: &[u8], b: &[u8], w: usize, area: (usize, usize, usize, usize)) -> Option<((usize, usize), (usize, usize))> {
    let px = (area.2..area.3).flat_map(|y| (area.0..area.1).map(move |x| (x, y))).filter(|&(x, y)| a[(y * w + x) * 4..(y * w + x) * 4 + 3] != b[(y * w + x) * 4..(y * w + x) * 4 + 3]);
    px.fold(None, |s, (x, y)| Some(s.map_or(((x, x), (y, y)), |((x0, x1), (y0, y1)): ((usize, usize), (usize, usize))| ((x0.min(x), x1.max(x)), (y0.min(y), y1.max(y))))))
}

/// The quota panel names account 10 whole at both display scales.  On
/// the first card's name line, "Claude 10" against "Claude 1" adds the
/// `0`: as tall as the `1` before it ("Claude 1" against "Claude "), at
/// least half a cell wide, and ending inside the card's own right edge.
#[test]
fn chrome_the_quota_panel_names_profile_ten_whole() {
    use crate::ui::components::cc_usage_layout::{Cell, Shape, card_rows, cards_and_timeline};
    use crate::ui::components::cc_usage_modal::{self, CcUsageRender};
    let Ok(mut renderer) = crate::render_metal::MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        let (zero, one, inside, cell_w) = density_kit::at_scale(scale, || {
            let mut line = None;
            let mut draw = |name: &str| {
                frame(&mut renderer, |r, shape| {
                    let (mut accounts, updated_label, clock) = super::super::panel_snapshot_tests::accounts_data();
                    accounts[0].name = name.to_string();
                    let (cw, ch) = r.cell_dims();
                    let l = shape.layout;
                    let at = cc_usage_modal::panel_rect(accounts.len(), 2, l.window_w, l.window_h, cw, ch, l.top_inset);
                    let content = crate::ui::components::panel_chrome::PanelChrome::new(at, 0.0).content;
                    let s = Shape::of(&accounts);
                    let card = cards_and_timeline(content, Cell { w: cw, h: ch, ascent: 0.0 }, &s).0.next().expect("a first card");
                    let rows = card_rows(card, ch, s.window_rows + s.reset_rows);
                    line = Some((rows.left, card.x + card.w, rows.right, rows.name_line));
                    r.set_cc_usage(Some(CcUsageRender { rect: at, updated_label, accounts, clock, pointer: None, surface: Default::default() }));
                })
            };
            let ((ten, w), (one, _), (bare, _)) = (draw("Claude 10"), draw("Claude 1"), draw("Claude "));
            let (left, card_right, inner_right, name) = line.expect("a card");
            let area = (left as usize, card_right as usize, name.y_top as usize, (name.y_top + name.h).ceil() as usize);
            (changed_in(&ten, &one, w, area), changed_in(&one, &bare, w, area), inner_right, renderer.cell_dims().0)
        });
        let ((x0, x1), (y0, y1)) = zero.expect("the 0 is drawn on the name line");
        let (_, (o0, o1)) = one.expect("the 1 is drawn on the name line");
        let (wide, tall, one_tall) = ((x1 - x0 + 1) as f64 / cell_w, y1 - y0 + 1, o1 - o0 + 1);
        assert!(wide >= 0.5, "at {scale}x the 0 is {wide:.2} cells wide: cut");
        assert!(tall + 1 >= one_tall, "at {scale}x the 0 is {tall} px tall, the 1 {one_tall}: cut");
        assert!((x1 as f64) < inside, "at {scale}x the 0 ends at {x1}, past the card's inner right edge {inside}");
    }
}
