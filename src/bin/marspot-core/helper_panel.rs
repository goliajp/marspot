//! The helper panel, and what the chrome says about shadow panes: the
//! `+N` after a pane's title and the sidebar's count.
//!
//! Both are derived from whose child each pane is, shown or not
//! (`helper_family.rs`), less the rows the user cleared
//! (`helper_strip/count.rs`).  The parents are taken again when the
//! shadows or a parent change, the panel's rows when the shadows, a
//! title or the deny list do, and how long a pane has run when the
//! panel is drawn.  Nothing here wakes the loop by itself.
//!
//! The core moves a pane to a window itself; closing and denying are
//! the shell's (`HelperPanelAct`).

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use marspot::control_deny::Cover;
use marspot::fs_watch::Watcher;
use marspot::shell_proto::{CwdControl, HelperPanelAct, PanelAct, encode_helper_panel_act};
use marspot::ui::components::helpers_view::{self, Ask, Control, HelperGroup, HelperRow, HelpersRender, HelpersSurface};

use super::*;

#[path = "helper_dismissed.rs"]
mod dismissed;
#[path = "helper_family.rs"]
mod family;
#[path = "helper_panel_move.rs"]
mod moves;
pub(super) use dismissed::Dismissed;
pub(super) use family::Family;

/// The badge menu's row that opens the panel: the core's own, outside
/// every plugin's range.
pub(super) const MENU_TAG: u32 = 0x6000_0000;
/// The badge menu's row that leaves the pane's view.
pub(super) const BACK_TAG: u32 = MENU_TAG + 1;

/// Set by the deny list's watcher.
static DENY_CHANGED: AtomicBool = AtomicBool::new(false);

/// The open panel's data.
pub(super) struct HelperPanelState {
    /// The session it is of; 0: every session.
    pub(super) of: u64,
    /// The rows last drawn: read again only for a frame.
    groups: Rc<Vec<HelperGroup>>,
    stale: bool,
    /// Where its top edge was first drawn, undragged, and in a window of
    /// what size: there it stays while its height changes.
    top: Option<(f64, (f64, f64))>,
    scroll: marspot::ui::Units,
    pub(super) surface: Rc<std::cell::RefCell<HelpersSurface>>,
    /// The deny list, watched while its state is on screen.
    _deny: Option<Watcher>,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What the registry says of `sid`: its shell's pid and directory.
fn shell_of(sid: u64) -> (Option<i32>, String) {
    let Ok(e) = session_registry::read_session_entry(sid) else { return (None, String::new()) };
    let pid = (e.shell_child_pid > 1).then_some(e.shell_child_pid);
    let cwd = pid.and_then(|p| marspot::pidtree::pane_cwd_under(p, e.pid)).map_or(e.cwd, |p| p.to_string_lossy().into_owned());
    (pid, cwd)
}

fn full_name(sid: u64, cwd: &str) -> String {
    marspot::pane_name::PaneRef::new(sid, cwd.to_string()).full_name()
}

impl CoreApp {
    /// A shadow pane came, went or moved, or a pane's parent changed:
    /// count again, and draw what says so.
    pub(super) fn shadows_changed(&mut self) {
        let hidden: Vec<u64> = self.shadows.iter().filter_map(Pane::shelld_session_id).collect();
        let shown: Vec<u64> = self.windows.iter().flat_map(|w| w.panes.iter()).filter_map(Pane::shelld_session_id).collect();
        hidden.iter().for_each(|sid| Self::note_pane_code(*sid));
        self.pane_control.shadows.family.recount(&hidden, &shown);
        if let Some(record) = self.pane_control.shadows.family.take_record(&hidden) {
            super::shadow_boot::write_hidden_record(&record);
        }
        self.pane_control.shadows.family.dismissed.write_if_changed();
        for w in &mut self.windows {
            w.needs_render = true;
        }
        self.helper_rows_changed();
    }

    /// What an open helper panel shows is to be read again.
    pub(super) fn helper_rows_changed(&mut self) {
        for w in &mut self.windows {
            if let Some(p) = w.helpers_panel.as_mut() {
                p.stale = true;
                w.needs_render = true;
            }
        }
    }

