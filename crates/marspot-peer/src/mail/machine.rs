//! Every open message's state, as the record's events made it.
//!
//! [`Mail::apply`] is the only thing that changes a message, and it
//! reads nothing but the event: the state after any run of events is
//! the state a replay of the same events gives.  Deciding which events
//! to write is [`Mail::step`] (in `step`), which reads the state and
//! what was observed, and applies each event as it writes it.  A closed
//! message leaves the state: what is kept is only what is open.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::backoff::backoff;
use super::event::{Ev, Event, How, Kind, Ms};
pub use super::asked::label;
pub use super::phase::Phase;

pub const SECOND: Ms = 1_000;
pub const MINUTE: Ms = 60 * SECOND;
pub const HOUR: Ms = 60 * MINUTE;

/// How long a message waits for a session in its pane to take it.
pub const HAND_LIMIT: Ms = 30 * MINUTE;
/// How long a message whose sender asked for no answer is held for a
/// turn of its pane to go with, before it is handed over all the same.
pub const HOLD_LIMIT: Ms = 30 * MINUTE;
/// How long an answer waits for a session in the asker's pane.
pub const HAND_BACK_LIMIT: Ms = 24 * HOUR;
/// How long a handed message waits for a turn to take it up.
pub const START_LIMIT: Ms = 24 * HOUR;
/// How long a turn that took up a message owing an answer may run
/// without its end being seen (lost during a shell update, or the
/// session died without a word).
pub const STARTED_LIMIT: Ms = 24 * HOUR;
/// How long a handed-back answer stays open waiting to be seen read.
pub const READ_LIMIT: Ms = 7 * 24 * HOUR;
/// How long after a pane's session was closed for good what no turn took
/// up waits before it fails.  The report that a turn took a message up
/// comes from another process (the shell's codex worker, an agent's hook)
/// and may arrive after the close: each waits up to `report::WAIT` for an
/// answer and is then left in the outbox, read when the reporter asks.
pub const ENDED_GRACE: Ms = 10 * SECOND;
/// Open messages, all together and per recipient pane.
pub const MAX_OPEN: usize = 4096;
pub const MAX_OPEN_PER_PANE: usize = 256;

/// Who sends marspot's own notices.
pub const MARSPOT: &str = "marspot";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub id: String,
    pub kind: Kind,
    /// The sender's pane address, `external:NAME`, [`MARSPOT`], or the
    /// address the shell's own messages name.
    pub from: String,
    /// The recipient's pane address.
    pub to: String,
    pub in_reply_to: Option<String>,
    pub expect_reply: bool,
    pub len: u64,
    /// A turn's text relayed by marspot, not written by `from`.
    pub relay: bool,
    /// A turn's text the shell relayed in a frame from `from`.
    pub shell_relay: bool,
    pub accepted_at: Ms,
    pub phase: Phase,
    /// When the current wait for a session to take it began: accepted,
    /// or handed again.
    pub pending_since: Ms,
    /// An attempt was written and no outcome yet.
    pub attempt_open: bool,
    pub failures: u32,
    pub retry_at: Option<Ms>,
    pub session: Option<String>,
    pub handed_at: Option<Ms>,
    pub turn: Option<String>,
    /// When a turn took it up.
    pub started_at: Option<Ms>,
    /// It was what started that turn; None when the record does not say.
    pub opened: Option<bool>,
    pub answer: Option<(String, How)>,
    pub answered_at: Option<Ms>,
    /// Its session is told once the relayed answer reached the asker.
    pub tell: bool,
    /// When the open attempt was written.
    pub attempt_at: Option<Ms>,
    /// Why it is being handed again, said to the next session.
    pub note: Option<String>,
    /// It was held for a turn of its pane until then (`hold`); kept
    /// once it is let go, so its hand-over says why it came late.
    pub held_until: Option<Ms>,
}

impl Msg {
    fn from_accepted(e: &Event) -> Option<Msg> {
        let Ev::Accepted { kind, from, to, in_reply_to, expect_reply, len, relay, shell_relay } = &e.ev else { return None };
        Some(Msg {
            id: e.id.clone(),
            kind: *kind,
            from: from.clone(),
            to: to.clone(),
            in_reply_to: in_reply_to.clone(),
            expect_reply: *expect_reply,
            len: *len,
            relay: *relay,
            shell_relay: *shell_relay,
            accepted_at: e.at,
            phase: Phase::Accepted,
            pending_since: e.at,
            attempt_open: false,
            failures: 0,
            retry_at: None,
            session: None,
            handed_at: None,
            turn: None,
            started_at: None,
            opened: None,
            answer: None,
            answered_at: None,
            tell: false,
            attempt_at: None,
            note: None,
            held_until: None,
        })
    }

    /// The sender is a pane that can take an answer.
    pub fn from_pane(&self) -> bool {
        self.from != MARSPOT && !self.from.starts_with("external:") && !super::letter::from_marspot(&self.from)
    }

    pub fn owes_reply(&self) -> bool {
        self.kind == Kind::Question && self.expect_reply && self.from_pane()
    }

    pub(super) fn closed(&self) -> bool {
        matches!(self.phase, Phase::Read | Phase::Lapsed | Phase::Failed) || (!self.owes_reply() && self.phase >= Phase::Started) || (self.kind == Kind::Answer && super::letter::from_marspot(&self.to))
    }

