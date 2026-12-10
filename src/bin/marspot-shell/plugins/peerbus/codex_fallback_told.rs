//! The answer the shell relays to an asker, and what the answering
//! session is told of it.

use marspot_peer::envelope::{self, Header};
use marspot_peer::frame::{self, Priority};
use marspot_peer::mail::event::short;
use marspot_peer::mail::letter::{NO_REPLY, RELAY_PLUGIN};
use marspot_peer::rand::uuid_v4;
use marspot_term::lx_info;

use super::Owed;

/// The answer for `o`: from the answering pane, asking for no answer.
pub(super) fn answer_line(from: &str, name: &str, class: envelope::Mode, o: &Owed, text: &str) -> String {
    let body = format!(
        "{NO_REPLY}\n(Relayed by marspot: the last text of {name}'s turn that took up your message {}; it sent no answer itself.)\n\n{text}",
        short(&o.id)
    );
    let h = Header { from: from.to_string(), from_name: Some(marspot_peer::external::session_name(name)), from_mode: Some(class) };
    frame::user_line(&envelope::encode_from_plugin(&h, Some(RELAY_PLUGIN), &body), from, Priority::Next, &uuid_v4())
}

pub(in crate::plugins::peerbus) fn delivered_text(asker: &str, id: &str, queued: bool) -> String {
    let when = if queued { " (its marspot is restarting; it is handed over once it is back)" } else { "" };
    format!("marspot: your turn's answer to {asker} (message {}) was sent to {asker}{when}. No reply needed", short(id))
}

pub(in crate::plugins::peerbus) fn undelivered_text(asker: &str, id: &str, why: &str) -> String {
    format!(
        "marspot: your turn's answer to {asker} (message {}) was not delivered: {why}. {asker} did not get it. If it is still needed, send it to {asker} yourself with SendMessage, or tell the user",
        short(id)
    )
}

/// Whether the pane that asked `o` has closed.  The turn's text the
/// shell relays is no message the answering session sent: with its
/// asker gone, what came of it is told to nobody.
pub(super) fn asker_gone(o: &Owed, sid: u64) -> bool {
    let gone = marspot_peer::panes::at_address(&o.address).is_none();
    if gone {
        lx_info!("peerbus.fallback.asker_gone", "the asking pane has closed; the relayed answer is dropped untold", sid = sid);
    }
    gone
}
