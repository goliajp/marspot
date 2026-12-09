//! The frame of a message marspot puts into a session's inbox.

use std::path::Path;

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};

/// The socket name marspot's own messages say they are from.
pub(in crate::plugins) use marspot_peer::mail::letter::SHELL_SENDER as SENDER;

/// The frame for `inbox`, from marspot.
///
/// marspot is no session and has no permission mode, so the frame
/// states none; Claude Code delivers such a message where
/// `crossSessionInbound` is "accept", which marspot keeps in the
/// accounts' settings. The reply address sits beside the inbox and
/// nothing listens on it; the message asks for no reply.
pub(in crate::plugins) fn frame_line(inbox: &str, body: &str) -> String {
    frame_line_from(inbox, body, None)
}

/// [`frame_line`] for a message that stands for another session, sent
/// in that session's class `from_mode` (None: not known): the receiver
/// weighs it as it would a message of that session's.
pub(in crate::plugins) fn frame_line_from(inbox: &str, body: &str, from_mode: Option<Mode>) -> String {
    let dir = Path::new(inbox).parent().map(|d| d.display().to_string()).unwrap_or_default();
    let from = format!("uds:{dir}/{SENDER}");
    let header = Header { from: from.clone(), from_name: Some("marspot".into()), from_mode };
    frame::user_line(&envelope::encode(&header, body), &from, Priority::Next, &marspot_peer::rand::uuid_v4())
}
