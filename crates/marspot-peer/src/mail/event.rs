//! The facts the message record is made of: one line of JSON per
//! event, appended and never changed.  A reader skips a line it cannot
//! use (an event it does not know, a version outside its range, a line
//! cut short by a crash), and fields it does not know.

use crate::json::{self, Value, obj};

/// Milliseconds since the Unix epoch.
pub type Ms = i64;

/// The record version this build writes, and the oldest it reads.
pub const VERSION: i64 = 1;
pub const MIN_COMPAT: i64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An ordinary message; the recipient owes an answer unless the
    /// sender said it expects none, or it is the sender's reply to a
    /// message of the recipient's it took up (`reply`).
    Question,
    /// The answer to a question.
    Answer,
    /// More on a question that already has its answer.
    Followup,
    /// marspot's own word about a message: it failed, or a turn ended
    /// without text.
    Notice,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Question => "question",
            Kind::Answer => "answer",
            Kind::Followup => "followup",
            Kind::Notice => "notice",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "question" => Kind::Question,
            "answer" => Kind::Answer,
            "followup" => Kind::Followup,
            "notice" => Kind::Notice,
            _ => return None,
        })
    }
}

/// How a question got its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The recipient sent one.
    Explicit,
    /// Its turn ended without one, and the turn's last text went back.
    Relay,
    /// Its turn ended with no text at all; a notice said so.
    Notice,
}

