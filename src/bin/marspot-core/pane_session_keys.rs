//! A key for a pane a plugin or the supervisor holds (a PaneSession
//! with the keyboard): routed up to the shell instead of the program.

use marspot::input::{LogicalKey, NamedKey};

use super::*;

impl CoreApp {
    /// A pressed key for the pane in use in window `wi`: whether the
    /// session holding that pane took it.  Esc presses count against the
    /// force-end window: 3 in 5 s force-end the session via
    /// `PaneSessionUserEscape`.
    pub(super) fn pane_session_takes_key(&mut self, wi: usize, event: &MarspotKeyEvent, modifiers: Modifiers) -> bool {
        let Some(active_sid) = self.focused_pane_active_session(wi) else { return false };
        let is_esc = matches!(event.logical, LogicalKey::Named(NamedKey::Escape));
        if is_esc && self.note_escape_for_pane_session(active_sid, std::time::Instant::now()) {
            let payload = marspot::shell_proto::encode_pane_session_user_escape(active_sid);
            self.pending_to_shell.push((MsgType::PaneSessionUserEscape, payload));
            // the pane goes back to normal even if L1 lags
            self.pane_session_end(active_sid);
            return true;
        }
        if !self.pane_session_holds_keys(active_sid) {
            return false;
        }
        let wire = marspot::shell_proto::event_to_wire(event, modifiers);
        let payload = marspot::shell_proto::encode_pane_session_key(active_sid, &wire);
        self.pending_to_shell.push((MsgType::PaneSessionKey, payload));
        true
    }
}
