//! Reopening the windows the last session had.

use super::*;

impl ShellApp {
    /// Reopen a window the last session had, at the geometry entry
    /// `frame_index` of `window-state.bin`.
    ///
    /// The core drives this: it read the layout file and knows how
    /// many windows there were, while L1 owns the windows and their
    /// ids.  An index past the end of the geometry file (the two files
    /// disagreeing after a crash between writes) is not an error —
    /// the window opens at the default rect and the panes still land.
    pub(super) fn restore_window(&mut self, frame_index: u32) {
        // Only the FIRST core of this launch restores windows.  A
        // replacement core (silent update, crash respawn) reads the
        // same saved file and asks again — honouring that would stack
        // a second copy of every window on top of the ones already
        // open.  L1 owns windows, so L1 is where that judgement
        // belongs; the core cannot tell whether it is the first one.
        //
        // Keyed on the core generation rather than on "have we
        // restored yet", because a cold launch sends the whole batch
        // in one burst, before any of those windows exist.
        if self.safe_mode {
            lx_warn!(
                "shell.window.restore_refused_safe_mode",
                "safe-mode boot restores no extra windows",
                frame_index = frame_index
            );
            return;
        }
        // A window closed since is not asked for: the core dropped its
        // record by key before it counted a slot.
        if self.core_generation > 1 {
            lx_event!(
                "WINDOW_RESTORE_IGNORED",
                "not a cold launch; the windows are already open",
                frame_index = frame_index,
                windows = self.windows.len()
            );
            return;
        }
        let frame = marspot::state::read_windows()
            .and_then(|v| v.into_iter().nth(frame_index as usize))
            .filter(|w| w.w > 50.0 && w.h > 50.0)
            .map(|w| (w.x, w.y, w.w, w.h));
        if frame.is_none() {
            lx_warn!(
                "shell.window.restore_no_frame",
                "no saved geometry for this window; opening at default rect",
                frame_index = frame_index
            );
        }
        self.open_window_with_frame(frame, Some(frame_index as usize));
        lx_event!(
            "WINDOW_RESTORE",
            "core asked for a saved window to be reopened",
            frame_index = frame_index
        );
    }
}
