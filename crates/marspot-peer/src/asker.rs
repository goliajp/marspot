//! What a session reads about the messages its pane sent, from the
//! message process of the marspot whose pane it sits in (`mail::asked`):
//! right after a send, and with its session list.  A session in no
//! pane served by a message process is told nothing here.

use std::time::Instant;

use crate::json::Value;
use crate::mail::{asked, report};
use crate::panes::{self, Pane};
use crate::resolve::{self, Target};

/// The pane session `pid` sits in, and what its message process says
/// of the messages that pane sent; `sending`: the announced send to
/// learn the time of.  A hook waits no longer than `deadline`.
fn ask(pid: i32, sending: Option<&str>, deadline: Option<Instant>) -> Option<(Pane, Value)> {
    let (pane, owner) = panes::served(pid)?;
    let (dir, req) = (panes::mail_dir(&owner), asked::request(pane.address.as_deref()?, sending));
    let answer = match deadline {
        Some(d) => crate::hook_report::ask_by(&dir, &req, d)?,
        None => report::ask(&dir, &req).ok()?,
    };
    (answer.get("ok").and_then(Value::bool) == Some(true)).then_some((pane, answer))
}

/// For a send just made by session `pid` with id `msg_id`: its id,
/// where it stands, and where its answer comes back.
pub fn after_send_id(pid: i32, msg_id: &str) -> Option<String> {
    let (pane, answer) = ask(pid, None, None)?;
    let owes = asked::owes_of(&answer, msg_id);
    Some(asked::sent_text(msg_id, asked::status_of(&answer, msg_id).as_deref(), owes, &pane.target().full_name()))
}

/// For a send just made by session `pid` to `to` (an address or a pane
/// name) in tool call `sending`, whose id the sender never saw: the
/// newest message from its pane to that pane recorded since the hook
/// announced that call.  None when the record does not know of the
/// call or has no such row yet: an older message is never passed off
/// as this one.
pub fn after_send_to(pid: i32, to: &str, live: &[Pane], sending: &str, deadline: Instant) -> Option<String> {
    let address = address_of(to, live)?;
    let (pane, answer) = ask(pid, Some(sending), Some(deadline))?;
    let since = answer.get("sending_at").and_then(Value::i64)?;
    let (id, status) = asked::newest_to(&answer, &address, since)?;
    let owes = asked::owes_of(&answer, &id);
    Some(asked::sent_text(&id, Some(&status), owes, &pane.target().full_name()))
}

/// The pane address `to` names: an address, a pane's session inbox, or
/// a pane name.
fn address_of(to: &str, live: &[Pane]) -> Option<String> {
    let p = match to.strip_prefix("uds:") {
        Some(path) => live.iter().find(|p| p.is_at(path))?,
        None => {
            let targets: Vec<Target> = live.iter().map(Pane::target).collect();
            &live[resolve::resolve(to, &targets).ok()?.index]
        }
    };
    p.address.clone()
}

/// The lines a session list gets for session `pid`'s pane: its open
/// questions and how its last messages ended.  A hook passes the
/// `deadline` it must keep.
pub fn pending(pid: i32, deadline: Option<Instant>) -> Option<String> {
    let (_, answer) = ask(pid, None, deadline)?;
    asked::pending_text(&answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(code: u16, pid: i32) -> Pane {
        Pane {
            name: format!("p{code}"),
            pid,
            socket: format!("/tmp/cc-socks/{pid}.sock"),
            code: Some(code),
            base: Some(format!("p{code}")),
            agent: Some("claude".into()),
            shadow: false,
            routed: false,
            sid: None,
            address: Some(format!("/tmp/cc-socks/mp-abcdef-{code}.sock")),
        }
    }

    #[test]
    fn a_recipient_is_found_by_address_inbox_or_name() {
        let live = vec![pane(11, 1), pane(22, 2)];
        let want = Some("/tmp/cc-socks/mp-abcdef-22.sock".to_string());
        assert_eq!(address_of("uds:/tmp/cc-socks/mp-abcdef-22.sock", &live), want);
        assert_eq!(address_of("uds:/tmp/cc-socks/2.sock", &live), want);
        assert_eq!(address_of("p22", &live), want);
        assert_eq!(address_of("uds:/tmp/cc-socks/9.sock", &live), None);
        assert_eq!(address_of("nobody", &live), None);
    }
}
