//! How messages end without an answer: a pane closes, a limit passes.
//! Who should hear of it hears through a notice: the sender, and the
//! pane the message was for; the recipient of an answer that could not
//! be handed back also sees it on its pane.

use super::event::{Ev, Kind, Ms, short};
use super::machine::{ENDED_GRACE, MARSPOT, Mail, Msg, Phase, label};
use super::step::{Cx, Effect};

/// [`ENDED_GRACE`], or `MARSPOT_TEST_MAIL_ENDED_GRACE_MS` in tests that
/// run the message process.
fn ended_grace() -> Ms {
    std::env::var("MARSPOT_TEST_MAIL_ENDED_GRACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(ENDED_GRACE)
}

impl Mail {
    pub(super) fn pane_closed(&mut self, cx: &mut Cx<'_>, pane: &str) {
        self.panes.remove(pane);
        let name = label(&self.names, pane);
        // a question already answered waits only for its asker now
        for id in self.ids(|m| m.to == pane && m.phase < Phase::Answered) {
            self.fail(cx, &id, format!("{name} closed"), Some(pane));
        }
        for id in self.ids(|m| m.from == pane && m.owes_reply() && m.answer.is_none()) {
            self.emit(cx, &id, Ev::Failed { reason: format!("{name}, which asked, closed") });
        }
    }

    /// The session in `pane` was closed for good.  What it took up is
    /// left to the turn's end or the pane's close; the rest fails once
    /// [`ENDED_GRACE`] has passed, so that a turn start reported late is
    /// still counted.  A second word does not put that off.
    pub(super) fn pane_ended(&mut self, cx: &mut Cx<'_>, pane: &str) {
        let at = cx.now + ended_grace();
        let p = self.panes.entry(pane.to_string()).or_default();
        p.ended = Some(p.ended.map_or(at, |t| t.min(at)));
    }

    /// What no turn of ended `pane` took up fails, told to its sender and
    /// not to the pane, which is gone.
    fn ended_now(&mut self, cx: &mut Cx<'_>, pane: &str) {
        if let Some(p) = self.panes.get_mut(pane) {
            p.ended = None;
        }
        let name = label(&self.names, pane);
        for id in self.ids(|m| m.to == pane && m.phase < Phase::Started) {
            self.fail(cx, &id, format!("{name} was closed before it took the message up"), Some(pane));
        }
    }

    pub(super) fn tick(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now;
        let ended: Vec<String> = self.panes.iter().filter(|(_, p)| p.ended.is_some_and(|t| t <= now)).map(|(k, _)| k.clone()).collect();
        for pane in ended {
            self.ended_now(cx, &pane);
        }
        for id in self.ids(|m| m.due().is_some_and(|t| t <= now)) {
            // letting one pane's held messages go makes the others not due
            let Some(m) = self.open.get(&id).filter(|m| m.due().is_some_and(|t| t <= now)) else { continue };
            if m.phase == Phase::Held {
                let to = m.to.clone();
                self.let_go(cx, &to);
                continue;
            }
            let to_name = label(&self.names, &m.to);
            if m.give_up_at().is_some_and(|t| t <= now) {
                match m.phase {
                    Phase::HandedBack => self.emit(cx, &id, Ev::Lapsed),
                    Phase::Handed => {
                        let reason = format!("{to_name} did not take it up in 24 hours");
                        self.fail(cx, &id, reason, None);
                    }
                    Phase::Started => {
                        let reason = format!("{to_name} did not finish the turn that took it up in 24 hours");
                        let (to, from, from_pane) = (m.to.clone(), m.from.clone(), m.from_pane());
                        if from_pane {
                            cx.out.effects.push(Effect::Show { pane: from, text: format!("your message {} to {to} failed: {reason}", short(&id)) });
                        }
                        self.fail(cx, &id, reason, None);
                    }
                    _ => {
                        let reason = format!("no session in {to_name} could take it");
                        self.fail(cx, &id, reason, None);
                    }
                }
            } else {
                self.attempt(cx, &id);
            }
        }
    }

    /// What a session was found to have of message `id`, asked after a
    /// restart cut a hand-over short or a session went mid-turn.
    pub(super) fn looked_up(&mut self, cx: &mut Cx<'_>, id: &str, found: bool, session: Option<String>) {
        let Some(m) = self.open.get(id) else { return };
        match (m.phase, found) {
            (Phase::Accepted, true) => self.hand_ok(cx, id, session.unwrap_or_default()),
            (Phase::Accepted, false) => self.attempt(cx, id),
            (Phase::Started, false) if m.owes_reply() && m.answer.is_none() => {
                let reason = "the session before this one in your pane stopped while working on this message".to_string();
                self.emit(cx, id, Ev::Rehand { reason });
                self.attempt(cx, id);
            }
            _ => {}
        }
    }

    /// `note` for handing over `m`, and for a question to a silent pane
    /// how to answer it: nobody brings back what its turn says at its end.
    /// Only if it asks something: an old program's answer is recorded as
    /// a question of its own, and two such panes would go on for good.
    pub(super) fn ask_for_a_message(&self, m: &Msg, note: Option<String>) -> Option<String> {
        if !m.owes_reply() || !self.silent.contains(&m.to) {
            return note;
        }
        let how = format!("if this asks you something, answer with the SendMessage tool, to=\"{}\"; the text your turn ends with does not reach the sender. An answer or a thank-you needs no reply", m.from);
        Some(note.map_or(how.clone(), |n| format!("{n}. {how}")))
    }

    /// Message `id` was just handed over.  To a pane whose hooks never say
    /// what a turn took up (a marspot-peer of 0.23.0 or earlier beside a
    /// newer shell) that is the last word on it: it is over, neither
    /// handed over again nor called undelivered later.  With it goes what
    /// it answered, which waits only to be seen read.
    pub(super) fn unheard(&mut self, cx: &mut Cx<'_>, id: &str) {
        if !self.open.get(id).is_some_and(|m| m.phase == Phase::Handed && self.silent.contains(&m.to)) {
            return;
        }
        for q in self.answered_by(id) {
            if self.open.get(&q).is_some_and(|q| q.phase == Phase::HandedBack) {
                self.emit(cx, &q, Ev::Lapsed);
            }
        }
        self.emit(cx, id, Ev::Lapsed);
    }

    /// Fail message `id`, and tell whoever is waiting on it.  `closed`:
    /// a pane that just closed, which is told nothing; when it is the
    /// asker a turn's text was relayed to, nobody is.
    pub(super) fn fail(&mut self, cx: &mut Cx<'_>, id: &str, reason: String, closed: Option<&str>) {
        let Some(m) = self.open.get(id).cloned() else { return };
        self.emit(cx, id, Ev::Failed { reason: reason.clone() });
        if m.kind == Kind::Answer {
            let qs: Vec<_> = self.answered_by(id).into_iter().filter_map(|q| self.open.get(&q).cloned()).collect();
            let Some(q) = qs.first().cloned() else { return };
            for q in &qs {
                self.emit(cx, &q.id, Ev::Failed { reason: format!("its answer could not be handed back: {reason}") });
            }
            let ids = qs.iter().map(|q| short(&q.id)).collect::<Vec<_>>().join(", ");
            // a turn's text marspot relayed to an asker that has closed is
            // nobody's loss: the answerer sent nothing, the asker is gone
            if (m.relay || m.shell_relay) && closed == Some(m.to.as_str()) {
                eprintln!("marspot-mail: relayed turn text {} for {ids} dropped: {reason}", short(id));
                return;
            }
            let asker = label(&self.names, &q.from);
            let text = format!("marspot: your turn's answer to {asker} (message {ids}) was not delivered: {reason}. {asker} did not get it. If it is still needed, send it to {asker} yourself with SendMessage, or tell the user");
            cx.out.effects.push(Effect::Show { pane: q.to.clone(), text: text.clone() });
            if closed != Some(q.to.as_str()) {
                self.notice(cx, &q.to, text);
            }
            return;
        }
        if m.kind == Kind::Notice {
            // a notice that failed is told to nobody: telling would be
            // another notice
            return;
        }
        if m.shell_relay && closed == Some(m.to.as_str()) {
            // the shell relayed it around the record: as above, nobody sent it
            eprintln!("marspot-mail: relayed turn text {} dropped: {reason}", short(id));
            return;
        }
        if m.from_pane() && closed != Some(m.from.as_str()) {
            self.notice(cx, &m.from, format!("marspot: your message {} to {} failed: {reason}. It was not delivered; send it again if it is still needed", short(id), label(&self.names, &m.to)));
        }
        if closed != Some(m.to.as_str()) && !m.to.starts_with("external:") {
            let text = format!("marspot: a message {} from {} could not be delivered to this pane: {reason}", short(id), label(&self.names, &m.from));
            cx.out.effects.push(Effect::Show { pane: m.to.clone(), text: text.clone() });
            self.notice(cx, &m.to, text);
        }
    }

    /// Message `id` was turned away by the session it was handed to:
    /// for good, unlike a hand-over that failed and is tried again.
    pub(super) fn refused(&mut self, cx: &mut Cx<'_>, id: &str, reason: String) {
        let Some(m) = self.open.get(id).filter(|m| m.phase <= Phase::Handed) else { return };
        let reason = format!("{} turned it away: {reason}", label(&self.names, &m.to));
        self.fail(cx, id, reason, None);
    }

    pub(super) fn notice(&mut self, cx: &mut Cx<'_>, to: &str, text: String) {
        let id = (cx.new_id)();
        let ev = Ev::Accepted { kind: Kind::Notice, from: MARSPOT.to_string(), to: to.to_string(), in_reply_to: None, expect_reply: false, len: text.len() as u64, relay: false, shell_relay: false };
        self.accept(cx, &id, ev, text);
    }
}
