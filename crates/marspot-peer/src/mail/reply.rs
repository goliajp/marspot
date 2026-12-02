//! Which message answers which, decided from the record alone, so no
//! agent has to say so (Claude's `SendMessage` cannot):
//!
//! - A message from R to A answers A's open question to R when it names
//!   it (`in_reply_to`) or is sent in the turn of R that took the
//!   question up; and it answers with it every other open question
//!   from A that a turn of R already took up.  One message to the
//!   asker's pane covers all it was asked so far.
//! - A turn that took up questions and sent their asker nothing has
//!   its last text relayed once per asker, naming every question it
//!   took up from that asker.
//! - A message from A to R owes no answer when a turn of A took up a
//!   message R sent A itself and A has sent R nothing since: it is A's
//!   reply or acknowledgement.  It still reaches R; only no turn text of
//!   R's is relayed back for it.  A turn text marspot relayed for R is
//!   not R writing to A, so what A sends after reading one owes an
//!   answer as usual.  The limit: a new question A sends R right after
//!   reading a message R wrote is taken as that reply too, and then gets
//!   only what R sends itself.
//! - A turn's last text relayed for questions it did not open (taken
//!   in while the turn worked on something else) says it is the turn's
//!   text, not an answer.  That text is the turn's last one, written
//!   after everything the turn took in, so it is already what followed
//!   the question; nothing before it is relayed.

use super::event::{Ev, How, Kind, Ms};
use super::letter::{self, Who};
use super::machine::{Mail, Msg, Phase};
use super::step::{Cx, Submit};

/// Pairs of panes remembered as replying, at most.
pub const MAX_REPLYING: usize = 1024;

/// What a submitted message is, as the record sees it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Class {
    pub kind: Kind,
    /// The questions it answers, the one it names first.
    pub answers: Vec<String>,
    pub in_reply_to: Option<String>,
    pub expect_reply: bool,
}

fn owed_by(m: &Msg, asker: &str, receiver: &str) -> bool {
    m.from == asker && m.to == receiver && m.owes_reply() && m.answer.is_none()
}

impl Mail {
    /// Message `id` was taken up by a turn: its recipient now owes its
    /// sender a reply, if the sender is a pane that wrote it itself.
    pub(super) fn took_from(&mut self, id: &str, at: Ms) {
        let Some(m) = self.open.get(id).filter(|m| m.from_pane()) else { return };
        // a relayed turn text: its questions are still open, as Read comes after Started
        if self.open.values().any(|q| matches!(&q.answer, Some((a, How::Relay | How::Notice)) if a == id)) {
            return;
        }
        let key = (m.to.clone(), m.from.clone());
        if !self.replying.contains_key(&key) && self.replying.len() >= MAX_REPLYING {
            let oldest = self.replying.iter().min_by_key(|(_, t)| **t).map(|(k, _)| k.clone()).expect("full");
            self.replying.remove(&oldest);
        }
        self.replying.insert(key, at);
    }

    /// The open questions message `a` was recorded as answering.
    pub(super) fn answered_by(&self, a: &str) -> Vec<String> {
        self.ids(|m| m.answer.as_ref().is_some_and(|(x, _)| x == a))
    }

    pub(super) fn classify(&self, s: &Submit) -> Class {
        let class = |kind, answers: Vec<String>, in_reply_to| Class { kind, answers, in_reply_to, expect_reply: kind == Kind::Question && s.expect_reply };
        let first = |q: String| {
            let mut all = vec![q.clone()];
            all.extend(self.ids(|m| owed_by(m, &s.to, &s.from) && m.phase == Phase::Started && m.id != q));
            class(Kind::Answer, all, Some(q))
        };
        if let Some(q) = &s.in_reply_to {
            return match self.open.get(q) {
                Some(m) if owed_by(m, &s.to, &s.from) => first(q.clone()),
                _ => class(Kind::Followup, Vec::new(), Some(q.clone())),
            };
        }
        let turn = self.panes.get(&s.from).and_then(|p| p.turn.as_ref());
        let in_turn = self.open.values().filter(|m| owed_by(m, &s.to, &s.from) && m.phase == Phase::Started && turn.is_some() && m.turn.as_ref() == turn);
        if let Some(m) = in_turn.min_by_key(|m| (m.started_at, m.accepted_at)) {
            return first(m.id.clone());
        }
        let relayed = |m: &&Msg| m.from == s.to && m.to == s.from && matches!(m.answer, Some((_, How::Relay))) && m.phase < Phase::Read;
        if let Some(m) = self.open.values().find(relayed) {
            return class(Kind::Followup, Vec::new(), Some(m.id.clone()));
        }
        let mut c = class(Kind::Question, Vec::new(), None);
        if self.replying.contains_key(&(s.from.clone(), s.to.clone())) {
            c.expect_reply = false;
        }
        c
    }

    /// Turn `turn` of `pane` ended: relay its last text once to each
    /// asker whose questions it took up and left unanswered.
    pub(super) fn relay_turn(&mut self, cx: &mut Cx<'_>, pane: &str, turn: &str, text: Option<&str>, who: Option<&Who>) {
        let mut owed: Vec<&Msg> = self.open.values().filter(|m| m.to == pane && m.phase == Phase::Started && m.turn.as_deref() == Some(turn) && m.owes_reply() && m.answer.is_none()).collect();
        owed.sort_by_key(|m| (m.from.clone(), m.started_at, m.accepted_at));
        let mut groups: Vec<(String, Vec<String>, bool)> = Vec::new();
        for m in owed {
            match groups.last_mut() {
                Some((asker, qs, opened)) if *asker == m.from => {
                    qs.push(m.id.clone());
                    *opened |= m.opened;
                }
                _ => groups.push((m.from.clone(), vec![m.id.clone()], m.opened)),
            }
        }
        let how = if text.is_some() { How::Relay } else { How::Notice };
        for (asker, qs, opened) in groups {
            for q in &qs {
                self.emit(cx, q, Ev::TurnEnded { turn: turn.to_string() });
            }
            let a = (cx.new_id)();
            let body = letter::relay(pane, who, &qs, &a, how, text.unwrap_or_default(), opened);
            let ev = Ev::Accepted { kind: Kind::Answer, from: pane.to_string(), to: asker, in_reply_to: Some(qs[0].clone()), expect_reply: false, len: body.len() as u64 };
            cx.out.bodies.push((a.clone(), body));
            self.emit(cx, &a, ev);
            for q in &qs {
                self.emit(cx, q, Ev::Answered { answer: a.clone(), how, tell: who.is_some_and(|w| w.tell) });
            }
            self.attempt(cx, &a);
        }
    }
}