    /// Once per loop turn: the parents at boot, the cleared rows as the
    /// shell's runs go on, and a deny list that changed under an open
    /// panel.
    pub(super) fn helper_panel_tick(&mut self) {
        if !self.pane_control.shadows.family.counted {
            self.shadows_changed();
        }
        let (records, windows, shadows) = (&self.pane_control.strips, &self.windows, &self.shadows);
        let live = |sid| windows.iter().flat_map(|w| &w.panes).chain(shadows).any(|p| p.shelld_session_id() == Some(sid));
        self.pane_control.shadows.family.follow_runs(|sid| records.described(sid), live, records.all_told());
        self.pane_control.shadows.family.dismissed.write_if_changed();
        if DENY_CHANGED.swap(false, Ordering::AcqRel) {
            self.helper_rows_changed();
        }
    }

    /// Open the panel for session `of`, or for every session (0).
    pub(super) fn open_helpers(&mut self, wi: usize, of: u64) {
        self.pane_control.shadows.family.opening = of;
        let change = win!(self, wi).panels.show(SurfaceKind::Helpers);
        self.apply_surface_change(wi, change);
    }

    /// The data of the panel that just opened.
    pub(super) fn new_helper_panel(&mut self) -> HelperPanelState {
        let deny = self.watch_deny();
        HelperPanelState {
            of: std::mem::take(&mut self.pane_control.shadows.family.opening),
            groups: Default::default(),
            stale: true,
            top: None,
            scroll: Default::default(),
            surface: Default::default(),
            _deny: deny,
        }
    }

    /// The sessions with shadow panes, the one `of` alone when it is
    /// not 0, each with its rows.
    pub(super) fn helper_groups(&self, of: u64) -> Vec<HelperGroup> {
        let fam = &self.pane_control.shadows.family;
        let mut deny = marspot::control_deny::DenyList::at(marspot::control_deny::path());
        let roots = fam.roots().into_iter().filter(|r| of == 0 || *r == of);
        roots
            .map(|root| {
                let cwd = shell_of(root).1;
                // every pane under it, as its strip and the sidebar list them
                let rows = fam.children(root).into_iter();
                HelperGroup {
                    parent: root,
                    name: full_name(root, &cwd),
                    control: match deny.cover(&cwd) {
                        Cover::Free => Control::Allowed,
                        Cover::Own => Control::Denied,
                        Cover::Above(_) => Control::DeniedAbove,
                    },
                    rows: rows.map(|sid| self.helper_row(sid)).collect(),
                }
            })
            .collect()
    }

    fn helper_row(&self, sid: u64) -> HelperRow {
        let (pid, cwd) = shell_of(sid);
        HelperRow {
            sid,
            parent: self.pane_control.shadows.family.parents.get(&sid).copied().unwrap_or(0),
            name: full_name(sid, &cwd),
            doing: self.doing(sid, self.pane_titles.get(&sid).cloned().unwrap_or(cwd)),
            started_unix: pid.and_then(marspot::pidtree::proc_row).map(|r| r.start_us / 1_000_000),
        }
    }

    /// Read the open panel's rows again if they changed, for the frame
    /// about to show them and for nothing else: until then a press is on
    /// the rows on screen.
    fn refresh_helpers(&mut self, wi: usize) {
        let stale = win!(self, wi).helpers_panel.as_ref().filter(|p| p.stale).map(|p| p.of);
        let Some(of) = stale else { return };
        let groups = Rc::new(self.helper_groups(of));
        if let Some(p) = win!(self, wi).helpers_panel.as_mut() {
            p.groups = groups;
            p.stale = false;
        }
    }

    /// The open panel's frame, of the rows last drawn.
    pub(super) fn helpers_rect(&mut self, wi: usize) -> marspot_term::layout::Rect {
        let mut m = marspot::ui::components::controls::font_measure(self.renderer.font_mut());
        let w = &mut win!(self, wi);
        let groups = w.helpers_panel.as_ref().map(|p| Rc::clone(&p.groups)).unwrap_or_default();
        let mut home = helpers_view::panel_rect(w.w_phys, w.h_phys, &groups, w.layout.top_inset, &mut m);
        let window = (w.w_phys, w.h_phys);
        if let Some((top, _)) = w.helpers_panel.as_ref().and_then(|p| p.top).filter(|t| t.1 == window) {
            home = helpers_view::kept_at(home, top, w.h_phys, w.layout.top_inset);
        }
        let rect = surface_stack::place(home, w.panels.offset(), w.w_phys, w.h_phys, w.layout.top_inset);
        if let Some(p) = w.helpers_panel.as_mut() {
            if !p.stale && p.top.is_none_or(|t| t.1 != window) {
                p.top = Some((home.y_top, window));
            }
            let max = helpers_view::max_scroll(rect, &groups, &mut m);
            p.scroll = marspot::ui::Units::from_px(p.scroll.px().clamp(0.0, max));
        }
        rect
    }

