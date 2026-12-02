//! Pane session lifecycle: spawning, the per-session silent update, retiring and closing.

use super::*;

impl CoreApp {
    pub(super) fn spawn_session(&mut self, wi: usize) {
        let from = self
            .focused_shown(wi)
            .and_then(|p| p.shelld_session_id())
            .map(live_cwd_of)
            .unwrap_or_default();
        self.spawn_session_at(wi, from);
    }

    /// A new pane at the end of window `wi`, its shell in `from`
    /// (empty: `$HOME`).  The id it got, or `None` when none was made.
    pub(super) fn spawn_session_at(&mut self, wi: usize, from: String) -> Option<u64> {
        if win!(self, wi).panes.len() >= SESSION_COUNT_HARD_CAP {
            return None;
        }
        let (cols, rows) = win!(self, wi)
            .layout
            .cells
            .get(win!(self, wi).panes.len())
            .or_else(|| win!(self, wi).layout.cells.first())
            .map(|c| (c.cols, c.rows))
            .unwrap_or((INITIAL_COLS, INITIAL_ROWS));
        // RFC-003 step 3a: L2 allocates the session id itself via
        // the on-disk registry (sessions/.next_id with flock), no
        // L4 round-trip.
        // The spawn itself runs off-loop; this only allocates the
        // id (a flock + a directory scan) and pushes a "starting…"
        // slot.  Clicking [+] used to freeze every pane for as long
        // as the new L3 took to register and handshake.
        match allocate_next_session_id().map(|id| {
            spawn_l3_pane_async(cols, rows, id, from, &self.event_tx)
        }) {
            Ok(pane) => {
                let new_sid = pane.shelld_session_id();
                win!(self, wi).panes.push(pane);
                // One-shot resolve so the title strip lands
                // populated on the new pane's first paint instead
                // of showing its ordinal until the next sweep.
                // shell_child_pid may not be written yet on this
                // very tick — then this is a no-op and the sweep
                // picks the pane up within CWD_SWEEP_INTERVAL.
                if let Some(sid) = new_sid {
                    self.resolve_pane_cwd(sid);
                }
                self.save_session_state();
                new_sid
            }
            Err(e) => {
                lx_error!("core.spawn.l3_failed", &format!("{e}"));
                None
            }
        }
    }

    /// Per-session silent update: promote the staged `marspot-session`
    /// into `current/`, then ask every live L3 pane to execv itself into
    /// it.  Skips panes that have exited.
    pub(super) fn swap_idle_l3(&mut self) {
        // Each L3 execs itself into the new image, keeping its pid, PTY
        // and listener; L2 only asks (see `session_signal::ask_to_update`).
        match marspot::updater::promote_pending_session() {
            Ok(true) => lx_event!(
                "SESSION_PROMOTE",
                "promoted staged marspot-session → current/ for swap"
            ),
            Ok(false) => {}
            Err(e) => lx_error!("core.promote.swap_failed", &format!("{e}")),
        }
        let asked = self.ask_every_l3_to_update();
        lx_event!(
            "L3_SWAP_FANOUT",
            "asked every L3 not on current/marspot-session to move to it",
            n_asked = asked
        );
    }

    /// Ask every live L3, drawn or not, to move to the staged build.
    /// Returns how many were asked.
    pub(super) fn ask_every_l3_to_update(&mut self) -> usize {
        marspot::session_signal::ask_all_to_update(self.panes_mut())
    }

    /// Retire the session behind a pane: close its L3 and shm regions,
    /// and forget the sid-keyed caches.
    ///
    /// Takes the id and kind by value rather than a `&Pane` so the
    /// caller does not hold a borrow of `windows` across the call —
    /// and so closing one pane and closing a whole window can share
    /// the teardown while keeping their own bookkeeping.
    ///
    /// A live L3 ends and removes its own registry dir (which holds the
    /// bytelog, so the slot cannot replay if a later L3 picks the same
    /// id); see `session_close`.
    pub(super) fn retire_pane_session(&mut self, id: u64, is_l3: bool) {
        if is_l3 {
            marspot::session_close::close_session(id);
        }
        // F3+5 — drop cached cwd state so it can't leak past the pane.
        // The same id may eventually be reused; a fresh pane gets a
        // fresh resolve.
        unwatched::set(id, false);
        self.pane_cwds.remove(&id);
        // a child in a window counts too; counted again on the next turn
        self.pane_control.shadows.family.forget(id);
        self.pane_control.shadows.family.counted = false;
        self.shell_child_pids.remove(&id);
        self.pane_badges.remove(&id);
        self.pane_control.kept_marks.remove(&id);
        self.notices.busy.forget(id);
        self.notices.countdown.forget(id);
        self.strips.forget(id);
        self.pane_control.strips.forget(id);
        self.pane_control.shadows.early.forget(id);
        self.pane_titles.remove(&id);
        self.esc_history.remove(&id);
    }

