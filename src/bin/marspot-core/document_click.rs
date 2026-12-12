//! Ask the owning agent for a document target when the terminal received
//! a styled label without an OSC 8 destination. A drag remains a selection.
//! A right click asks at once and opens its menu with the answer: the link
//! menu for a target, the pane's own menu for none or for no answer in
//! `MENU_WAIT`.
use super::*;
use marspot_json::{Value, obj};
use std::sync::atomic::{AtomicU64, Ordering};

/// How long a right click waits for the shell's answer: an old shell
/// during an image swap, a restarting one or a lost frame never answers.
const MENU_WAIT: Duration = Duration::from_millis(300);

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
    /// A right click: the answer opens a menu either way.
    menu: bool,
    /// A right click opens the pane's own menu here without an answer.
    deadline: Option<Instant>,
}

impl Click {
    pub(super) fn contains(&self, window: u32, x: f64, y: f64) -> bool {
        self.window == window && (x - self.x).abs() <= 3.0 && (y - self.y).abs() <= 3.0
    }
}

/// Why a press did not become a document click.  Only the ones worth a
/// log line carry the cell: a press in an agent pane, or on an underline.
enum Skip {
    NoCell,
    NoSession,
    NotAgent { at: (u16, u16), underlined: bool, declared: Option<bool> },
    NoLabel { at: (u16, u16), underlined: bool },
}

impl Skip {
    fn describe(&self) -> String {
        match self {
            Skip::NoCell => "no_cell".to_owned(),
            Skip::NoSession => "no_session".to_owned(),
            Skip::NotAgent { at, underlined, declared } => {
                format!("not_agent_pane cell={at:?} underlined={underlined} declared={declared:?}")
            }
            Skip::NoLabel { at, underlined } => {
                format!("no_styled_label cell={at:?} underlined={underlined}")
            }
        }
    }
}

impl CoreApp {
    fn document_region(&self, wi: usize, x: f64, y: f64) -> Result<(u64, DocumentRegion), Skip> {
        let (idx, col, row) = self.cell_pos_at(wi, x, y).ok_or(Skip::NoCell)?;
        let pane = self.shown_pane(wi, idx).ok_or(Skip::NoCell)?;
        let sid = pane.shelld_session_id().ok_or(Skip::NoSession)?;
        let grid = pane.session().grid();
        let offset = pane.render_view_offset(win!(self, wi).focused_idx == idx);
        let underlined = col < grid.cols()
            && row < grid.rows()
            && grid.cell_at_view(offset, col, row).attrs.underline;
        let declared = self.pane_agent_tui.get(&sid).copied();
        if declared != Some(true) {
            return Err(Skip::NotAgent { at: (col, row), underlined, declared });
        }
        let region = region::at(grid, offset, col, row)
            .ok_or(Skip::NoLabel { at: (col, row), underlined })?;
        Ok((sid, region))
    }

