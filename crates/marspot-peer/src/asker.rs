//! What a session reads about the messages its pane sent, from the
//! message process of the marspot whose pane it sits in (`mail::asked`):
//! right after a send, and with its session list.  A session in no
//! pane served by a message process is told nothing here.

use crate::json::Value;
use crate::mail::asked;
use crate::panes::{self, Pane};
use crate::resolve::{self, Target};

/// A row this much older than the send is another message.
const SEND_WINDOW_MS: i64 = 120_000;

/// The pane session `pid` sits in, and what its message process says
/// of the messages that pane sent.
fn ask(pid: i32) -> Option<(Pane, Value)> {
    let (pane, owner) = panes::served(pid)?;
    let answer = asked::ask(&panes::mail_dir(&owner), pane.address.as_deref()?)?;
    Some((pane, answer))
}

/// For a send just made by session `pid` with id `msg_id`: its id,
/// where it stands, and where its answer comes back.
pub fn after_send_id(pid: i32, msg_id: &str) -> Option<String> {
    let (pane, answer) = ask(pid)?;
    Some(asked::sent_text(msg_id, asked::status_of(&answer, msg_id).as_deref(), &pane.target().full_name()))
}

/// For a send just made by session `pid` to `to` (an address or a pane
/// name), whose id the sender never saw: the newest message from its
/// pane to that pane, sent within the last two minutes.
pub fn after_send_to(pid: i32, to: &str, live: &[Pane], now_ms: i64) -> Option<String> {
    let address = address_of(to, live)?;
    let (pane, answer) = ask(pid)?;
    let (id, status) = asked::newest_to(&answer, &address)?;
    let at = ["open", "ended"].iter().flat_map(|k| answer.get(k).map_or(&[][..], Value::arr)).find(|r| r.str_at("id") == Some(id.as_str())).and_then(|r| r.get("at")).and_then(Value::i64)?;
    if now_ms - at > SEND_WINDOW_MS {
        return None;
    }
    Some(asked::sent_text(&id, Some(&status), &pane.target().full_name()))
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
/// questions and how its last messages ended.
pub fn pending(pid: i32) -> Option<String> {
    let (_, answer) = ask(pid)?;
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
