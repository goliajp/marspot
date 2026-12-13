//! Frames on a Claude Code inbox socket: one JSON object per line.
//!
//! What a Claude Code 2.1.306 sender actually writes (captured on a
//! listening socket):
//!
//! ```text
//! {"msgV":1,"msg_id":"…","type":"user","message":{"role":"user","content":"<envelope>"},
//!  "priority":"next","from":"uds:/tmp/cc-socks/88641.sock"}
//! ```
//!
//! It sends no auth line, and before a message it may connect and hang
//! up without writing anything (a liveness check).  Unknown types and
//! actions are skipped, never treated as an error, so a newer sender
//! does not break an older reader.

use crate::json::{self, Value, obj};

/// Longest line accepted.  The sender caps a message at about a
/// million characters; CJK text is three bytes each in UTF-8.
pub const MAX_LINE: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Interrupt the current turn.
    Now,
    /// Next in line.
    Next,
    /// When the session is otherwise idle.
    Later,
}

impl Priority {
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Now => "now",
            Priority::Next => "next",
            Priority::Later => "later",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "now" => Some(Priority::Now),
            "next" => Some(Priority::Next),
            "later" => Some(Priority::Later),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserFrame {
    /// Usually an envelope (see `envelope`).
    pub content: String,
    pub from: Option<String>,
    pub priority: Priority,
    pub msg_id: Option<String>,
    /// The mail record can suppress a reply without editing the envelope.
    pub expect_reply: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inbound {
    Auth,
    User(UserFrame),
    Control { action: String, frame: Value },
    /// A type this reader does not know.
    Other,
}

pub fn parse_line(line: &str) -> Result<Inbound, String> {
    let v = json::parse(line)?;
    match v.str_at("type") {
        Some("auth") => Ok(Inbound::Auth),
        Some("user") => {
            let content = v.at(&["message", "content"]).and_then(Value::str).filter(|c| !c.is_empty());
            let content = content.ok_or("user frame without text content")?.to_string();
            Ok(Inbound::User(UserFrame {
                content,
                from: v.str_at("from").map(str::to_string),
                priority: v.str_at("priority").and_then(Priority::parse).unwrap_or(Priority::Next),
                msg_id: v.str_at("msg_id").map(str::to_string),
                expect_reply: v.get("expect_reply").and_then(Value::bool).unwrap_or(true),
            }))
        }
        Some("control") => {
            let action = v.str_at("action").unwrap_or_default().to_string();
            Ok(Inbound::Control { action, frame: v })
        }
        _ => Ok(Inbound::Other),
    }
}

/// One user frame, newline-terminated.
pub fn user_line(content: &str, from: &str, priority: Priority, msg_id: &str) -> String {
    let v = obj([
        ("msgV", Value::from(1)),
        ("msg_id", Value::from(msg_id)),
        ("type", Value::from("user")),
        ("message", obj([("role", Value::from("user")), ("content", Value::from(content))])),
        ("priority", Value::from(priority.as_str())),
        ("from", Value::from(from)),
    ]);
    let mut s = v.to_json();
    s.push('\n');
    s
}

/// A `notify_when_idle` control frame, newline-terminated: ask the
/// recipient to send one `peer_idle_notice` to `from` when it next goes
/// idle or exits.  `msg_id` comes back as the notice's `orig_msg_id`.
/// The shape is the one Claude Code 2.1.308 sends:
///
/// ```text
/// {"type":"control","action":"notify_when_idle","from":"uds:…","from_mode":"bypass","msgV":1,"msg_id":"…"}
/// ```
pub fn notify_when_idle_line(from: &str, from_mode: &str, msg_id: &str) -> String {
    let mut s = obj([
        ("type", Value::from("control")),
        ("action", Value::from("notify_when_idle")),
        ("from", Value::from(from)),
        ("from_mode", Value::from(from_mode)),
        ("msgV", Value::from(1)),
        ("msg_id", Value::from(msg_id)),
    ])
    .to_json();
    s.push('\n');
    s
}

/// How a session that was asked to report going idle ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleState {
    Idle,
    /// It went away before going idle.
    Exited,
}

impl IdleState {
    pub fn as_str(self) -> &'static str {
        match self {
            IdleState::Idle => "idle",
            IdleState::Exited => "exited",
        }
    }
}

