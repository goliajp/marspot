//! A Claude session's `SendMessage` to a pane whose address nobody
//! takes connections on: Claude Code writes sockets itself and would
//! fail, so the hook frames the message as Claude Code would, puts it
//! into the pane's record (`mail::drop_off`) and refuses the call with
//! what became of it.  The model is told not to send it again only once
//! the record took it; a refusal that comes later is sent to the
//! sending session as a receipt.
//!
//! The hook holds the session no longer than its deadline: a message
//! process that has not answered by then gets the rest from a child of
//! the hook's, and the message waits in its outbox if it never does.

use std::time::Instant;

use crate::envelope::{self, Header, Mode};
use crate::frame::{self, Priority};
use crate::hook_report::{self, Handed};
use crate::json::Value;
use crate::mail::drop_off;
use crate::mail::post::MAX_PANES;
use crate::panes::Pane;

/// The session sending: its own inbox, what it is called, its class.
pub struct Sender {
    pub socket: String,
    pub name: String,
    pub mode: Mode,
}

/// Why the call is refused, once the message was put into the record of
/// pane `p`, or why it could not be; the message process is waited for
/// until `deadline`.
pub fn refusal(input: &Value, p: &Pane, sender: &Sender, deadline: Instant) -> String {
    let to = p.target().full_name();
    let Some(address) = p.address.as_deref() else { return format!("{to} has no address, so nothing was sent") };
    let Some(body) = input.str_at("message").filter(|m| !m.trim().is_empty()) else {
        return format!("the message to {to} is empty, so nothing was sent");
    };
    let id = crate::rand::uuid_v4();
    let from = format!("uds:{}", sender.socket);
    let h = Header { from: from.clone(), from_name: Some(sender.name.clone()), from_mode: Some(sender.mode) };
    let line = frame::user_line(&envelope::encode(&h, body), &from, Priority::Next, &id);
    let to_address = format!("uds:{address}");
    // runs in the hook's child, after the model was told it is not confirmed
    let bounce = |why: &str| {
        let _ = crate::inbox::write(&sender.socket, &drop_off::refused(&to_address, &id, why));
    };
    let fate = match drop_off::request(address, &line, Some(deadline)) {
        Err(why) => Fate::Lost(why),
        Ok((dir, req)) => match hook_report::hand_then(&dir, &req, deadline, bounce) {
            Handed::Answer(v) => drop_off::answered(Some(v)).map_or_else(Fate::Lost, |_| Fate::Taken),
            Handed::Later => Fate::Pending,
            Handed::Lost(why) => Fate::Lost(why),
        },
    };
    text(&to, &id[..8], fate)
}

/// What the hook knows of a message when it must answer.
enum Fate {
    /// The record took it within the hook's time.
    Taken,
    /// Handed on; the record has not said yet whether it takes it.
    Pending,
    /// Refused, or nowhere to leave it: why.
    Lost(String),
}

fn text(to: &str, short: &str, fate: Fate) -> String {
    match fate {
        Fate::Taken => format!(
            "Delivered by marspot as message {short}. The SendMessage call itself was stopped because marspot's message process does not listen on {to}'s address (it listens for at most {MAX_PANES} panes), so marspot put the message into {to}'s record instead. It is handed over like any other and its answer comes back to this pane. Do not send it again"
        ),
        Fate::Pending => format!(
            "Handed to marspot as message {short}, not yet confirmed. The SendMessage call itself was stopped because {to}'s marspot is restarting its message process or slow to answer, so marspot left the message for that process. If that process refuses it, this pane will be told with the reason; otherwise it is handed over once the process takes it, and its answer comes back to this pane"
        ),
        Fate::Lost(why) => format!("{to}'s marspot cannot take messages now ({why}), so nothing was sent. Send it again in a few seconds"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::obj;

    fn pane() -> Pane {
        Pane {
            name: "spg".into(),
            pid: 2,
            socket: "/tmp/cc-socks/2.sock".into(),
            code: Some(1024),
            base: Some("spg".into()),
            agent: Some("claude".into()),
            shadow: false,
            routed: false,
            sid: None,
            address: Some("/tmp/cc-socks/mp-abcdef-1024.sock".into()),
        }
    }

    #[test]
    fn an_empty_message_is_refused_as_empty() {
        let s = Sender { socket: "/tmp/cc-socks/1.sock".into(), name: "gds".into(), mode: Mode::Bypass };
        for m in ["", "  \n"] {
            let input = obj([("to", Value::from("spg")), ("message", Value::from(m))]);
            assert_eq!(refusal(&input, &pane(), &s, Instant::now()), "the message to spg#1024 is empty, so nothing was sent");
        }
    }

    #[test]
    fn only_a_message_the_record_took_is_said_to_be_delivered() {
        let t = text("spg#1024", "abcd1234", Fate::Taken);
        assert!(t.starts_with("Delivered by marspot as message abcd1234. The SendMessage call itself was stopped because "), "{t}");
        assert!(t.ends_with("Do not send it again"), "{t}");
        let t = text("spg#1024", "abcd1234", Fate::Pending);
        assert!(t.starts_with("Handed to marspot as message abcd1234, not yet confirmed. "), "{t}");
        assert!(t.contains("this pane will be told") && !t.contains("Delivered") && !t.contains("Do not send it again"), "{t}");
        let t = text("spg#1024", "abcd1234", Fate::Lost("full".into()));
        assert!(t.contains("nothing was sent") && !t.contains("Delivered"), "{t}");
    }
}
