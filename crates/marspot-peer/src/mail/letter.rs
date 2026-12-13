//! The frames the message process writes into a session: a message as
//! its sender wrote it (with the record's id, and a word before it when
//! it is handed over again), an answer it relays for a turn that sent
//! none, and its own notices.
//!
//! The envelope carries only the attributes Claude Code reads: one it
//! does not know makes it hold the whole message.  So a message's id
//! rides in the frame's `msg_id`, and what an answer answers is said in
//! the first line of its text.

use crate::envelope::{self, Header, Mode};
use crate::frame::{self, Priority};
use crate::json::{self, Value};

use super::event::{How, short};

/// The `from-plugin` of an answer the message process relays: what
/// tells every marspot that it is an answer, owing none.
pub const RELAY_PLUGIN: &str = "marspot-relay";
/// The socket name marspot's notices say they are from; nothing
/// listens on it.
pub const NOTICE_SENDER: &str = "marspot-mail.sock";
/// The socket name of what the shell says to a session of its own accord
/// (a helper stopped, an account runs out); nothing listens on it.
pub const SHELL_SENDER: &str = "marspot-quota.sock";
/// The first line of a message that answers another, written by a
/// sender that can say so: `marspot-in-reply-to: <id>`.
pub const IN_REPLY_TO: &str = "marspot-in-reply-to:";
/// The first line of a message that asks for no answer.
pub const NO_REPLY: &str = "marspot-expect-reply: no";

/// Who answered: the pane's name and its session's class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub name: String,
    pub mode: Option<Mode>,
    /// Its session wants to hear once the relayed answer arrived.
    pub tell: bool,
}

/// The frame of an answer relayed for the turn of `pane` that took up
/// questions `qs`, all from one asker: `text` is that turn's last text,
/// or None when it gave none.  `opened`: one of them started the turn,
/// or the record cannot say; otherwise the turn was working on
/// something else and its text is said to be no answer.
pub fn relay(pane: &str, who: Option<&Who>, qs: &[String], id: &str, how: How, text: &str, opened: bool) -> String {
    let name = who.map_or(pane, |w| w.name.as_str());
    let q = qs.first().map_or("", String::as_str);
    let which = match qs {
        [one] => format!("your message {}", short(one)),
        _ => format!("your messages {}", qs.iter().map(|q| short(q)).collect::<Vec<_>>().join(", ")),
    };
    let head = match how {
        How::Notice => format!("(marspot: {name} ended the turn that took up {which} without a text answer. {IN_REPLY_TO} {q})"),
        _ if opened => format!("(Relayed by marspot: the last text of {name}'s turn that took up {which}; it sent no answer itself. {IN_REPLY_TO} {q})"),
        _ => format!("(marspot: turn text, not an answer: {name} took up {which} while its turn was working on something else and sent you no message. Below is that turn's last text, written for whoever started the turn. {IN_REPLY_TO} {q})"),
    };
    let body = if how == How::Notice { head } else { format!("{head}\n\n{text}") };
    let h = Header { from: pane.to_string(), from_name: who.map(|w| w.name.clone()), from_mode: who.and_then(|w| w.mode) };
    frame::user_line(&envelope::encode_from_plugin(&h, Some(RELAY_PLUGIN), &body), pane, Priority::Next, id)
}

/// Whether the address `from` is marspot's own: no answer to it can
/// arrive anywhere.
pub fn from_marspot(from: &str) -> bool {
    from.starts_with("uds:") && from.rsplit('/').next().is_some_and(|f| f == NOTICE_SENDER || f == SHELL_SENDER)
}

/// A notice from marspot to the session at `socket`.  marspot is no
/// session and has no permission mode, so the notice states none;
/// Claude Code delivers such a message where `crossSessionInbound` is
/// "accept", which marspot keeps in the accounts' settings.
pub fn notice(socket: &str, id: &str, text: &str) -> String {
    let dir = std::path::Path::new(socket).parent().map(|d| d.display().to_string()).unwrap_or_default();
    let from = format!("uds:{dir}/{NOTICE_SENDER}");
    let h = Header { from: from.clone(), from_name: Some("marspot".into()), from_mode: None };
    frame::user_line(&envelope::encode(&h, text), &from, Priority::Next, id)
}

/// `line`, a message frame, with the record's `id` and `note` said
/// before its text; None when it is not a message frame.
pub fn stamped(line: &str, id: &str, note: Option<&str>, expect_reply: bool) -> Option<String> {
    let mut v = json::parse(line.trim_end()).ok()?;
    if v.str_at("type") != Some("user") {
        return None;
    }
    v.set("msg_id", Value::from(id));
    if !expect_reply {
        v.set("expect_reply", Value::Bool(false));
    }
    if let Some(note) = note {
        let content = v.at(&["message", "content"]).and_then(Value::str)?;
        let said = envelope::escape_body(&format!("(marspot: {note})\n\n"));
        // Keep protocol lines ahead of hand-over notes for older readers.
        let with = match (envelope::parse(content), content.find(">\n")) {
            (Some(env), Some(i)) => {
                let (_, _, len) = header(&env.body);
                let (head, rest) = content.split_at(i + 2 + len);
                let sep = if head.ends_with('\n') { "" } else { "\n" };
                format!("{head}{sep}{said}{rest}")
            }
            _ => format!("{said}{content}"),
        };
        let mut message = v.get("message")?.clone();
        message.set("content", Value::from(with.as_str()));
        v.set("message", message);
    }
    let mut s = v.to_json();
    s.push('\n');
    Some(s)
}

