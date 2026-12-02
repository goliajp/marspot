//! Which saved record each window is, told to L1 so a window it closes
//! is named by that key and never by a slot that may have moved.

use marspot_term::frame_writer::FrameWriter;
use super::*;

impl CoreApp {
    /// Tell L1 the key of every window whose key it has not heard yet,
    /// then send what the handlers queued.  A comparison per window per
    /// loop iteration; a frame only when a window is new or took a
    /// record's key.
    pub(super) fn flush_to_shell(&mut self, control_writer: &FrameWriter) {
        self.tell_window_keys();
        for (ty, payload) in self.pending_to_shell.drain(..) {
            send_to_shell(control_writer, Frame::new(ty, payload), "pending_to_shell");
        }
    }

    pub(super) fn tell_window_keys(&mut self) {
        for w in self.windows.iter_mut().filter(|w| w.told_key != w.key) {
            w.told_key = w.key;
            let payload = marspot::shell_proto::encode_window_key(w.window_id, w.key);
            self.pending_to_shell.push((MsgType::WindowKey, payload));
        }
    }
}

/// The boot window is the saved list's first record, under that
/// record's key; ask L1 to reopen the rest.  Frame index = slot,
/// because the boot window is entry 0 of `window-state.bin`.  Queued:
/// the control socket is not up yet.  A safe-mode boot asks for none:
/// L1 would refuse them anyway.
pub(super) fn ask_saved_windows(app: &mut CoreApp, boot_key: Option<u64>) {
    if let Some(key) = boot_key.filter(|k| *k != 0) {
        win!(app, 0).key = key;
    }
    if std::env::var("MARSPOT_SAFE_MODE").is_err() {
        for (slot, _) in &app.saved_windows {
            let payload = marspot::shell_proto::encode_window_open_request(*slot as u32);
            app.pending_to_shell.push((MsgType::WindowOpenRequest, payload));
        }
    }
    if !app.saved_windows.is_empty() {
        lx_event!(
            "WINDOW_RESTORE_REQUESTED",
            "asked L1 to reopen the rest of the saved windows",
            windows = app.saved_windows.len()
        );
    }
}
