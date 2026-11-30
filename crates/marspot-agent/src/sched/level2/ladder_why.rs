//! Why a step was rolled back, and a person's rollback: a stamp newer
//! than the last one applied sends the ladder back as a rollback
//! condition does, to `B` from above it, and holds it where it stands
//! at or below `B`; either way only a reset stamped after it lets it
//! climb again.

use super::super::exec_gate::Rollback;
use super::{Change, LADDER_MAX, Ladder, Step};

/// Why a step was rolled back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    PlacedRefused,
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
            Why::Exec(r) => r.word().into(),
            Why::Unreadable => "unreadable".into(),
            Why::Manual(w) => format!("manual:{}", w.as_str()).into(),
        }
    }

    pub fn of(word: &str) -> Option<Why> {
        match word {
            "placed_refused" => Some(Why::PlacedRefused),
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

#[cfg(test)]
#[path = "ladder_why_tests.rs"]
mod tests;