/// What a message body says of itself in its first lines: the id it
/// answers, and whether it asks for an answer.
pub fn marks(body: &str) -> (Option<String>, bool) {
    let (id, expect, _) = header(body);
    (id, expect)
}

fn header(body: &str) -> (Option<String>, bool, usize) {
    let mut len = 0;
    let mut in_reply_to = None;
    let mut expect = true;
    for raw in body.split_inclusive('\n').take(2) {
        let line = raw.trim();
        if let Some(id) = line.strip_prefix(IN_REPLY_TO).map(str::trim).filter(|id| super::event::valid_id(id)) {
            in_reply_to = Some(id.to_string());
        } else if line == NO_REPLY {
            expect = false;
        } else {
            break;
        }
        len += raw.len();
    }
    (in_reply_to, expect, len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Inbound;

    fn content(line: &str) -> envelope::Parsed {
        let Ok(Inbound::User(f)) = frame::parse_line(line.trim_end()) else { panic!("{line}") };
        envelope::parse(&f.content).unwrap()
    }

    #[test]
    fn a_relayed_answer_says_what_it_answers_in_its_text_and_nowhere_else() {
        let who = Who { name: "worker#8394".into(), mode: Some(Mode::Bypass), tell: true };
        let line = relay("uds:/tmp/cc-socks/mp-a-8394.sock", Some(&who), &["q-123456789".into()], "a-1", How::Relay, "the answer", true);
        let p = content(&line);
        assert_eq!((p.from.as_deref(), p.from_name.as_deref(), p.from_mode), (Some("uds:/tmp/cc-socks/mp-a-8394.sock"), Some("worker#8394"), Some(Mode::Bypass)));
        assert_eq!(p.from_plugin.as_deref(), Some(RELAY_PLUGIN));
        assert!(p.body.contains("marspot-in-reply-to: q-123456789") && p.body.ends_with("the answer"), "{}", p.body);
        let silent = content(&relay("uds:/x.sock", None, &["q-1".into()], "a-2", How::Notice, "", true));
        assert!(silent.body.contains("without a text answer"), "{}", silent.body);
        let two = content(&relay("uds:/x.sock", None, &["q-11111111x".into(), "q-22222222y".into()], "a-3", How::Relay, "for my owner", false));
        assert!(two.body.starts_with("(marspot: turn text, not an answer:") && two.body.contains("q-111111, q-222222") && two.body.contains("marspot-in-reply-to: q-11111111x"), "{}", two.body);
    }

    /// marspot has no permission mode, so its own notice claims none.
    #[test]
    fn a_notice_from_marspot_states_no_permission_mode() {
        let p = content(&notice("/tmp/cc-socks/1.sock", "n-1", "the session ended"));
        assert_eq!((p.from.as_deref(), p.from_name.as_deref(), p.from_mode), (Some("uds:/tmp/cc-socks/marspot-mail.sock"), Some("marspot"), None));
        assert!(!envelope::encode(&Header { from: "uds:/x.sock".into(), from_name: None, from_mode: None }, "b").contains("from-mode"));
        assert!(from_marspot(p.from.as_deref().unwrap()));
    }

    #[test]
    fn a_stamped_message_keeps_its_envelope_and_gets_the_note_first() {
        let h = Header { from: "uds:/tmp/cc-socks/mp-a-1.sock".into(), from_name: Some("a#1".into()), from_mode: Some(Mode::Prompting) };
        let line = frame::user_line(&envelope::encode(&h, "a <b> question"), "uds:/tmp/cc-socks/mp-a-1.sock", Priority::Now, "old");
        let out = stamped(&line, "new-id", Some("handed again"), true).unwrap();
        let v = json::parse(out.trim_end()).unwrap();
        assert_eq!((v.str_at("msg_id"), v.str_at("priority")), (Some("new-id"), Some("now")));
        let p = content(&out);
        assert_eq!((p.from_name.as_deref(), p.from_mode), (Some("a#1"), Some(Mode::Prompting)));
        assert_eq!(p.body, "(marspot: handed again)\n\na <b> question");
        assert_eq!(stamped(&line, "x", None, true).map(|l| content(&l).body), Some(envelope::parse(&envelope::encode(&h, "a <b> question")).unwrap().body));
        assert_eq!(stamped(r#"{"type":"control"}"#, "x", None, true), None);
    }

    #[test]
    fn the_record_can_suppress_a_reply_without_editing_the_envelope() {
        let h = Header { from: "uds:/x.sock".into(), from_name: None, from_mode: None };
        let text = envelope::encode(&h, "here it is");
        let line = frame::user_line(&text, &h.from, Priority::Next, "m");
        for asks in [true, false] {
            let out = stamped(&line, "m", None, asks).unwrap();
            let Ok(Inbound::User(f)) = frame::parse_line(out.trim_end()) else { panic!("{out}") };
            assert_eq!(f.content, text);
            assert_eq!(f.expect_reply, asks);
        }
    }

    #[test]
    fn a_body_names_what_it_answers_in_its_first_lines() {
        assert_eq!(marks("marspot-in-reply-to: q-1\nthe answer"), (Some("q-1".into()), true));
        assert_eq!(marks("marspot-expect-reply: no\nmarspot-in-reply-to: q-1\nfyi"), (Some("q-1".into()), false));
        assert_eq!(marks("just text\nmarspot-in-reply-to: q-1"), (None, true), "only at the top");
        assert_eq!(marks("marspot-in-reply-to: ../x"), (None, true));
    }
}