/// A `peer_idle_notice` control frame, newline-terminated, as Claude
/// Code 2.1.308 sends it to a subscriber:
///
/// ```text
/// {"type":"control","action":"peer_idle_notice","orig_msg_id":"…","state":"idle","finished_at":1792675413813,"from":"uds:…","msgV":1,"msg_id":"…"}
/// ```
pub fn idle_notice_line(orig_msg_id: &str, state: IdleState, finished_at_ms: i64, from: &str, from_mode: &str, msg_id: &str) -> String {
    let mut s = obj([
        ("type", Value::from("control")),
        ("action", Value::from("peer_idle_notice")),
        ("orig_msg_id", Value::from(orig_msg_id)),
        ("state", Value::from(state.as_str())),
        ("finished_at", Value::from(finished_at_ms)),
        ("from", Value::from(from)),
        ("from_mode", Value::from(from_mode)),
        ("msgV", Value::from(1)),
        ("msg_id", Value::from(msg_id)),
    ])
    .to_json();
    s.push('\n');
    s
}

/// What happened to a message that did not get through, told back to
/// its sender.  A message that was accepted gets no receipt: in this
/// protocol `delivered` means "held, then approved by the recipient's
/// user", and saying it for an ordinary message tells the sender's
/// model that a person approved something nobody saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    /// The recipient does not take this message (a setting, a policy,
    /// or it cannot be reached).
    Refused,
    /// Dropped at the recipient's inbox.
    Dropped(DropReason),
}

/// The reasons the receiving side may give for a drop; a sender only
/// understands these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    RateLimited,
    HopRunaway,
    QueueFull,
}

impl DropReason {
    fn as_str(self) -> &'static str {
        match self {
            DropReason::RateLimited => "rate-limited",
            DropReason::HopRunaway => "hop-runaway",
            DropReason::QueueFull => "queue-full",
        }
    }
}

