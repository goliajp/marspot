//! A message frame re-addressed to come from its sender's pane: the
//! reply address and name in the frame and in its envelope become the
//! pane's, so an answer reaches the pane whatever session runs in it
//! by then.  Every other attribute and the body stay exactly as carried.

use crate::envelope::{self, TAG};
use crate::json::{self, Value};

/// `line` (a `user` frame) from `from` (a `uds:` pane address) named
/// `name`; None when it is not a message frame with an envelope.
pub fn from_pane(line: &str, from: &str, name: &str) -> Option<String> {
    let mut v = json::parse(line).ok()?;
    if v.str_at("type") != Some("user") {
        return None;
    }
    let content = v.at(&["message", "content"]).and_then(Value::str)?;
    let content = with_sender(content, from, name)?;
    let mut message = v.get("message")?.clone();
    message.set("content", Value::from(content.as_str()));
    v.set("message", message);
    v.set("from", Value::from(from));
    let mut s = v.to_json();
    s.push('\n');
    Some(s)
}

/// `content` with its reply address and name replaced, the attributes
/// in the order the receiver's matcher wants them.
pub fn with_sender(content: &str, from: &str, name: &str) -> Option<String> {
    let p = envelope::parse(content)?;
    if !envelope::is_address(from) {
        return None;
    }
    let mut out = String::with_capacity(content.len() + 64);
    out.push('<');
    out.push_str(TAG);
    let mut attr = |k: &str, v: &str| out.push_str(&format!(" {k}=\"{v}\""));
    attr("from", from);
    if let Some(s) = &p.from_session {
        attr("from-session", s);
    }
    if let Some(h) = &p.hop_chain {
        attr("hop-chain", &h.join(","));
    }
    let name = envelope::clean_name(name);
    if let Some(n) = Some(name.as_str()).filter(|n| !n.is_empty()).or(p.from_name.as_deref()) {
        attr("from-name", n);
    }
    if let Some(m) = p.from_mode {
        attr("from-mode", m.as_str());
    }
    if let Some(pl) = &p.from_plugin {
        attr("from-plugin", pl);
    }
    out.push_str(">\n");
    out.push_str(&p.body);
    out.push_str("\n</");
    out.push_str(TAG);
    out.push('>');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{Header, Mode};
    use crate::frame::{self, Inbound, Priority};

    #[test]
    fn the_sender_becomes_its_pane_and_the_rest_stays() {
        let h = Header { from: "uds:/tmp/cc-socks/42.sock".into(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
        let content = envelope::encode_from_plugin(&h, Some("p"), "a </cross-session-message> b");
        let line = frame::user_line(&content, "uds:/tmp/cc-socks/42.sock", Priority::Now, "id-1");
        let out = from_pane(&line, "uds:/tmp/cc-socks/mp-abcdef-4751.sock", "asker#4751").unwrap();
        let Ok(Inbound::User(f)) = frame::parse_line(out.trim_end()) else { panic!("{out}") };
        assert_eq!(f.from.as_deref(), Some("uds:/tmp/cc-socks/mp-abcdef-4751.sock"));
        assert_eq!((f.msg_id.as_deref(), f.priority), (Some("id-1"), Priority::Now));
        let p = envelope::parse(&f.content).unwrap();
        assert_eq!(p.from.as_deref(), Some("uds:/tmp/cc-socks/mp-abcdef-4751.sock"));
        assert_eq!(p.from_name.as_deref(), Some("asker#4751"));
        assert_eq!((p.from_mode, p.from_plugin.as_deref()), (Some(Mode::Bypass), Some("p")));
        assert_eq!(p.body, envelope::parse(&content).unwrap().body, "the body as carried, not escaped twice");
        // what the receiver checks: re-encoding the parse gives the text back
        let again = with_sender(&f.content, "uds:/tmp/cc-socks/mp-abcdef-4751.sock", "asker#4751").unwrap();
        assert_eq!(again, f.content);
    }

    #[test]
    fn a_frame_without_an_envelope_is_left_alone() {
        let line = frame::user_line("plain text", "uds:/tmp/cc-socks/42.sock", Priority::Next, "id-2");
        assert_eq!(from_pane(&line, "uds:/tmp/cc-socks/mp-x-1.sock", "x"), None);
        assert_eq!(from_pane(r#"{"type":"control","action":"notify_when_idle"}"#, "uds:/a.sock", "x"), None);
    }
}
