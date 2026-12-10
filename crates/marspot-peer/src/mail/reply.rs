//! Which message answers which, decided from the record alone, so no
//! agent has to say so (Claude's `SendMessage` cannot):
//!
//! - A message from R to A answers every open question of A's that a
//!   turn of R took up, oldest first, whether it names one of them, an
//!   older question already answered, or nothing; a question it names
//!   that R has not taken up yet is answered too.  One message to the
//!   asker's pane covers all it was asked so far.
//! - A turn that took up questions and sent their asker nothing has
//!   its last text relayed once per asker, naming every question it
//!   took up from that asker.  The relay is marked as one (`relay`):
//!   it is marspot's, not R writing to A.
//! - A message from A to R owes no answer when it is the first A sends
//!   R in the turn of A that took up an answer R wrote A (not a relay):
//!   it is A's reply or acknowledgement.  It still reaches R, it names
//!   R's answer as what it replies to, and A is told it owes nothing.
//!   Only that first message, and only while that turn runs: a second
//!   one, or one from a later turn, owes an answer.  The limit: a new
//!   question A puts as its first message in that turn is taken as the
//!   reply too; what A is told says to send it again.
//! - A turn's last text relayed for questions none of which opened the
//!   turn (each taken in while the turn worked on something else) says
//!   it is the turn's text, not an answer.  That text is the turn's
//!   last one, written after everything the turn took in, so it is
//!   already what followed the question; nothing before it is relayed.
//!   Where the record cannot say whether a question opened its turn (a
//!   record from before reporters said so), the text goes unlabelled.
//! - A message from R to A naming none of A's open questions is a new
//!   question, also while a relayed turn text of R's still waits for A
//!   to read it: that text is marspot's, so nothing R sends after it is
//!   taken as more of it.  R marks a word that adds to its answer by
//!   naming the question (`in_reply_to`); it is then a follow-up.

use super::event::{Ev, How, Kind, Ms};
use super::letter::{self, Who};
use super::machine::{Mail, Msg, Phase};
use super::step::{Cx, Submit};

/// A turn of A that took up an answer R wrote A.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replying {
    pub turn: String,
    /// The answer it took up.
    pub msg: String,
    pub at: Ms,
}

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
    /// Message `id` was taken up by turn `turn` of its recipient: when
    /// it is an answer its sender wrote, the recipient's next message to
    /// that sender in this turn is a reply.
    pub(super) fn took_from(&mut self, id: &str, turn: &str, at: Ms) {
        let Some(m) = self.open.get(id).filter(|m| m.from_pane() && !m.relay && matches!(m.kind, Kind::Answer | Kind::Followup)) else { return };
        let key = (m.to.clone(), m.from.clone());
        if !self.replying.contains_key(&key) && self.replying.len() >= MAX_REPLYING {
            let oldest = self.replying.iter().min_by_key(|(_, r)| r.at).map(|(k, _)| k.clone()).expect("full");
            self.replying.remove(&oldest);
        }
        self.replying.insert(key, Replying { turn: turn.to_string(), msg: id.to_string(), at });
    }

    /// The open questions message `a` was recorded as answering.
    pub(super) fn answered_by(&self, a: &str) -> Vec<String> {
        self.ids(|m| m.answer.as_ref().is_some_and(|(x, _)| x == a))
    }

    pub(super) fn classify(&self, s: &Submit) -> Class {
        let class = |kind, answers: Vec<String>, in_reply_to| Class { kind, answers, in_reply_to, expect_reply: kind == Kind::Question && s.expect_reply };
        let mut taken: Vec<&Msg> = self.open.values().filter(|m| owed_by(m, &s.to, &s.from) && m.phase == Phase::Started).collect();
        taken.sort_by_key(|m| (m.started_at, m.accepted_at));
        let mut answers: Vec<String> = taken.into_iter().map(|m| m.id.clone()).collect();
        if let Some(q) = s.in_reply_to.as_ref().filter(|q| self.open.get(*q).is_some_and(|m| owed_by(m, &s.to, &s.from))) {
            answers.retain(|x| x != q);
            answers.insert(0, q.clone());
        }
        if let Some(first) = answers.first().cloned() {
            return class(Kind::Answer, answers, Some(first));
        }
        if let Some(q) = &s.in_reply_to {
            return class(Kind::Followup, Vec::new(), Some(q.clone()));
        }
        let mut c = class(Kind::Question, Vec::new(), None);
        let turn = self.panes.get(&s.from).and_then(|p| p.turn.as_deref());
        if let Some(r) = self.replying.get(&(s.from.clone(), s.to.clone())).filter(|r| turn == Some(r.turn.as_str())) {
            c.expect_reply = false;
            c.in_reply_to = Some(r.msg.clone());
        }
        c
    }

    /// Turn `turn` of `pane` ended: relay its last text once to each
    /// asker whose questions it took up and left unanswered.
    pub(super) fn relay_turn(&mut self, cx: &mut Cx<'_>, pane: &str, turn: &str, text: Option<&str>, who: Option<&Who>) {
        let mut owed: Vec<&Msg> = self.open.values().filter(|m| m.to == pane && m.phase == Phase::Started && m.turn.as_deref() == Some(turn) && m.owes_reply() && m.answer.is_none()).collect();
        owed.sort_by_key(|m| (m.from.clone(), m.started_at, m.accepted_at));
        // a group goes unlabelled when one of its questions opened the turn or none can say
        let mut groups: Vec<(String, Vec<String>, bool)> = Vec::new();
        for m in owed {
            let answers = m.opened != Some(false);
            match groups.last_mut() {
                Some((asker, qs, any)) if *asker == m.from => {
                    qs.push(m.id.clone());
                    *any |= answers;
                }
                _ => groups.push((m.from.clone(), vec![m.id.clone()], answers)),
            }
        }
        let how = if text.is_some() { How::Relay } else { How::Notice };
        for (asker, qs, opened) in groups {
            for q in &qs {
                self.emit(cx, q, Ev::TurnEnded { turn: turn.to_string() });
            }
            let a = (cx.new_id)();
            let body = letter::relay(pane, who, &qs, &a, how, text.unwrap_or_default(), opened);
            let ev = Ev::Accepted { kind: Kind::Answer, from: pane.to_string(), to: asker, in_reply_to: Some(qs[0].clone()), expect_reply: false, len: body.len() as u64, relay: true, shell_relay: false };
            cx.out.bodies.push((a.clone(), body));
            self.emit(cx, &a, ev);
            for q in &qs {
                self.emit(cx, q, Ev::Answered { answer: a.clone(), how, tell: who.is_some_and(|w| w.tell) });
            }
            self.attempt(cx, &a);
        }
    }
}