    /// What a frame of the open panel is drawn from.
    fn helpers_render(&mut self, wi: usize) -> Option<HelpersRender> {
        win!(self, wi).helpers_panel.as_ref()?;
        self.refresh_helpers(wi);
        let rect = self.helpers_rect(wi);
        let p = win!(self, wi).helpers_panel.as_ref()?;
        Some(HelpersRender {
            rect,
            scroll: p.scroll.px(),
            groups: Rc::clone(&p.groups),
            now_unix: now_unix(),
            pointer: None,
            surface: Rc::clone(&p.surface),
        })
    }

    /// Give the frame being built the panel, and `wr` the counts its
    /// chrome shows.
    pub(super) fn publish_helpers(&mut self, wi: usize, wr: &mut marspot::render_metal::WindowRender) {
        let panel = self.helpers_render(wi);
        self.renderer.set_helpers_panel(panel);
        let panes = win!(self, wi).panes.iter();
        wr.set_helpers(
            self.helpers_counted(),
            panes.map(|p| p.shelld_session_id().filter(|sid| !self.strips.drawn(*sid)).map_or(0, |sid| self.shadows_counted(sid))),
        );
    }

    pub(super) fn helpers_scroll(&mut self, wi: usize, dy_phys: f64) {
        let rect = self.helpers_rect(wi);
        let mut m = marspot::ui::components::controls::font_measure(self.renderer.font_mut());
        let w = &mut win!(self, wi);
        let Some(p) = w.helpers_panel.as_mut() else { return };
        let max = helpers_view::max_scroll(rect, &p.groups, &mut m);
        p.scroll = marspot::ui::Units::from_px((p.scroll.px() + dy_phys).clamp(0.0, max));
        w.needs_render = true;
    }

    /// Do what a button of the panel asked for.
    pub(super) fn helpers_do(&mut self, wi: usize, ask: Ask) {
        // of the frame that was pressed
        let Some(groups) = win!(self, wi).helpers_panel.as_ref().map(|p| p.surface.borrow().groups()) else { return };
        let row = |i: usize| groups.iter().flat_map(|g| &g.rows).nth(i);
        let mut want = CwdControl::Flip;
        let (sid, act) = match ask {
            Ask::None => return,
            Ask::Move(i) => {
                if let Some(r) = row(i) {
                    self.move_helper_to_window(r.sid, r.parent);
                }
                return;
            }
            Ask::View(i) => {
                if let Some(sid) = row(i).map(|r| r.sid) {
                    self.view_from_panel(wi, sid);
                }
                return;
            }
            Ask::Close(i) => (row(i).map(|r| r.sid), PanelAct::CloseHelper),
            Ask::CloseAll(g) => (groups.get(g).map(|g| g.parent), PanelAct::CloseAllOfParent),
            Ask::Control(g) => {
                let Some(g) = groups.get(g).filter(|g| g.control != Control::DeniedAbove) else { return };
                want = if g.control == Control::Denied { CwdControl::Allow } else { CwdControl::Deny };
                (Some(g.parent), PanelAct::ToggleCwdControl)
            }
        };
        let Some(sid) = sid else { return };
        lx_event!("HELPER_PANEL_ASKED", "the user pressed a button of the helper panel", session = sid, act = format!("{act:?}"));
        self.pending_to_shell.push((MsgType::HelperPanelAct, encode_helper_panel_act(&HelperPanelAct { sid, act, want, parent: 0 })));
    }

    /// A row of a badge's menu was picked: the core's own, or one whose
    /// tag the plugin that made it knows.
    pub(super) fn pick_badge_row(&mut self, wi: usize, sid: u64, tag: u32) {
        win!(self, wi).context_menu = None;
        win!(self, wi).needs_render = true;
        if tag == MENU_TAG {
            self.open_helpers(wi, sid);
            return;
        }
        if tag == BACK_TAG {
            self.view_helper(sid, None);
            return;
        }
        let payload = marspot::shell_proto::encode_pane_badge_menu_action(sid, tag);
        self.pending_to_shell.push((MsgType::PaneBadgeMenuAction, payload));
    }
}

#[cfg(test)]
#[path = "helper_panel_tests.rs"]
mod tests;
