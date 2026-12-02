//! A Claude session's `SendMessage` to a pane whose address nobody
//! takes connections on: Claude Code writes sockets itself and would
//! fail, so the hook frames the message as Claude Code would, puts it
//! into the pane's record (`mail::drop_off`) and refuses the call with
//! what became of it.  The model is told not to send it again.

use crate::envelope::{self, Header, Mode};
use crate::frame::{self, Priority};
use crate::json::Value;
use crate::mail::drop_off::{self, Dropped};
use crate::mail::post::MAX_PANES;
use crate::panes::Pane;

/// The session sending: its own inbox, what it is called, its class.
pub struct Sender {
    pub socket: String,
    pub name: String,
    pub mode: Mode,
}

/// Why the call is refused, once the message was put into the record of
/// pane `p`, or why it could not be.
pub fn refusal(input: &Value, p: &Pane, sender: &Sender) -> String {
    let to = p.target().full_name();
    let Some(address) = p.address.as_deref() else { return format!("{to} has no address, so nothing was sent") };
    let Some(body) = input.str_at("message").filter(|m| !m.trim().is_empty()) else {
        return format!("{to}'s marspot is restarting its message process, so nothing was sent. Send it again in a few seconds");
    };
    let id = crate::rand::uuid_v4();
    let from = format!("uds:{}", sender.socket);
    let h = Header { from: from.clone(), from_name: Some(sender.name.clone()), from_mode: Some(sender.mode) };
    let line = frame::user_line(&envelope::encode(&h, body), &from, Priority::Next, &id);
    let short = &id[..8];
    match drop_off::submit(address, &line) {
        Ok(Dropped::Taken) => format!(
            "Not sent by SendMessage: marspot's message process does not listen on {to}'s address (it listens for at most {MAX_PANES} panes), so marspot put the message into {to}'s record itself as message {short}. It is handed over like any other and its answer comes back to this pane. Do not send it again"
        ),
        Ok(Dropped::Queued) => format!(
            "Not sent by SendMessage: {to}'s marspot is restarting its message process, so marspot left the message for it as message {short}; it is handed over once the process is back, and its answer comes back to this pane. Do not send it again"
        ),
        Err(why) => format!("{to}'s marspot cannot take messages now ({why}), so nothing was sent. Send it again in a few seconds"),
    }
}
