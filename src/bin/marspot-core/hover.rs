//! What the pointer is on, beyond the main window's chrome: the open
//! panel's controls and the context menu's rows, and forgetting all of
//! it when the pointer is no longer over the window.

use marspot::ui::components::context_menu_view::{MenuRender, MenuSurface};
use marspot::ui::components::ContextMenuHit;

use super::*;

impl CoreApp {
    /// Follow the pointer over the open panel and the context menu.
    pub(super) fn hover_panels(&mut self, wi: usize, x_phys: f64, y_phys: f64) {
        if win!(self, wi).panels.open() == Some(SurfaceKind::Settings) {
            self.tree_panel_hover(wi, SurfaceKind::Settings, x_phys, y_phys);
        }
        if win!(self, wi).cc_usage_modal.is_some() {
            self.tree_panel_hover(wi, SurfaceKind::Accounts, x_phys, y_phys);
        }
        if win!(self, wi).panels.open() == Some(SurfaceKind::Shortcuts) {
            self.tree_panel_hover(wi, SurfaceKind::Shortcuts, x_phys, y_phys);
        }
        if win!(self, wi).panels.open() == Some(SurfaceKind::Helpers) {
            self.tree_panel_hover(wi, SurfaceKind::Helpers, x_phys, y_phys);
        }
        if win!(self, wi).panels.open() == Some(SurfaceKind::Layout) {
            self.tree_panel_hover(wi, SurfaceKind::Layout, x_phys, y_phys);
        }
        if win!(self, wi).process_panel.is_some() {
            self.tree_panel_hover(wi, SurfaceKind::Processes, x_phys, y_phys);
        }
        // the row of an open context menu the pointer is on
        if self.with_menu(wi, |s| s.pointer_move(x_phys, y_phys)) == Some(true) {
            win!(self, wi).needs_render = true;
        }
    }

    /// What a frame of the window's open context menu is drawn from.
    pub(super) fn menu_render(&self, wi: usize) -> Option<MenuRender> {
        let w = &win!(self, wi);
        w.context_menu.as_ref().map(|m| MenuRender {
            anchor_phys: (m.anchor_x.px(), m.anchor_y.px()),
            top_inset: w.layout.top_inset,
            items: m.items.clone(),
            pointer: None,
            surface: m.surface.clone(),
        })
    }

    /// The open menu's surface, laid out as the next frame will show
    /// it.  `None` with no menu open.
    pub(super) fn with_menu<T>(&mut self, wi: usize, f: impl FnOnce(&mut MenuSurface) -> T) -> Option<T> {
        let menu = self.menu_render(wi)?;
        let window = (win!(self, wi).layout.window_w, win!(self, wi).layout.window_h);
        let mut s = menu.surface.borrow_mut();
        s.lay_out(self.renderer.font_mut(), &menu, window);
        Some(f(&mut s))
    }

    /// What a press at `(x, y)` lands on in the open menu.
    pub(super) fn menu_press(&mut self, wi: usize, x: f64, y: f64) -> Option<ContextMenuHit> {
        self.with_menu(wi, |s| s.press(x, y))
    }

    /// Forget everything the pointer was on in a window: its chrome,
    /// its open panel, its context menu, in that order.
    pub(super) fn clear_hover(&mut self, wi: usize) -> [bool; 3] {
        let ask = self.notices.unhover();
        let w = &mut win!(self, wi);
        let chrome = w.render.chrome_pointer_leave() | ask;
        let mut panel = w.settings_surface.borrow_mut().kept.surface.pointer_leave();
        panel |= w.layout_surface.borrow_mut().kept.surface.pointer_leave();
        panel |= w.shortcuts_surface.borrow_mut().kept.surface.pointer_leave();
        if let Some(modal) = w.cc_usage_modal.as_mut() {
            panel |= modal.surface.borrow_mut().kept.surface.pointer_leave();
        }
        if let Some(p) = w.helpers_panel.as_ref() {
            panel |= p.surface.borrow_mut().kept.surface.pointer_leave();
        }
        if let Some(p) = w.process_panel.as_mut() {
            panel |= p.surface.borrow_mut().kept.surface.pointer_leave();
        }
        let menu = w.context_menu.as_ref().is_some_and(|m| m.surface.borrow_mut().kept.surface.pointer_leave());
        w.needs_render |= chrome || panel || menu;
        [chrome, panel, menu]
    }