    /// End the session behind `panes[idx]` of window `wi`, the pane
    /// itself left in place: what closing a pane and closing its
    /// window both do to it.
    pub(super) fn end_pane_session(&mut self, wi: usize, idx: usize) {
        let Some(id) = win!(self, wi).panes[idx].shelld_session_id() else { return };
        let pane = &win!(self, wi).panes[idx];
        let (is_l3, gone) = (pane.is_l3(), pane.is_exited());
        self.retire_pane_session(id, is_l3);
        // a spawn may still land, and is closed then
        if !is_l3 {
            self.pane_control.shadows.closed.note(id);
        }
        // a slot whose session is lost
        if !is_l3 && gone {
            marspot::session_close::close_dead_session(id);
        }
    }

    /// End every pane of window `wi` as closing it would; how many
    /// had a session.
    pub(super) fn end_window_panes(&mut self, wi: usize) -> usize {
        marspot_term::kept_panes::refresh();
        let mut ended = 0;
        for idx in 0..win!(self, wi).panes.len() {
            self.unview(wi, idx);
            let Some(sid) = win!(self, wi).panes[idx].shelld_session_id() else { continue };
            if marspot_term::kept_panes::known(sid) {
                crate::notices::close_ask::forget_kept(sid);
            }
            self.end_pane_session(wi, idx);
            ended += 1;
        }
        ended
    }

    /// Terminate `panes[idx]` and keep all parallel state in sync.
    /// Caller refuses the call when it would leave zero sessions.
    pub(super) fn close_session(&mut self, wi: usize, idx: usize) {
        // A pane closing invalidates any armed drag's index math.
        self.pane_drag = None;
        self.scrollbar_drag = None;
        if idx >= win!(self, wi).panes.len() {
            return;
        }
        self.unview(wi, idx);
        self.end_pane_session(wi, idx);
        let (pc, pr) = {
            let g = win!(self, wi).panes[idx].session().grid();
            (g.cols(), g.rows())
        };
        win!(self, wi).panes.remove(idx);
        if win!(self, wi).panes.is_empty() {
            // Closing the window is L1's call and arrives a few frames
            // from now (`close_window_if_emptied`).  Until then the
            // window is still on screen and still being rendered, and
            // every pane lookup here indexes rather than `get`s — so
            // leave the same dormant placeholder a moved-out pane
            // leaves.  It renders as an empty slot and is not restored.
            win!(self, wi).panes.push(Pane::new_dormant(pc, pr));
        }
        if !win!(self, wi).panes.is_empty() {
            if win!(self, wi).focused_idx == idx {
                win!(self, wi).focused_idx = idx.min(win!(self, wi).panes.len() - 1);
            } else if win!(self, wi).focused_idx > idx {
                win!(self, wi).focused_idx -= 1;
            }
        } else {
            win!(self, wi).focused_idx = 0;
        }
        if let Some(sel) = win!(self, wi).selection {
            if sel.session_idx == idx {
                win!(self, wi).selection = None;
                win!(self, wi).selection_dragging = false;
            } else if sel.session_idx > idx {
                win!(self, wi).selection = Some(Selection {
                    session_idx: sel.session_idx - 1,
                    ..sel
                });
            }
        }
        self.save_session_state();
        self.close_window_if_emptied(wi);
    }

    /// A window whose last pane the user just closed goes away with it
    /// — and if it was the last window, so does marspot.
    ///
    /// Nothing here is remembered: emptying the last window wipes
    /// the saved layout so the next launch opens a fresh default
    /// window rather than resurrecting what was just dismantled.
    ///
    /// L1 owns windows and app teardown, so both cases are a request.
    pub(super) fn close_window_if_emptied(&mut self, wi: usize) {
        if wi >= self.windows.len() {
            return;
        }
        if win!(self, wi).panes.iter().any(|p| !p.is_dormant()) {
            return;
        }
        let window_id = win!(self, wi).window_id;
        if self.only_window_left(wi) {
            // The app is going away.  Drop the layout first: L1 tears
            // the core down moments after the request lands, and a
            // save racing that would restore an empty window.
            self.layout_discarded = true;
            if let Err(e) = marspot::state::clear() {
                lx_warn!("core.state_file.clear_failed", &format!("{e}"));
            }
            lx_event!(
                "WINDOW_EMPTY_LAST",
                "last pane of the last window closed — asking L1 to quit",
                window_id = window_id
            );
        } else {
            lx_event!(
                "WINDOW_EMPTY",
                "last pane closed — asking L1 to close the window",
                window_id = window_id
            );
        }
        self.pending_to_shell.push((
            MsgType::WindowCloseRequest,
            marspot::shell_proto::encode_window_close_request(window_id),
        ));
    }
}

#[cfg(test)]
#[path = "close_window_tests.rs"]
mod close_window_tests;
