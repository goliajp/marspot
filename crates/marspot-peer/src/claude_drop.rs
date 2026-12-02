//! A Claude session's `SendMessage` to a pane whose address nobody
//! takes connections on: Claude Code writes sockets itself and would
//! fail, so the hook frames the message as Claude Code would, puts it
//! into the pane's record (`mail::drop_off`) and refuses the call with
//! what became of it.  The model is told not to send it again.
//!
//! The hook holds the session no longer than its deadline: a message
//! process that has not answered by then gets the rest from a child of
//! the hook's, and the message waits in its outbox if it never does.

use std::time::Instant;

use crate::envelope::{self, Header, Mode};
use crate::frame::{self, Priority};
use crate::hook_report::{self, Handed};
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
    let dropped = drop_off::request(address, &line).and_then(|(dir, req)| match hook_report::hand(&dir, &req, deadline) {
        Handed::Answer(v) => drop_off::answered(Some(v)),
        Handed::Later => Ok(Dropped::Queued),
        Handed::Lost(why) => Err(why),
    });
    text(&to, &id[..8], dropped)
}

fn text(to: &str, short: &str, dropped: Result<Dropped, String>) -> String {
    match dropped {
        Ok(Dropped::Taken) => format!(
            "Delivered by marspot as message {short}. The SendMessage call itself was stopped because marspot's message process does not listen on {to}'s address (it listens for at most {MAX_PANES} panes), so marspot put the message into {to}'s record instead. It is handed over like any other and its answer comes back to this pane. Do not send it again"
        ),
        Ok(Dropped::Queued) => format!(
            "Delivered by marspot as message {short}. The SendMessage call itself was stopped because {to}'s marspot is restarting its message process or slow to answer, so marspot left the message for that process; it is handed over once the process takes it, and its answer comes back to this pane. Do not send it again"
        ),
        Err(why) => format!("{to}'s marspot cannot take messages now ({why}), so nothing was sent. Send it again in a few seconds"),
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
    fn a_delivered_message_is_said_to_be_delivered_first() {
        for d in [Dropped::Taken, Dropped::Queued] {
            let t = text("spg#1024", "abcd1234", Ok(d));
            assert!(t.starts_with("Delivered by marspot as message abcd1234. The SendMessage call itself was stopped because "), "{t}");
            assert!(t.ends_with("Do not send it again"), "{t}");
        }
        let t = text("spg#1024", "abcd1234", Err("full".into()));
        assert!(t.contains("nothing was sent") && !t.contains("Delivered"), "{t}");
    }
}