    /// A move to a point outside the window is the pointer leaving it:
    /// nothing in the window is under it any more.  `mouseMoved:` stops
    /// at the window's edge, so without this the last control the
    /// pointer crossed stayed lit.  True for every move outside.
    pub(super) fn pointer_left(&mut self, wi: usize, x_phys: f64, y_phys: f64) -> bool {
        match win!(self, wi).pointer_to(x_phys, y_phys) {
            Crossing::Inside => return false,
            Crossing::StillOutside => return true,
            Crossing::Left => {}
        }
        let id = win!(self, wi).window_id;
        let [chrome, panel, menu] = self.clear_hover(wi);
        lx_event!(
            "POINTER_LEFT",
            "the pointer left the window",
            window_id = id,
            chrome = chrome as u32,
            panel = panel as u32,
            menu = menu as u32
        );
        true
    }
}

/// Where a move took the pointer, against where the last one left it.
#[derive(Debug, PartialEq)]
pub(super) enum Crossing {
    Inside,
    /// Out of the window from inside it.
    Left,
    /// Out again: the key window hears every move, wherever it is.
    StillOutside,
}

impl WindowState {
    fn pointer_to(&mut self, x_phys: f64, y_phys: f64) -> Crossing {
        let inside = (0.0..self.w_phys).contains(&x_phys) && (0.0..self.h_phys).contains(&y_phys);
        match (std::mem::replace(&mut self.pointer_inside, inside), inside) {
            (_, true) => Crossing::Inside,
            (true, false) => Crossing::Left,
            (false, false) => Crossing::StillOutside,
        }
    }
}

#[cfg(test)]
mod tests {
    use marspot::commands::{Chord, Key, CMD};
    use marspot_term::test_env::sandbox_state_dir;

    use super::super::window_state_tests::{app_with, win};
    use super::*;

    const OUTSIDE: (f64, f64) = marspot::app_pointer::OUTSIDE;

    fn centre(r: marspot_term::layout::Rect) -> (f64, f64) {
        (r.x + r.w * 0.5, r.y_top + r.h * 0.5)
    }

    fn press(app: &mut CoreApp, c: char, mods: u8) {
        let chord = Chord { key: Key::Char(c), mods };
        app.key(0, chord.key_event(), chord.modifiers());
    }

    fn app(sandbox: &marspot_term::test_env::StateSandbox) -> CoreApp {
        let mut app = app_with(sandbox, vec![win(1, vec![Pane::new_vacant(10, 80, 24)])]);
        app.rebuild_layout(0);
        app
    }

    #[test]
    fn a_toolbar_button_goes_dark_when_the_pointer_leaves_the_window() {
        let sandbox = sandbox_state_dir();
        let mut app = app(&sandbox);
        let (x, y) = centre(app.windows[0].layout.settings_button_rect);
        app.windows[0].needs_render = false;
        app.mouse_moved(0, x, y);
        assert!(app.windows[0].needs_render, "the lit button is owed a frame");
        app.windows[0].needs_render = false;
        app.mouse_moved(0, x + 1.0, y);
        assert!(!app.windows[0].needs_render, "the same button under the pointer is owed nothing");
        app.mouse_moved(0, OUTSIDE.0, OUTSIDE.1);
        assert!(app.windows[0].needs_render, "the unlit button is owed a frame");
        assert!(!app.windows[0].render.chrome_pointer_leave(), "nothing was left lit");
        // Just past the far corner is outside too; the corner pixel is not.
        let (w, h) = (app.windows[0].w_phys, app.windows[0].h_phys);
        assert!(app.pointer_left(0, w, h - 1.0) && app.pointer_left(0, w - 1.0, h));
        assert!(!app.pointer_left(0, w - 1.0, h - 1.0) && !app.pointer_left(0, 0.0, 0.0));
    }

    #[test]
    fn an_open_panels_controls_go_dark_when_the_pointer_leaves_or_the_app_resigns() {
        let sandbox = sandbox_state_dir();
        let mut app = app(&sandbox);
        let top = app.windows[0].layout.top_inset;
        let lit = |app: &CoreApp| {
            let w = &app.windows[0];
            w.settings_surface.borrow().kept.surface.interaction.hovered.is_some()
                || w.layout_surface.borrow().kept.surface.interaction.hovered.is_some()
        };
        for (c, mods, kind) in [(',', CMD, SurfaceKind::Settings), ('l', CMD | marspot::commands::SHIFT, SurfaceKind::Layout)] {
            press(&mut app, c, mods);
            let (x, y) = centre(PanelChrome::new(app.panel_frame(0, kind), top).close);
            app.mouse_moved(0, x, y);
            assert!(lit(&app), "{kind:?}: the close button lights under the pointer");
            app.mouse_moved(0, OUTSIDE.0, OUTSIDE.1);
            assert!(!lit(&app), "{kind:?}: and goes dark when the pointer leaves");
            app.mouse_moved(0, x, y);
            assert_eq!(app.clear_hover(0), [false, true, false], "{kind:?}: resigning clears it too");
            assert!(!lit(&app));
            assert_eq!(app.clear_hover(0), [false; 3], "nothing is left to clear");
        }
    }