    fn document_click_at(&self, wi: usize, x: f64, y: f64, menu: bool) -> Option<Click> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (sid, region) = match self.document_region(wi, x, y) {
            Ok(hit) => hit,
            Err(Skip::NoCell | Skip::NoSession | Skip::NotAgent { underlined: false, .. }) => return None,
            Err(skip) => {
                lx_info!(
                    "core.document_click.skipped",
                    "a press in an agent pane or on an underline asks the agent for no target",
                    window = win!(self, wi).window_id,
                    menu = menu,
                    why = skip.describe()
                );
                return None;
            }
        };
        lx_info!(
            "core.document_click.armed",
            "a press on an agent's styled label; asking for its target on release, or at once for a menu",
            sid = sid,
            menu = menu,
            label = region.label,
            wrapped = region.wrapped.join("|")
        );
        Some(Click {
            id: (u64::from(std::process::id()) << 24)
                | (NEXT.fetch_add(1, Ordering::Relaxed) & 0xff_ffff),
            window: win!(self, wi).window_id,
            sid,
            region,
            x,
            y,
            menu,
            deadline: menu.then(|| Instant::now() + MENU_WAIT),
        })
    }

    pub(super) fn arm_document_click(&mut self, wi: usize, x: f64, y: f64) {
        self.document_click = self.document_click_at(wi, x, y, false);
    }

    /// A right click on an agent's styled label: ask for its target now;
    /// the menu opens with the answer.  False when the press is on no
    /// such label, and the caller opens its menu itself.
    pub(super) fn ask_document_menu(&mut self, wi: usize, x: f64, y: f64) -> bool {
        let Some(c) = self.document_click_at(wi, x, y, true) else {
            return false;
        };
        self.pending_to_shell.push((MsgType::DocumentLinkRequest, document_request(&c)));
        self.document_click = Some(c);
        true
    }

    /// How long the loop may sleep before a right click's wait ends.
    pub(super) fn document_click_wait(&self, now: Instant) -> Option<Duration> {
        Some(self.document_click.as_ref()?.deadline?.saturating_duration_since(now))
    }

    /// A right click with no answer by its deadline opens the pane's own
    /// menu; an answer after that finds no click and opens nothing.
    pub(super) fn expire_document_click(&mut self) {
        let due = self.document_click.as_ref().and_then(|c| c.deadline);
        if !due.is_some_and(|t| t <= Instant::now()) {
            return;
        }
        let Some(c) = self.document_click.take() else {
            return;
        };
        lx_info!(
            "core.document_click.timeout",
            "the shell did not answer a right click on an agent's label in time",
            id = c.id,
            sid = c.sid,
            label = c.region.label
        );
        if let Some(wi) = self.windows.iter().position(|w| w.window_id == c.window) {
            self.open_context_menu(wi, c.x, c.y, None);
        }
    }

    pub(super) fn release_document_click(&mut self, wi: usize, window: u32, x: f64, y: f64) {
        let Some(c) = &self.document_click else {
            return;
        };
        if c.menu {
            return;
        }
        if !c.contains(window, x, y)
            || win!(self, wi).window_id != window
            || !self
                .document_region(wi, x, y)
                .is_ok_and(|(sid, region)| sid == c.sid && region == c.region)
        {
            lx_info!(
                "core.document_click.cancelled",
                "the pointer moved or the label changed between press and release",
                sid = c.sid,
                label = c.region.label
            );
            self.document_click = None;
            return;
        }
        let query = document_request(c);
        self.pending_to_shell.push((MsgType::DocumentLinkRequest, query));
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
        let Some(wi) = self.windows.iter().position(|w| w.window_id == c.window) else {
            return;
        };
        let Some(target) = v.str_at("path") else {
            lx_info!(
                "core.document_click.no_target",
                "the shell found no single target for the label",
                id = c.id,
                sid = c.sid,
                menu = c.menu,
                label = c.region.label
            );
            // a right click shows the pane's own menu when there is no target
            if c.menu {
                self.open_context_menu(wi, c.x, c.y, None);
            }
            return;
        };
        if !self
            .document_region(wi, c.x, c.y)
            .is_ok_and(|(sid, region)| sid == c.sid && region == c.region)
        {
            lx_info!(
                "core.document_click.stale",
                "the label moved before its target arrived",
                id = c.id,
                sid = c.sid,
                menu = c.menu
            );
            // a right click shows the pane's own menu when there is no target
            if c.menu {
                self.open_context_menu(wi, c.x, c.y, None);
            }
            return;
        }
        let link = LinkContext {
            kind: marspot::grid_links::LinkKind::File,
            text: target.to_owned(),
            target: None,
            declared: true,
        };
        self.open_context_menu(wi, c.x, c.y, Some(link));
    }
}

/// The request to the shell for `c`'s target.
fn document_request(c: &Click) -> Vec<u8> {
    lx_info!(
        "core.document_click.requested",
        "asked the shell for the target of an agent's label",
        id = c.id,
        sid = c.sid,
        menu = c.menu,
        label = c.region.label
    );
    let wrapped = c.region.wrapped.iter().map(|part| Value::from(part.as_str())).collect();
    let query = obj([
        ("id", Value::from(c.id as i64)),
        ("sid", Value::from(c.sid as i64)),
        ("label", Value::from(c.region.label.as_str())),
        ("wrapped", Value::Arr(wrapped)),
        ("row_prefix", Value::from(c.region.row_prefix.as_str())),
        ("row_suffix", Value::from(c.region.row_suffix.as_str())),
    ]);
    query.to_json().into_bytes()
}

#[cfg(test)]
#[path = "document_click/menu_tests.rs"]
mod menu_tests;
