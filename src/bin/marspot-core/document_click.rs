//! Ask the owning agent for a document target when the terminal received
//! a styled label without an OSC 8 destination. A drag remains a selection.
use super::*;
use marspot_json::{Value, obj};
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "document_click/region.rs"]
mod region;
use region::DocumentRegion;

#[derive(Debug)]
pub(super) struct Click {
    id: u64,
    window: u32,
    sid: u64,
    region: DocumentRegion,
    x: f64,
    y: f64,
}

impl Click {
    pub(super) fn contains(&self, window: u32, x: f64, y: f64) -> bool {
        self.window == window && (x - self.x).abs() <= 3.0 && (y - self.y).abs() <= 3.0
    }
}

impl CoreApp {
    fn document_region(&self, wi: usize, x: f64, y: f64) -> Option<(u64, DocumentRegion)> {
        let (idx, col, row) = self.cell_pos_at(wi, x, y)?;
        let pane = self.shown_pane(wi, idx)?;
        let sid = pane.shelld_session_id()?;
        if self.pane_agent_tui.get(&sid) != Some(&true) {
            return None;
        }
        let grid = pane.session().grid();
        let offset = pane.render_view_offset(win!(self, wi).focused_idx == idx);
        Some((sid, region::at(grid, offset, col, row)?))
    }

    pub(super) fn arm_document_click(&mut self, wi: usize, x: f64, y: f64) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if let Some((sid, region)) = self.document_region(wi, x, y) {
            self.document_click = Some(Click {
                id: (u64::from(std::process::id()) << 24)
                    | (NEXT.fetch_add(1, Ordering::Relaxed) & 0xff_ffff),
                window: win!(self, wi).window_id,
                sid,
                region,
                x,
                y,
            });
        }
    }

    pub(super) fn release_document_click(&mut self, wi: usize, window: u32, x: f64, y: f64) {
        let Some(c) = &self.document_click else {
            return;
        };
        if !c.contains(window, x, y)
            || win!(self, wi).window_id != window
            || !self
                .document_region(wi, x, y)
                .is_some_and(|(sid, region)| sid == c.sid && region == c.region)
        {
            self.document_click = None;
            return;
        }
        let query = obj([
            ("id", Value::from(c.id as i64)),
            ("sid", Value::from(c.sid as i64)),
            ("label", Value::from(c.region.label.as_str())),
            (
                "wrapped",
                Value::Arr(
                    c.region
                        .wrapped
                        .iter()
                        .map(|part| Value::from(part.as_str()))
                        .collect(),
                ),
            ),
            ("row_prefix", Value::from(c.region.row_prefix.as_str())),
            ("row_suffix", Value::from(c.region.row_suffix.as_str())),
        ]);
        self.pending_to_shell
            .push((MsgType::DocumentLinkRequest, query.to_json().into_bytes()));
    }

    pub(super) fn document_menu(&mut self, reply: &str) {
        let Ok(v) = marspot_json::parse(reply) else {
            return;
        };
        let Some(c) = &self.document_click else {
            return;
        };
        if v.get("id").and_then(Value::i64) != Some(c.id as i64) {
            return;
        }
        let Some(c) = self.document_click.take() else {
            return;
        };
        let Some(target) = v.str_at("path") else {
            return;
        };
        let Some(wi) = self.windows.iter().position(|w| w.window_id == c.window) else {
            return;
        };
        if self.document_region(wi, c.x, c.y) != Some((c.sid, c.region)) {
            return;
        }
        let link = LinkContext {
            kind: marspot::grid_links::LinkKind::File,
            text: target.to_owned(),
            target: None,
            declared: true,
        };
        let items = self.build_link_menu_items(&link);
        let region = self.resolve_context_region(wi, c.x, c.y);
        win!(self, wi).context_menu = Some(ContextMenuState {
            items: items.into(),
            anchor_x: marspot::ui::Units::from_px(c.x),
            anchor_y: marspot::ui::Units::from_px(c.y),
            region,
            surface: Default::default(),
            link: Some(link),
        });
        win!(self, wi).needs_render = true;
    }
}
