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
/// question `q`: `text` is that turn's last text, or None when it
/// gave none.
pub fn relay(pane: &str, who: Option<&Who>, q: &str, id: &str, how: How, text: &str) -> String {
    let name = who.map_or(pane, |w| w.name.as_str());
    let head = match how {
        How::Notice => format!("(marspot: {name} ended the turn that took up your message {} without a text answer. {IN_REPLY_TO} {q})", short(q)),
        _ => format!("(Relayed by marspot: the last text of {name}'s turn that took up your message {}; it sent no answer itself. {IN_REPLY_TO} {q})", short(q)),
    };
    let body = if how == How::Notice { head } else { format!("{head}\n\n{text}") };
    let h = Header { from: pane.to_string(), from_name: who.map(|w| w.name.clone()), from_mode: who.and_then(|w| w.mode) };
    frame::user_line(&envelope::encode_from_plugin(&h, Some(RELAY_PLUGIN), &body), pane, Priority::Next, id)
}

/// A notice from marspot to the session at `socket`.  marspot acts for
/// the person without asking, which `bypass` names.
pub fn notice(socket: &str, id: &str, text: &str) -> String {
    let dir = std::path::Path::new(socket).parent().map(|d| d.display().to_string()).unwrap_or_default();
    let from = format!("uds:{dir}/{NOTICE_SENDER}");
    let h = Header { from: from.clone(), from_name: Some("marspot".into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, text), &from, Priority::Next, id)
}

/// `line`, a message frame, with the record's `id` and `note` said
/// before its text; None when it is not a message frame.
pub fn stamped(line: &str, id: &str, note: Option<&str>) -> Option<String> {
    let mut v = json::parse(line.trim_end()).ok()?;
    if v.str_at("type") != Some("user") {
        return None;
    }
    v.set("msg_id", Value::from(id));
    if let Some(note) = note {
        let content = v.at(&["message", "content"]).and_then(Value::str)?.to_string();
        let said = envelope::escape_body(&format!("(marspot: {note})\n\n"));
        // the body is kept exactly as carried: escaped once already
        let with = match (envelope::parse(&content), content.find(">\n")) {
            (Some(_), Some(i)) => format!("{}{said}{}", &content[..i + 2], &content[i + 2..]),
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
    let mut in_reply_to = None;
    let mut expect = true;
    for line in body.lines().take(2) {
        let line = line.trim();
        if let Some(id) = line.strip_prefix(IN_REPLY_TO).map(str::trim).filter(|id| super::event::valid_id(id)) {
            in_reply_to = Some(id.to_string());
        } else if line == NO_REPLY {
            expect = false;
        } else {
            break;
        }
    }
    (in_reply_to, expect)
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
        let line = relay("uds:/tmp/cc-socks/mp-a-8394.sock", Some(&who), "q-123456789", "a-1", How::Relay, "the answer");
        let p = content(&line);
        assert_eq!((p.from.as_deref(), p.from_name.as_deref(), p.from_mode), (Some("uds:/tmp/cc-socks/mp-a-8394.sock"), Some("worker#8394"), Some(Mode::Bypass)));
        assert_eq!(p.from_plugin.as_deref(), Some(RELAY_PLUGIN));
        assert!(p.body.contains("marspot-in-reply-to: q-123456789") && p.body.ends_with("the answer"), "{}", p.body);
        let silent = content(&relay("uds:/x.sock", None, "q-1", "a-2", How::Notice, ""));
        assert!(silent.body.contains("without a text answer"), "{}", silent.body);
    }

    #[test]
    fn a_stamped_message_keeps_its_envelope_and_gets_the_note_first() {
        let h = Header { from: "uds:/tmp/cc-socks/mp-a-1.sock".into(), from_name: Some("a#1".into()), from_mode: Some(Mode::Prompting) };
        let line = frame::user_line(&envelope::encode(&h, "a <b> question"), "uds:/tmp/cc-socks/mp-a-1.sock", Priority::Now, "old");
        let out = stamped(&line, "new-id", Some("handed again")).unwrap();
        let v = json::parse(out.trim_end()).unwrap();
        assert_eq!((v.str_at("msg_id"), v.str_at("priority")), (Some("new-id"), Some("now")));
        let p = content(&out);
        assert_eq!((p.from_name.as_deref(), p.from_mode), (Some("a#1"), Some(Mode::Prompting)));
        assert_eq!(p.body, "(marspot: handed again)\n\na <b> question");
        assert_eq!(stamped(&line, "x", None).map(|l| content(&l).body), Some(envelope::parse(&envelope::encode(&h, "a <b> question")).unwrap().body));
        assert_eq!(stamped(r#"{"type":"control"}"#, "x", None), None);
    }

    #[test]
    fn a_body_names_what_it_answers_in_its_first_lines() {
        assert_eq!(marks("marspot-in-reply-to: q-1\nthe answer"), (Some("q-1".into()), true));
        assert_eq!(marks("marspot-expect-reply: no\nmarspot-in-reply-to: q-1\nfyi"), (Some("q-1".into()), false));
        assert_eq!(marks("just text\nmarspot-in-reply-to: q-1"), (None, true), "only at the top");
        assert_eq!(marks("marspot-in-reply-to: ../x"), (None, true));
    }
}