impl How {
    pub fn name(self) -> &'static str {
        match self {
            How::Explicit => "explicit",
            How::Relay => "relay",
            How::Notice => "notice",
        }
    }
    pub fn parse(s: &str) -> Option<How> {
        Some(match s {
            "explicit" => How::Explicit,
            "relay" => How::Relay,
            "notice" => How::Notice,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ev {
    /// `relay`: a turn's text marspot relays for the pane it names as
    /// sender, not something that pane wrote; a record from before the
    /// field reads as false.  `shell_relay`: a turn's text the shell
    /// relayed itself in a frame from the pane it names; replies count it
    /// as that pane's (not a `relay`), but nobody is told when it fails
    /// for a recipient that closed.  A record without it reads as false.
    Accepted { kind: Kind, from: String, to: String, in_reply_to: Option<String>, expect_reply: bool, len: u64, relay: bool, shell_relay: bool },
    /// It asks for no answer and waits for a turn of its pane, until
    /// `until` at the latest.  A reader that skips this sees a message
    /// accepted and never tried, and hands it over at once.
    Held { until: Ms },
    /// A hand-over to the recipient's session is about to be made.
    Attempt,
    Handed { session: String },
    AttemptFailed { reason: String },
    /// The session it was handed to went before reading it: hand it to
    /// the pane's next one.
    Rehand { reason: String },
    /// `opened`: the message was what started the turn, not taken in
    /// while the turn was already working on something else; None in a
    /// record from before reporters said so.
    Started { turn: String, opened: Option<bool> },
    TurnEnded { turn: String },
    /// `tell`: the recipient's session is told once the relayed answer
    /// reached the asker (its reporter asked for that).
    Answered { answer: String, how: How, tell: bool },
    /// The answer reached the asker's session.
    HandedBack,
    /// The asker's session took the answer up in a turn.
    Read,
    /// The answer was handed back long ago and no turn of the asker
    /// was seen taking it up; the message is closed.  Or the message was
    /// handed to a pane that never says what its turns take up.
    Lapsed,
    Failed { reason: String },
    /// An idle notice for subscription `id` went to subscriber `to`,
    /// or did not (`reason`).  The subscription is no open message.
    Notified { to: String, reason: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub at: Ms,
    /// The message's id: the frame's `msg_id`.
    pub id: String,
    pub ev: Ev,
}

impl Event {
    pub fn new(at: Ms, id: &str, ev: Ev) -> Event {
        Event { at, id: id.to_string(), ev }
    }

    pub fn name(&self) -> &'static str {
        match &self.ev {
            Ev::Accepted { .. } => "accepted",
            Ev::Held { .. } => "held",
            Ev::Attempt => "attempt",
            Ev::Handed { .. } => "handed",
            Ev::AttemptFailed { .. } => "attempt_failed",
            Ev::Rehand { .. } => "rehand",
            Ev::Started { .. } => "started",
            Ev::TurnEnded { .. } => "turn_ended",
            Ev::Answered { .. } => "answered",
            Ev::HandedBack => "handed_back",
            Ev::Read => "read",
            Ev::Lapsed => "lapsed",
            Ev::Failed { .. } => "failed",
            Ev::Notified { .. } => "notified",
        }
    }

    /// One line, without its newline.
    pub fn to_line(&self) -> String {
        let mut v = obj([("v", VERSION.into()), ("at", self.at.into()), ("id", self.id.as_str().into()), ("ev", self.name().into())]);
        match &self.ev {
            Ev::Accepted { kind, from, to, in_reply_to, expect_reply, len, relay, shell_relay } => {
                v.set("kind", kind.name().into());
                v.set("from", from.as_str().into());
                v.set("to", to.as_str().into());
                if let Some(q) = in_reply_to {
                    v.set("in_reply_to", q.as_str().into());
                }
                v.set("expect_reply", (*expect_reply).into());
                v.set("len", (*len as i64).into());
                if *relay {
                    v.set("relay", true.into());
                }
                if *shell_relay {
                    v.set("shell_relay", true.into());
                }
            }
            Ev::Held { until } => v.set("until", (*until).into()),
            Ev::Handed { session } => v.set("session", session.as_str().into()),
            Ev::AttemptFailed { reason } | Ev::Rehand { reason } | Ev::Failed { reason } => v.set("reason", reason.as_str().into()),
            Ev::Started { turn, opened } => {
                v.set("turn", turn.as_str().into());
                if let Some(o) = opened {
                    v.set("opened", (*o).into());
                }
            }
            Ev::TurnEnded { turn } => v.set("turn", turn.as_str().into()),
            Ev::Answered { answer, how, tell } => {
                v.set("answer", answer.as_str().into());
                v.set("how", how.name().into());
                if *tell {
                    v.set("tell", true.into());
                }
            }
            Ev::Notified { to, reason } => {
                v.set("to", to.as_str().into());
                if let Some(r) = reason {
                    v.set("reason", r.as_str().into());
                }
            }
            Ev::Attempt | Ev::HandedBack | Ev::Read | Ev::Lapsed => {}
        }
        v.to_json()
    }

    /// The event on `line`; None for anything a reader of this version
    /// skips.
    pub fn parse(line: &str) -> Option<Event> {
        let v = json::parse(line).ok()?;
        let ver = v.get("v")?.i64()?;
        if !(MIN_COMPAT..=VERSION).contains(&ver) {
            return None;
        }
        let at = v.get("at")?.i64()?;
        let id = v.str_at("id")?.to_string();
        let s = |k: &str| v.str_at(k).map(str::to_string);
        let ev = match v.str_at("ev")? {
            "accepted" => Ev::Accepted {
                kind: Kind::parse(v.str_at("kind")?)?,
                from: s("from")?,
                to: s("to")?,
                in_reply_to: s("in_reply_to"),
                expect_reply: v.get("expect_reply").and_then(Value::bool).unwrap_or(true),
                len: v.get("len").and_then(Value::i64).unwrap_or(0).max(0) as u64,
                relay: v.get("relay").and_then(Value::bool) == Some(true),
                shell_relay: v.get("shell_relay").and_then(Value::bool) == Some(true),
            },
            "held" => Ev::Held { until: v.get("until")?.i64()? },
            "attempt" => Ev::Attempt,
            "handed" => Ev::Handed { session: s("session")? },
            "attempt_failed" => Ev::AttemptFailed { reason: s("reason")? },
            "rehand" => Ev::Rehand { reason: s("reason")? },
            "started" => Ev::Started { turn: s("turn")?, opened: v.get("opened").and_then(Value::bool) },
            "turn_ended" => Ev::TurnEnded { turn: s("turn")? },
            "answered" => Ev::Answered { answer: s("answer")?, how: How::parse(v.str_at("how")?)?, tell: v.get("tell").and_then(Value::bool) == Some(true) },
            "handed_back" => Ev::HandedBack,
            "read" => Ev::Read,
            "lapsed" => Ev::Lapsed,
            "failed" => Ev::Failed { reason: s("reason")? },
            "notified" => Ev::Notified { to: s("to")?, reason: s("reason") },
            _ => return None,
        };
        Some(Event { at, id, ev })
    }
}

/// An id a sender may give a message: it names a file, so only
/// letters, digits and `-`, at most 64.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The UTC day `at` falls on, `YYYYMMDD`: the name of its record file.
pub fn day_of(at: Ms) -> String {
    let days = at.div_euclid(86_400_000);
    let (y, m, d) = civil(days);
    format!("{y:04}{m:02}{d:02}")
}

/// `HH:MM` UTC, for status text.
pub fn clock_of(at: Ms) -> String {
    let mins = at.div_euclid(60_000).rem_euclid(1440);
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

// days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm)
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The id's first 8 characters, as status text names a message.
pub fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
