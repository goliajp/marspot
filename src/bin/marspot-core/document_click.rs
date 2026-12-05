//! Ask the owning agent for a document target when the terminal received
//! a styled label without an OSC 8 destination. A drag remains a selection.
use super::*;
use marspot_json::{Value, obj};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
pub(super) struct Click {
    id: u64,
    window: u32,
    sid: u64,
    label: String,
    x: f64,
    y: f64,
}

impl CoreApp {
    fn document_label(&self, wi: usize, x: f64, y: f64) -> Option<(u64, String)> {
        let (idx, col, row) = self.cell_pos_at(wi, x, y)?;
        let pane = self.shown_pane(wi, idx)?;
        let sid = pane.shelld_session_id()?;
        if self.pane_agent_tui.get(&sid) != Some(&true) {
            return None;
        }
        let grid = pane.session().grid();
        let offset = pane.render_view_offset(win!(self, wi).focused_idx == idx);
        let cell = |c| grid.cell_at_view(offset, c, row);
        // The trailing half of a wide glyph need not carry its decoration.
        let col = if cell(col).ch == '\0' {
            col.saturating_sub(1)
        } else {
            col
        };
        let attrs = cell(col).attrs;
        if !attrs.underline || attrs.invisible() || attrs.link_id() != 0 {
            return None;
        }
        let within = |c| {
            let v = cell(c);
            v.ch == '\0' || (v.attrs.underline && !v.attrs.invisible() && v.attrs.fg == attrs.fg)
        };
        let mut start = col;
        while start > 0 && within(start - 1) {
            start -= 1;
        }
        let mut label = String::new();
        for c in (start..grid.cols()).take_while(|&c| within(c)) {
            let v = cell(c);
            if let Some(cluster) = grid.cluster_text(&v) {
                label.push_str(cluster);
            } else if v.ch != '\0' {
                label.push(v.ch);
            }
        }
        let label = label.trim();
        (!label.is_empty() && label.len() <= 2048).then(|| (sid, label.to_owned()))
    }

    pub(super) fn arm_document_click(&mut self, wi: usize, x: f64, y: f64) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if let Some((sid, label)) = self.document_label(wi, x, y) {
            self.document_click = Some(Click {
                id: (u64::from(std::process::id()) << 24)
                    | (NEXT.fetch_add(1, Ordering::Relaxed) & 0xff_ffff),
                window: win!(self, wi).window_id,
                sid,
                label,
                x,
                y,
            });
        }
    }

    pub(super) fn release_document_click(&mut self, wi: usize, window: u32, x: f64, y: f64) {
        let Some(c) = &self.document_click else {
            return;
        };
        if c.window != window
            || win!(self, wi).window_id != window
            || (x - c.x).abs() > 3.0
            || (y - c.y).abs() > 3.0
        {
            self.document_click = None;
            return;
        }
        let query = obj([
            ("id", Value::from(c.id as i64)),
            ("sid", Value::from(c.sid as i64)),
            ("label", Value::from(c.label.as_str())),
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
        if self.document_label(wi, c.x, c.y) != Some((c.sid, c.label)) {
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
