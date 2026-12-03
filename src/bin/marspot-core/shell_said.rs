//! What the shell tells the core about the core itself: the handshake,
//! the version of the core this one replaced, and the toolbar icons it
//! drew for it.

use super::*;
use marspot::shell_proto::encode_version_line;
use marspot::ui::components::version_hint;

impl CoreApp {
    /// The shell's HELLO: agree on `v`, say which version this core
    /// runs, and what it does with pane frames.  A shell from before the
    /// version frame skips it.
    pub(super) fn hello(&mut self, v: u32, to_ack: &mut Vec<(MsgType, Vec<u8>)>) {
        to_ack.push((MsgType::HelloAck, encode_hello_ack(v.min(PROTO_VERSION))));
        to_ack.push((MsgType::CoreVersion, encode_version_line(&marspot::version_line())));
        self.pane_control.caps_after_hello();
    }

    /// The core before this one ran `old`: the toolbar says so for a
    /// while when it is not this core's version.
    pub(super) fn version_from(&mut self, old: &str) {
        if version_hint::hand_over(old, Instant::now()) {
            lx_event!("VERSION_HINT", "the toolbar shows the version this core took over from", from = old);
            self.windows.iter_mut().for_each(|w| w.needs_render = true);
        }
    }

    /// A toolbar icon the shell drew for this core.
    pub(super) fn icon_mask(&mut self, symbol: u16, point_px: u16, side: u16, mask: Vec<u8>) {
        if marspot::ui::system::macos::icons::deliver(symbol, point_px, side, mask) {
            self.windows.iter_mut().for_each(|w| w.needs_render = true);
        } else {
            lx_warn!(
                "core.icon.refused",
                "an icon from the shell that was not asked for",
                symbol = symbol,
                point_px = point_px,
                side = side
            );
        }
    }
}

#[cfg(test)]
#[path = "shell_said_tests.rs"]
mod tests;
