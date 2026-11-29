//! Dev seam (`MARSPOT_DEV_KEY_INTO_PENDING`, a file path): once that
//! file exists, the next window restored past the boot one gets a key
//! press and its release while its slots are still placeholders,
//! through the entry L1's key frames take.  The file is removed, so
//! each arming delivers once.  Built only with the `dev-seams` feature.

use marspot::input::{KeyState, KeyText, LogicalKey};
use marspot_term::shell_proto::FIRST_WINDOW_ID;

use super::*;

impl CoreApp {
    pub(in crate::windows) fn dev_key_into_pending(&mut self, wi: usize) {
        let window_id = win!(self, wi).window_id;
        if window_id == FIRST_WINDOW_ID {
            return;
        }
        let Some(path) = std::env::var_os("MARSPOT_DEV_KEY_INTO_PENDING") else { return };
        if std::fs::remove_file(&path).is_err() {
            return;
        }
        let starting = win!(self, wi).try_focused_pane().is_some_and(Pane::is_vacant);
        lx_event!(
            "DEV_KEY_INTO_PENDING",
            "a key press and release into a window still assembling (dev seam)",
            window_id = window_id,
            starting = starting as u32
        );
        for state in [KeyState::Pressed, KeyState::Released] {
            let event = MarspotKeyEvent {
                state,
                logical: LogicalKey::Char('a'),
                text: Some(KeyText::from('a')),
                ..Default::default()
            };
            self.key(wi, event, Modifiers::default());
        }
    }
}
