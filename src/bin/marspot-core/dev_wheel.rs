//! Dev seam, sandbox only: one log line per wheel event, with where
//! the open settings panel's content and the focused pane's view were
//! before and after it, so a test can tell which way a real wheel
//! moved each of them.

use std::sync::OnceLock;

use super::*;

/// What the wheel can move, as it was before an event.
pub(crate) struct WheelSpot {
    panel: Option<SurfaceKind>,
    settings_y: f64,
    view_offset: u16,
}

fn armed() -> bool {
    static ARMED: OnceLock<bool> = OnceLock::new();
    *ARMED.get_or_init(|| std::env::var_os("MARSPOT_DEV_SANDBOX").is_some())
}

impl CoreApp {
    fn wheel_spot(&self, wi: usize) -> WheelSpot {
        let w = &win!(self, wi);
        let idx = w.focused_idx;
        WheelSpot {
            panel: w.panels.open(),
            settings_y: w.settings_modal_scroll.px(),
            view_offset: if idx < w.panes.len() { self.shown(wi, idx).view_offset() } else { 0 },
        }
    }

    /// Where things are before a wheel event; `None` outside a sandbox.
    pub(crate) fn dev_wheel_before(&self, wi: usize) -> Option<WheelSpot> {
        armed().then(|| self.wheel_spot(wi))
    }

    pub(crate) fn dev_wheel_after(&mut self, wi: usize, dy: f64, precise: bool, before: WheelSpot) {
        let after = self.wheel_spot(wi);
        let cell_h = self.renderer.cell_dims().1;
        let cfg = marspot::ui::scroll_config();
        let settings_max = if before.panel == Some(SurfaceKind::Settings) {
            let rect = self.settings_modal_rect(wi);
            let mut measure = marspot::ui::components::controls::font_measure(self.renderer.font_mut());
            marspot::ui::components::settings_modal::max_scroll(rect, &marspot::settings::get(), &mut measure)
        } else {
            0.0
        };
        let idx = win!(self, wi).focused_idx;
        let scrollback =
            if idx < win!(self, wi).panes.len() { self.shown(wi, idx).session().l3_scrollback_len() } else { 0 };
        lx_event!(
            "DEV_WHEEL",
            "a wheel event and what it moved (dev seam)",
            dy = dy,
            precise = precise as u32,
            cell_h = cell_h,
            invert = cfg.0 as u32,
            factor = cfg.1,
            rows = marspot::ui::wheel_rows(dy, precise, cell_h, cfg),
            panel = before.panel.map_or("none", SurfaceKind::name),
            settings_y_before = before.settings_y,
            settings_y_after = after.settings_y,
            settings_max = settings_max,
            view_offset_before = before.view_offset as u32,
            view_offset_after = after.view_offset as u32,
            scrollback = scrollback as u32
        );
    }
}
