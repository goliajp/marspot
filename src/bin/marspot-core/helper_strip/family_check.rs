//! What the seeded random test of pane families checks after every
//! step: everything shown follows from the panes' state, and which of
//! the ways a strip can be held back or drawn each step went through.

use super::family_world::{all_panes, drawn_at, parent_of, World};
use super::super::*;
use crate::draw::sidebar_tree::RowPane;
use crate::shadows::tests::{drive, wait_for};
use marspot::render::SidebarTree;
use marspot_term::session_registry as reg;

/// How often each way a strip can be held back or drawn was seen.
#[derive(Debug, Default)]
pub(super) struct Branches {
    /// Tall enough, held back while the user types.
    pub typing: usize,
    /// Claude's own list was on the screen under a strip.
    pub own_list: usize,
    /// A pane with panes under it shown only in a minimized window.
    pub minimized: usize,
    /// Tall enough, and the strip was drawn at last.
    pub drawn: usize,
    /// A helper's row stayed listed, as gone, when its pane closed.
    pub closed_kept: usize,
}

/// Everything shown follows from the panes' state.
pub(super) fn check(w: &mut World, step: usize, seen: &mut Branches) {
    let panes = all_panes(&w.app);
    for &sid in &panes {
        let entry = reg::read_session_entry(sid).map_or(0, |e| e.shadow_of);
        assert_eq!(parent_of(&w.app, sid).unwrap_or(0), entry, "step {step}: the core's parent of {sid} is the session's");
    }
    let tops: Vec<u64> = panes.iter().copied().filter(|p| parent_of(&w.app, *p).is_none()).collect();
    let mut total = 0;
    for &p in &tops {
        super::count::assert_counted_as_reached(&w.app, p);
        let kids = w.app.pane_control.shadows.family.children(p);
        total += kids.iter().filter(|k| !w.app.row_dismissed(**k)).count().min(HELPER_STRIP_ROWS);
        if !kids.is_empty() {
            check_reached(w, step, p, seen);
        }
    }
    assert_eq!(super::count::number(w.app.helpers_counted()), total, "step {step}: the sidebar's count is the titles' counts summed");
    for wi in 0..w.app.windows.len() {
        check_sidebar(&mut w.app, wi, step);
    }
}

/// The panes under top pane `p` are reached: from the strip where it is
/// drawn, else from the panel the title's `+N` opens; and a strip that
/// can be drawn is, but while the user types.
fn check_reached(w: &mut World, step: usize, p: u64, seen: &mut Branches) {
    let app = &mut w.app;
    if app.strips.hosts.get(&p).is_some_and(|h| h.native_seen()) {
        seen.own_list += 1;
    }
    let at = app.find_window_pane_by_sid(p);
    if at.is_some_and(|(wi, _)| app.pane_control.shadows.minimized.contains(&app.windows[wi].window_id)) {
        seen.minimized += 1;
    }
    if app.strips.drawn(p) {
        return;
    }
    let kids: Vec<u64> = app.pane_control.shadows.family.children(p).into_iter().filter(|k| !app.row_dismissed(*k)).collect();
    let groups = app.helper_groups(p);
    let listed: Vec<u64> = groups.iter().flat_map(|g| g.rows.iter().map(|r| r.sid)).collect();
    assert!(kids.iter().all(|k| listed.contains(k)), "step {step}: the panel lists every pane under {p}");
    let tall = at.and_then(|(wi, i)| app.windows[wi].layout.cells.get(i).copied()).is_some_and(|c| c.w >= 1.0 && c.rows + c.strip_rows >= 24);
    let Some((wi, _)) = at.filter(|_| tall && !kids.is_empty()) else { return };
    if app.strips.typed.get(&p).is_some_and(|t| t.elapsed() < Duration::from_millis(900)) {
        seen.typing += 1;
        return;
    }
    // only the session taking its new size, and the typing settling, are waited for
    let rx = &w.rx;
    wait_for(&format!("step {step}: {p} is drawn tall enough with panes under it, and its strip"), || {
        drive(app, rx);
        app.strips_tick();
        app.windows[wi].panes.iter_mut().for_each(|p| {
            p.pump();
        });
        app.place_strips(wi);
        app.strips.drawn(p)
    });
    seen.drawn += 1;
}

/// The sidebar's dots say what is shown, and its tree what the parents
/// say.
fn check_sidebar(app: &mut CoreApp, wi: usize, step: usize) {
    app.refresh_sidebar_tree(wi);
    let rows = app.sidebar_rows(wi).to_vec();
    let sid_of = |r: &crate::draw::sidebar_tree::Row| match r.pane {
        RowPane::Slot(i) => app.windows[wi].panes.get(i).and_then(Pane::shelld_session_id),
        RowPane::Other(s) => Some(s),
    };
    let minimized = &app.pane_control.shadows.minimized;
    let shown = |sid| drawn_at(app, sid).is_some_and(|(window, _)| !minimized.contains(&window));
    for (i, r) in rows.iter().enumerate() {
        // a slot holding no session yet says nothing of one
        let Some(sid) = sid_of(r).filter(|s| *s != 0) else { continue };
        assert_eq!(r.hollow, !shown(sid), "step {step}: the dot of {sid}");
        if r.tree != SidebarTree::Top {
            continue;
        }
        let under: Vec<u64> =
            rows[i + 1..].iter().take_while(|r| matches!(r.tree, SidebarTree::Child | SidebarTree::LastChild)).filter_map(sid_of).collect();
        assert_eq!(under, app.pane_control.shadows.family.children(sid), "step {step}: the sidebar under {sid}");
    }
}

/// The panes listed in `root`'s strip.
pub(super) fn listed(app: &CoreApp, root: u64) -> Vec<u64> {
    app.strips.hosts.get(&root).map_or(Vec::new(), |h| (0..h.listed()).filter_map(|i| h.sid_at(i)).collect())
}