    /// When nothing reaching it by then means it fails.
    pub fn give_up_at(&self) -> Option<Ms> {
        match self.phase {
            Phase::Held => None,
            Phase::Accepted if self.kind == Kind::Answer => Some(self.pending_since + HAND_BACK_LIMIT),
            Phase::Accepted => Some(self.pending_since + HAND_LIMIT),
            Phase::Handed => self.handed_at.map(|t| t + START_LIMIT),
            Phase::Started if self.owes_reply() && self.answer.is_none() => {
                Some(self.started_at.or(self.handed_at).unwrap_or(self.accepted_at) + STARTED_LIMIT)
            }
            Phase::HandedBack => self.answered_at.map(|t| t + READ_LIMIT),
            _ => None,
        }
    }

    /// The next time something is due for it.
    pub fn due(&self) -> Option<Ms> {
        if self.phase == Phase::Held {
            return self.held_until;
        }
        let retry = if self.phase == Phase::Accepted && !self.attempt_open { self.retry_at } else { None };
        [retry, self.give_up_at()].into_iter().flatten().min()
    }
}

/// What is known of a pane right now; reported again after a restart,
/// so never written down.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneNow {
    pub turn: Option<String>,
    pub busy_since: Option<Ms>,
    /// The tool call last announced as about to send from this pane,
    /// and when: a row older than that is not the message it sent.
    pub sending: Option<(String, Ms)>,
    /// The session was closed for good: when what no turn took up fails.
    pub ended: Option<Ms>,
}

#[derive(Debug, Default)]
pub struct Mail {
    pub open: BTreeMap<String, Msg>,
    /// How the last messages from panes ended (`asked`), as their
    /// events closed them.
    pub ended: std::collections::VecDeque<super::asked::Ended>,
    pub panes: HashMap<String, PaneNow>,
    /// What each pane address was last called (`base#code`), as senders
    /// and reporters said; for text only, so never written down.
    pub names: HashMap<String, String>,
    /// Panes whose hooks say nothing of their turns (`step_end`), as the
    /// shell says; never written down.
    pub silent: HashSet<String>,
    /// `(a, b)` → the turn of pane a that took up an answer pane b wrote
    /// a, while a has sent b nothing since (`reply`).
    pub replying: BTreeMap<(String, String), super::reply::Replying>,
}

impl Mail {
    /// Change the state by one event: the one place it changes.
    pub fn apply(&mut self, e: &Event) {
        if let Ev::Accepted { from, to, .. } = &e.ev {
            self.replying.remove(&(from.clone(), to.clone()));
            if !self.open.contains_key(&e.id)
                && let Some(m) = Msg::from_accepted(e)
            {
                self.open.insert(e.id.clone(), m);
            }
            return;
        }
        if let Ev::Started { turn, .. } = &e.ev {
            self.took_from(&e.id, turn, e.at);
        }
        let Some(m) = self.open.get_mut(&e.id) else { return };
        match &e.ev {
            Ev::Accepted { .. } => {}
            Ev::Held { until } => {
                m.phase = Phase::Held;
                m.held_until = Some(*until);
            }
            Ev::Attempt => {
                if m.phase == Phase::Held {
                    // let go: the wait for a session starts now
                    m.phase = Phase::Accepted;
                    m.pending_since = e.at;
                }
                m.attempt_open = true;
                m.attempt_at = Some(e.at);
                m.retry_at = None;
            }
            Ev::Handed { session } => {
                m.attempt_open = false;
                m.failures = 0;
                m.retry_at = None;
                m.session = Some(session.clone());
                m.handed_at = Some(e.at);
                if m.phase == Phase::Accepted {
                    m.phase = Phase::Handed;
                }
            }
            Ev::AttemptFailed { .. } => {
                m.attempt_open = false;
                m.failures += 1;
                m.retry_at = Some(e.at + backoff(m.failures));
            }
            Ev::Rehand { reason } => {
                m.phase = Phase::Accepted;
                m.pending_since = e.at;
                m.attempt_open = false;
                m.failures = 0;
                m.retry_at = Some(e.at);
                m.session = None;
                m.handed_at = None;
                m.turn = None;
                m.started_at = None;
                m.note = Some(reason.clone());
            }
            Ev::Started { turn, opened } => {
                m.phase = Phase::Started;
                m.attempt_open = false;
                m.turn = Some(turn.clone());
                m.started_at = Some(e.at);
                m.opened = *opened;
            }
            Ev::TurnEnded { .. } => {}
            Ev::Answered { answer, how, tell } => {
                m.phase = Phase::Answered;
                m.tell = *tell;
                m.answer = Some((answer.clone(), *how));
                m.answered_at = Some(e.at);
            }
            Ev::HandedBack => m.phase = Phase::HandedBack,
            Ev::Read => m.phase = Phase::Read,
            Ev::Lapsed => m.phase = Phase::Lapsed,
            Ev::Failed { .. } => m.phase = Phase::Failed,
            Ev::Notified { .. } => {}
        }
        if m.closed()
            && let Some(m) = self.open.remove(&e.id)
        {
            self.note_end(&m, e);
        }
    }

    /// The earliest time something is due.
    pub fn next_due(&self) -> Option<Ms> {
        self.open.values().filter_map(Msg::due).chain(self.panes.values().filter_map(|p| p.ended)).min()
    }

    pub fn open_to(&self, pane: &str) -> usize {
        self.open.values().filter(|m| m.to == pane).count()
    }
}
