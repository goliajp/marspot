//! Messages whose senders asked for no answer do not start a turn of
//! an idle session: they are held until something else gets the pane's
//! session to work (a turn starts, another message for the pane goes
//! out), or until the first of them has waited [`HOLD_LIMIT`], and are
//! then handed over in the order they were accepted.  The state is in
//! the record (`Ev::Held`), so a restart of the shell or of the message
//! process keeps them held and their limit with them.

use crate::envelope;
use crate::frame::{self, Inbound};

use super::event::{Ev, Kind};
use super::machine::{HOLD_LIMIT, MARSPOT, Mail, Phase};
use super::step::{Cx, Submit};

/// Messages held for one pane at most; one more lets them all go.
pub const MAX_HELD: usize = 32;

/// Whether the frame `line` is a turn's text marspot relays as an answer.
pub(super) fn relayed(line: &str) -> bool {
    let Ok(Inbound::User(f)) = frame::parse_line(line.trim_end()) else { return false };
    envelope::parse(&f.content).and_then(|e| e.from_plugin).as_deref() == Some(super::letter::RELAY_PLUGIN)
}

/// What a released message's hand-over says before its text.
pub const HELD_NOTE: &str = "held by marspot until this session was at work, because its sender asked for no answer: do not answer or acknowledge it; write to its sender only if it makes you need something from them";

impl Mail {
    /// Whether `s`, of kind `kind`, waits for a turn of its pane: its
    /// sender wrote that it asks for no answer, and it is no answer
    /// (its asker waits for it; a turn's text relayed for a question
    /// sent around the record is one, though the record knows no
    /// question) and none of marspot's own notices (a helper stopped,
    /// an account ran out: needed now).
    pub(super) fn holds(s: &Submit, kind: Kind) -> bool {
        !s.expect_reply && matches!(kind, Kind::Question | Kind::Followup) && s.from != MARSPOT && !super::letter::from_marspot(&s.from) && !relayed(&s.body)
    }

    /// Hold the message `id` just accepted; a pane already at work, or
    /// one with [`MAX_HELD`] held, gets it at once.
    pub(super) fn hold(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.emit(cx, id, Ev::Held { until: cx.now + HOLD_LIMIT });
        let to = self.open[id].to.clone();
        let at_work = self.panes.get(&to).is_some_and(|p| p.turn.is_some());
        if at_work || self.held_for(&to).len() >= MAX_HELD {
            self.let_go(cx, &to);
        }
    }

    /// The messages held for `pane`, in the order they were accepted.
    pub(super) fn held_for(&self, pane: &str) -> Vec<String> {
        let mut held: Vec<_> = self.open.values().filter(|m| m.phase == Phase::Held && m.to == pane).map(|m| (m.accepted_at, m.id.clone())).collect();
        held.sort();
        held.into_iter().map(|(_, id)| id).collect()
    }

    /// Hand over everything held for `pane`.
    pub(super) fn let_go(&mut self, cx: &mut Cx<'_>, pane: &str) {
        for id in self.held_for(pane) {
            self.attempt(cx, &id);
        }
    }

    /// Accept marspot's notice `text` for `to`, held like a message that
    /// asks for no answer: it only tells, and must not start a turn.
    pub(super) fn notice_held(&mut self, cx: &mut Cx<'_>, to: &str, text: String) {
        let id = (cx.new_id)();
        let ev = Ev::Accepted { kind: Kind::Notice, from: MARSPOT.to_string(), to: to.to_string(), in_reply_to: None, expect_reply: false, len: text.len() as u64, relay: false, shell_relay: false };
        cx.out.bodies.push((id.clone(), text));
        self.emit(cx, &id, ev);
        self.hold(cx, &id);
    }
}
