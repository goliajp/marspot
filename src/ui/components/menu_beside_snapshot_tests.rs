//! A context menu with a menu open beside one of its rows, the
//! pointer on a row of that menu, and one with the reason a disabled
//! row is off said under it, and a pane's menu with "Replace with…"
//! open, at both display scales.  Baselines
//! `bench/ui/snapshots/chrome_menu_{sub,tip,replace}{,.2x}.png`.

use super::super::context_menu_beside_tests::items;
use super::super::context_menu::{grouped, MenuItem};
use super::super::context_menu_view::MenuRender;
use super::super::density_kit;
use super::{four_panes, snapshot};
use crate::render_metal::MetalRenderer;
use crate::ui::strings::{t, text, Arg, Msg};

/// The menu of `items()` over the window, the pointer on row `on` of
/// the menu, then on row `then` of the menu beside when one is open.
fn open(renderer: &mut MetalRenderer, top: f64, items: Vec<MenuItem>, on: usize, then: Option<usize>) {
    let scale = crate::ui::chrome_scale();
    let window = (1200.0 * scale, 760.0 * scale);
    let mut m = MenuRender::new((420.0 * scale, 150.0 * scale), top, items);
    let at = |m: &MenuRender| m.surface.borrow().row_centre(on).expect("the row");
    m.surface.borrow_mut().lay_out(renderer.font_mut(), &m, window);
    let p = at(&m);
    m.surface.borrow_mut().pointer_move(p.0, p.1);
    m.surface.borrow_mut().lay_out(renderer.font_mut(), &m, window);
    m.pointer = Some(p);
    if let Some(j) = then {
        let q = m.surface.borrow().sub_row_centre(j).expect("a row of the menu beside");
        m.surface.borrow_mut().pointer_move(q.0, q.1);
        m.pointer = Some(q);
    }
    renderer.set_context_menu(Some(m));
}

#[test]
pub(super) fn chrome_snapshot_menu_sub() {
    snapshot("chrome_menu_sub", (1200, 760), (2, 2), &four_panes(), 0, |renderer, _, shape| {
        open(renderer, shape.layout.top_inset, items(), 2, Some(1));
    });
}

#[test]
pub(super) fn chrome_snapshot_menu_tip() {
    snapshot("chrome_menu_tip", (1200, 760), (2, 2), &four_panes(), 0, |renderer, _, shape| {
        open(renderer, shape.layout.top_inset, items(), 3, None);
    });
}

/// A pane's menu: "Replace with…" in the group of moves, open beside,
/// a new shell first, then the hidden panes, a child with its parent's
/// code; the pointer on the child.
#[test]
pub(super) fn chrome_snapshot_menu_replace() {
    let hidden = vec![
        MenuItem::entry(t(Msg::MenuNewShell), 1),
        MenuItem::divider(),
        MenuItem::entry(&format!("#8590 madpdf{}", text(Arg::ChildOf(5528))), 2),
        MenuItem::entry("#2210 lab", 3),
    ];
    let items = grouped([
        vec![MenuItem::entry(t(Msg::MenuCopy), 0).disabled(), MenuItem::entry(t(Msg::MenuPaste), 0)],
        vec![MenuItem::entry(t(Msg::MenuClearScrollback), 0)],
        vec![MenuItem::entry(t(Msg::MenuNewPane), 0), MenuItem::entry(t(Msg::MenuClosePane), 0)],
        vec![MenuItem::entry(t(Msg::MenuMoveToNewWindow), 0), MenuItem::entry(t(Msg::MenuReplaceWith), 0).with_submenu(hidden)],
    ]);
    let on = items.len() - 1;
    snapshot("chrome_menu_replace", (1200, 760), (2, 2), &four_panes(), 0, |renderer, _, shape| {
        open(renderer, shape.layout.top_inset, items.clone(), on, Some(2));
    });
}

#[test]
fn chrome_snapshot_menu_replace_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_menu_replace);
}

#[test]
fn chrome_snapshot_menu_sub_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_menu_sub);
}

#[test]
fn chrome_snapshot_menu_tip_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_menu_tip);
}

#[test]
fn wrapped_link_menu_draws_inside_the_card() {
    for scale in [1.0, 2.0] {
        density_kit::at_scale(scale, || {
            let wide = render_link_menu(900);
            let narrow = render_link_menu(230);
            assert!(wide > narrow, "the narrow card must shorten its displayed target");
        });
    }
}

fn render_link_menu(window_w: u32) -> usize {
    use super::{pane, scene_rgba};
    use crate::render_metal::WindowRender;
    use crate::session::SessionState;

    let mut renderer = MetalRenderer::new_headless().expect("Metal renderer");
    let mut window = WindowRender::new();
    let mut menu = None;
    let pane = pane("shell", "", SessionState::Active);
    let (_, (width, height), _) = scene_rgba(
        &mut renderer, &mut window, None, (window_w, 540), (1, 1), &[pane], 0,
        |r, _, shape| {
            let layout = shape.layout;
            let state = MenuRender::new(
                (layout.window_w - 5.0, layout.window_h - 5.0),
                layout.top_inset,
                vec![
                    MenuItem::preview("/WWWWWWWWWWWWWWWWWWWWW"),
                    MenuItem::preview("/项目/宽列文档路径/安装"),
                    MenuItem::entry("拷贝路径", 1),
                    MenuItem::entry("打开文件", 2),
                    MenuItem::entry("打开所在文件夹", 3),
                ],
            );
            r.set_context_menu(Some(state.clone()));
            menu = Some(state);
        },
    ).expect("rendered menu scene");

    let menu = menu.expect("opened menu");
    let surface = menu.surface.borrow();
    let frame = surface.frame_rect();
    assert!(frame.x >= 0.0 && frame.x + frame.w <= f64::from(width));
    assert!(frame.y_top >= menu.top_inset && frame.y_top + frame.h <= f64::from(height));
    let instances = renderer.frame_instances(&window);
    assert_eq!(instances.menu_ui_rects.len(), 1, "one card was drawn");
    let glyphs = instances.menu_glyphs;
    assert!(glyphs.len() >= 20, "the target and the actions must be visible");
    for glyph in &glyphs {
        let [x, y] = glyph.origin.map(f64::from);
        let [w, h] = glyph.size.map(f64::from);
        assert!(
            x >= frame.x - 0.01 && y >= frame.y_top - 0.01
                && x + w <= frame.x + frame.w + 0.01 && y + h <= frame.y_top + frame.h + 0.01,
            "{glyph:?} outside {frame:?}",
        );
    }
    for i in 2..5 {
        let (x, y) = surface.row_centre(i).expect("action row");
        assert!(frame.contains(x, y), "action {i} outside {frame:?}");
    }
    glyphs.len()
}