    /// A panel closed with the pointer on its close button used to keep
    /// the button lit: the next leave of the window cleared the closed
    /// panel again, and reopening it showed the button lit before the
    /// pointer had moved.
    #[test]
    fn a_closed_panel_keeps_nothing_lit_however_it_closed() {
        let sandbox = sandbox_state_dir();
        let mut app = app(&sandbox);
        let top = app.windows[0].layout.top_inset;
        let shift = marspot::commands::SHIFT;
        let state = |app: &CoreApp, kind: SurfaceKind| {
            let w = &app.windows[0];
            let i = match kind {
                SurfaceKind::Settings => w.settings_surface.borrow().kept.surface.interaction.clone(),
                SurfaceKind::Layout => w.layout_surface.borrow().kept.surface.interaction.clone(),
                SurfaceKind::Shortcuts => w.shortcuts_surface.borrow().kept.surface.interaction.clone(),
                _ => unreachable!(),
            };
            (i.hovered, i.pressed, i.focused)
        };
        let kinds = [(',', CMD, SurfaceKind::Settings), ('l', CMD | shift, SurfaceKind::Layout), ('/', CMD, SurfaceKind::Shortcuts)];
        for (c, mods, kind) in kinds {
            for how in ["close button", "escape", "toggle"] {
                press(&mut app, c, mods);
                assert_eq!(app.windows[0].panels.open(), Some(kind), "{kind:?} opens");
                let (x, y) = centre(PanelChrome::new(app.panel_frame(0, kind), top).close);
                app.mouse_moved(0, x, y);
                assert!(state(&app, kind).0.is_some(), "{kind:?}: the close button lights under the pointer");
                match how {
                    "close button" => {
                        app.mouse_down(0, x, y, Modifiers::default());
                        app.mouse_up(0, 1, x, y);
                    }
                    "escape" => {
                        let chord = Chord { key: Key::Esc, mods: 0 };
                        app.key(0, chord.key_event(), chord.modifiers());
                    }
                    _ => press(&mut app, c, mods),
                }
                assert_eq!(app.windows[0].panels.open(), None, "{kind:?} closes by {how}");
                assert_eq!(state(&app, kind), (None, None, None), "{kind:?} by {how}: nothing is kept lit");
                assert_eq!(app.clear_hover(0), [false; 3], "{kind:?} by {how}: a leave finds nothing to clear");
                press(&mut app, c, mods);
                assert_eq!(state(&app, kind).0, None, "{kind:?} by {how}: reopened with nothing lit");
                press(&mut app, c, mods);
            }
        }
    }

    /// The key window hears every move outside it, and each one used to
    /// clear the window again and log `POINTER_LEFT`.
    #[test]
    fn leaving_the_window_is_one_crossing_however_many_moves_follow() {
        let mut w = win(1, Vec::new());
        let mut crossings = Vec::new();
        for (x, y) in [(10.0, 10.0), (-1.0, 10.0), (-5.0, 10.0), (900.0, 700.0), (10.0, 10.0), (20.0, 20.0), (10.0, -1.0), (-9.0, -9.0)] {
            crossings.push(w.pointer_to(x, y));
        }
        use Crossing::*;
        assert_eq!(crossings, [Inside, Left, StillOutside, StillOutside, Inside, Inside, Left, StillOutside]);
    }

    #[test]
    fn a_window_never_entered_is_not_left() {
        let mut w = win(1, Vec::new());
        assert_eq!(w.pointer_to(-1.0, -1.0), Crossing::StillOutside);
    }

    #[test]
    fn moves_after_the_leaving_cost_no_frame() {
        let sandbox = sandbox_state_dir();
        let mut app = app(&sandbox);
        let (x, y) = centre(app.windows[0].layout.settings_button_rect);
        app.mouse_moved(0, x, y);
        app.mouse_moved(0, OUTSIDE.0, OUTSIDE.1);
        assert!(!app.windows[0].render.chrome_pointer_leave(), "the leaving cleared the button");
        app.windows[0].needs_render = false;
        for i in 0..10 {
            assert!(app.pointer_left(0, OUTSIDE.0 - i as f64, OUTSIDE.1), "a move outside is still outside");
        }
        assert!(!app.windows[0].needs_render);
    }
}