/// A `peer_message_status` control frame, newline-terminated.  Claude
/// Code encodes "refused" as status `expired` with detail `refused`;
/// this follows it.
pub fn receipt_line(r: Receipt, from: &str, orig_msg_id: Option<&str>, reason: &str) -> String {
    let mut kv = vec![
        ("type".to_string(), Value::from("control")),
        ("action".to_string(), Value::from("peer_message_status")),
    ];
    match r {
        Receipt::Refused => {
            kv.push(("status".into(), Value::from("expired")));
            kv.push(("status_detail".into(), Value::from("refused")));
        }
        Receipt::Dropped(why) => {
            kv.push(("status".into(), Value::from("dropped")));
            kv.push(("drop_reason".into(), Value::from(why.as_str())));
            let ids = orig_msg_id.map(|id| vec![Value::from(id)]).unwrap_or_default();
            kv.push(("dropped_msg_ids".into(), Value::Arr(ids)));
        }
    }
    kv.push(("reason".into(), Value::from(reason)));
    kv.push(("from".into(), Value::from(from)));
    if let Some(id) = orig_msg_id {
        kv.push(("orig_msg_id".into(), Value::from(id)));
    }
    let mut s = Value::Obj(kv).to_json();
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line Claude Code 2.1.306 wrote to a listening socket.
    #[test]
    fn reads_a_captured_claude_frame() {
        let line = r#"{"msgV":1,"msg_id":"6cea2483-4e51-477f-9d85-0262f7b5ec7c","type":"user","message":{"role":"user","content":"<cross-session-message from=\"uds:/tmp/cc-socks/88641.sock\" from-name=\"marspot-1e\" from-mode=\"bypass\">\nProbe\n</cross-session-message>"},"priority":"next","from":"uds:/tmp/cc-socks/88641.sock"}"#;
        let Inbound::User(f) = parse_line(line).unwrap() else { panic!() };
        assert_eq!(f.priority, Priority::Next);
        assert_eq!(f.from.as_deref(), Some("uds:/tmp/cc-socks/88641.sock"));
        assert_eq!(f.msg_id.as_deref(), Some("6cea2483-4e51-477f-9d85-0262f7b5ec7c"));
        let env = crate::envelope::parse(&f.content).unwrap();
        assert_eq!(env.from_mode, Some(crate::envelope::Mode::Bypass));
    }

    #[test]
    fn written_frames_read_back() {
        let line = user_line("<x>\n\"q\"", "uds:/tmp/cc-socks/1.sock", Priority::Now, "id-1");
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
        let Inbound::User(f) = parse_line(line.trim_end()).unwrap() else { panic!() };
        assert_eq!(f.content, "<x>\n\"q\"");
        assert_eq!(f.priority, Priority::Now);
    }

    #[test]
    fn unknown_and_control_frames_are_not_errors() {
        assert_eq!(parse_line(r#"{"type":"auth","token":"t"}"#).unwrap(), Inbound::Auth);
        assert_eq!(parse_line(r#"{"type":"future_thing"}"#).unwrap(), Inbound::Other);
        let Inbound::Control { action, .. } = parse_line(r#"{"type":"control","action":"notify_when_idle"}"#).unwrap()
        else {
            panic!()
        };
        assert_eq!(action, "notify_when_idle");
    }

    #[test]
    fn a_user_frame_without_text_is_an_error() {
        assert!(parse_line(r#"{"type":"user","message":{"role":"user","content":""}}"#).is_err());
        assert!(parse_line(r#"{"type":"user","message":{"content":[{"type":"text"}]}}"#).is_err());
        assert!(parse_line("not json").is_err());
    }

    #[test]
    fn refused_receipt_uses_the_expired_encoding() {
        let line = receipt_line(Receipt::Refused, "uds:/a.sock", Some("m1"), "why");
        let v = json::parse(line.trim_end()).unwrap();
        assert_eq!(v.str_at("status"), Some("expired"));
        assert_eq!(v.str_at("status_detail"), Some("refused"));
        assert_eq!(v.str_at("orig_msg_id"), Some("m1"));
    }

    #[test]
    fn dropped_receipt_names_a_known_reason() {
        let line = receipt_line(Receipt::Dropped(DropReason::RateLimited), "uds:/a.sock", Some("m1"), "why");
        let v = json::parse(line.trim_end()).unwrap();
        assert_eq!(v.str_at("status"), Some("dropped"));
        assert_eq!(v.str_at("drop_reason"), Some("rate-limited"));
        assert_eq!(v.get("dropped_msg_ids").unwrap().arr()[0].str(), Some("m1"));
    }

    /// Both control frames read back the way a Claude Code receiver
    /// reads them: action, correlation id, sender.
    #[test]
    fn idle_frames_carry_the_fields_claude_reads() {
        let sub = notify_when_idle_line("uds:/tmp/cc-socks/1-0a1b2c3d.sock", "bypass", "m1");
        let Inbound::Control { action, frame } = parse_line(sub.trim_end()).unwrap() else { panic!() };
        assert_eq!(action, "notify_when_idle");
        assert_eq!(frame.str_at("msg_id"), Some("m1"));
        assert_eq!(frame.str_at("from_mode"), Some("bypass"));
        let note = idle_notice_line("m1", IdleState::Idle, 1792675413813, "uds:/tmp/cc-socks/2.sock", "bypass", "m2");
        let Inbound::Control { action, frame } = parse_line(note.trim_end()).unwrap() else { panic!() };
        assert_eq!(action, "peer_idle_notice");
        assert_eq!(frame.str_at("orig_msg_id"), Some("m1"));
        assert_eq!(frame.str_at("state"), Some("idle"));
        assert_eq!(frame.get("finished_at").and_then(Value::i64), Some(1792675413813));
    }
}
