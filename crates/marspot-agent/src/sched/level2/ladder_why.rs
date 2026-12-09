//! Why a step was rolled back, the routing table's rollbacks, and a
//! person's rollback: a stamp newer
//! than the last one applied sends the ladder back as a rollback
//! condition does, to `B` from above it, and holds it where it stands
//! at or below `B`; either way only a reset stamped after it lets it
//! climb again.

use super::super::exec_gate::Rollback;
use super::{Change, LADDER_MAX, Ladder, PLACED_KEPT, PLACED_REFUSED, PLACED_SPAN_S, PLACED_WINDOW_S, Step};

/// Why a step was rolled back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    PlacedRefused,
    /// The routing table placed a pane live on an account at its last
    /// percent while another had room.
    PlacedLast,
    Exec(Rollback),
    /// The kept ladder could not be read: whatever it held, it may have
    /// held a rollback.
    Unreadable,
    /// A person rolled it back, giving this word (`manual:<word>`).
    Manual(Word),
}

impl Why {
    pub fn word(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Why::PlacedRefused => "placed_refused".into(),
            Why::PlacedLast => "placed_last".into(),
            Why::Exec(r) => r.word().into(),
            Why::Unreadable => "unreadable".into(),
            Why::Manual(w) => format!("manual:{}", w.as_str()).into(),
        }
    }

    pub fn of(word: &str) -> Option<Why> {
        match word {
            "placed_refused" => Some(Why::PlacedRefused),
            "placed_last" => Some(Why::PlacedLast),
            "unreadable" => Some(Why::Unreadable),
            _ => match word.strip_prefix("manual:") {
                Some(w) => Some(Why::Manual(Word::of(w)?)),
                None => Rollback::of(word).map(Why::Exec),
            },
        }
    }
}

/// The word a person gave a rollback: lowercase letters, digits, `_`
/// and `-`, at most `Word::MAX` bytes; `unstated` when none is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Word {
    bytes: [u8; Word::MAX],
    len: u8,
}

impl Word {
    pub const MAX: usize = 24;

    /// What a person wrote, lowercased, kept to the allowed characters
    /// and cut to `MAX`: a rollback is never lost for its word.
    pub fn new(written: &str) -> Word {
        let mut w = Word { bytes: [0; Word::MAX], len: 0 };
        let kept = written.bytes().map(|b| b.to_ascii_lowercase()).filter(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-');
        for b in kept.take(Word::MAX) {
            w.bytes[usize::from(w.len)] = b;
            w.len += 1;
        }
        if w.len == 0 {
            return Word::new("unstated");
        }
        w
    }

    /// A word exactly as `as_str` gives it; `None` for any other text.
    pub fn of(text: &str) -> Option<Word> {
        let w = Word::new(text);
        (w.as_str() == text).then_some(w)
    }

    pub fn as_str(&self) -> &str {
        // only ascii is ever stored
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl Step {
    /// The highest step a person's `sched.ladder_max` lets the ladder
    /// stand on, never above `LADDER_MAX`: none set, `LADDER_MAX`; a
    /// word that names no step, `Shadow`, the most careful.
    pub fn cap_of(setting: Option<&str>) -> Step {
        setting.map_or(LADDER_MAX, |w| Step::of(w).unwrap_or(Step::Shadow)).min(LADDER_MAX)
    }
}

impl Ladder {
    /// A person's rollback stamped `stamp`, applied once: a stamp no
    /// newer than the last one applied changes nothing.
    pub fn manual(&mut self, stamp: i64, word: Word, now: i64) -> Option<Change> {
        if stamp <= self.rollback_at {
            return None;
        }
        self.rollback_at = stamp;
        // a reset left in the settings from before says nothing of this rollback
        self.reset_at = self.reset_at.max(stamp);
        self.go(self.step.min(Step::B), Some(Why::Manual(word)), now)
    }
}

/// The routing table's rollbacks (see the module of `ladder`).
impl Ladder {
    /// The routing table places live work and its rollbacks are armed:
    /// `A` and `B`.  From `C` the executor's own rollbacks hold.
    fn routing_armed(&self) -> bool {
        self.routes_live() && self.step < Step::C
    }

    /// Back to `Shadow` for a routing rollback.  A ladder rolled back
    /// already keeps the reason it was rolled back for, which only a
    /// reset clears; the change says this one, for the log.
    fn fall(&mut self, why: Why, at: i64) -> Option<Change> {
        let kept = self.rolled;
        let c = self.go(Step::Shadow, Some(why), at);
        if kept.is_some() {
            self.rolled = kept;
        }
        c
    }

    /// A pane the table placed live at `placed_at` was refused at `at`.
    /// The caller hands on neither a pane placed short nor a refusal of
    /// the five-hour window (see the module of `ladder`).
    pub fn placed_refused(&mut self, placed_at: i64, at: i64) -> Option<Change> {
        if !self.routing_armed() || at - placed_at > PLACED_WINDOW_S {
            return None;
        }
        self.placed_refused.retain(|t| at - t < PLACED_SPAN_S);
        let len = self.placed_refused.len();
        if len >= PLACED_KEPT {
            self.placed_refused.drain(..len + 1 - PLACED_KEPT);
        }
        self.placed_refused.push(at);
        if self.placed_refused.len() >= PLACED_REFUSED {
            return self.fall(Why::PlacedRefused, at);
        }
        None
    }

    /// The table placed a pane live at `at` on an account at its last
    /// percent for the pane's class while another had room
    /// (`route::Placed::last`).
    pub fn placed_last(&mut self, at: i64) -> Option<Change> {
        if !self.routing_armed() {
            return None;
        }
        self.fall(Why::PlacedLast, at)
    }
}

#[cfg(test)]
#[path = "ladder_why_tests.rs"]
mod tests;
