//! What the message process writes for what it is told: the decisions,
//! as a pure function of the open messages and one observation.

use super::event::{Ev, Event, How, Kind, Ms, clock_of, short};
use super::letter::Who;
use super::hold::HELD_NOTE;
use super::machine::{MAX_OPEN, MAX_OPEN_PER_PANE, Mail, Phase, label};

/// Something observed, or asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Submit(Submit),
    /// The recipient's session took the message.
    HandOk { id: String, session: String },
    HandFailed { id: String, reason: String },
    /// Whether the pane's session has the message, asked after a
    /// restart cut an attempt short or a session went mid-turn.
    Lookup { id: String, found: bool, session: Option<String> },
    /// `opened`: those of `ids` that started the turn.
    TurnStarted { pane: String, turn: String, ids: Vec<String>, opened: Vec<String> },
    /// `text`: the turn's last text answer, if it gave one; `who`: the
    /// pane and class an answer relayed for it goes out as.
    TurnEnded { pane: String, turn: String, text: Option<String>, who: Option<Who> },
    /// A turn read back after the reporter was away: the ids it took
    /// up, and its last text once it has ended.
    ThreadRead { pane: String, turn: String, ids: Vec<String>, opened: Vec<String>, ended: bool, text: Option<String>, who: Option<Who> },
    SessionChanged { pane: String, session: String },
    PaneClosed { pane: String },
    /// The shell closed the session in `pane` for good (a helper it
    /// stopped): what it never started on fails within seconds
    /// (`ENDED_GRACE`), without waiting for the pane to be missed for
    /// long enough to count as closed.
    PaneEnded { pane: String },
    Busy { pane: String, since: Option<Ms> },
    /// Send idle notice `line` for subscription `sub` to subscriber `to`.
    IdleNotice { sub: String, to: String, line: String },
    /// What became of it: `reason` when it did not get there.
    Notified { sub: String, to: String, reason: Option<String> },
    /// The recipient's session turned message `id` away for good (its
    /// class, its rate): it fails, and its sender is told why.
    Refused { id: String, reason: String },
    /// What the pane table calls each pane address (`base#code`), for
    /// text only.
    Names(Vec<(String, String)>),
    /// The panes whose hooks say nothing of their turns, all of them;
    /// what is handed to them from now on ends there (`step_end`).
    Silent(Vec<String>),
    /// Something changed that may let a waiting hand-over through: the
    /// pane table, the shell coming back, a session registering.
    Kick,
    /// The state was just replayed after a start.
    Recover,
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submit {
    pub id: String,
    pub from: String,
    pub to: String,
    pub body: String,
    pub in_reply_to: Option<String>,
    pub expect_reply: bool,
    /// What the sender's pane is called, for text.
    pub name: Option<String>,
    /// Why the checks before this one refused it (rate, store).
    pub refuse: Option<String>,
}

/// What a step asks the process to do besides writing its events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Hand message `id` to the current session of `pane`, with `note`
    /// said before its text.
    Deliver { id: String, pane: String, note: Option<String> },
    Lookup { id: String, pane: String, session: Option<String> },
    /// Idle notice `line` for subscription `sub`, to subscriber `to`.
    Notify { sub: String, to: String, line: String },
    /// A line to show on `pane` for the person.
    Show { pane: String, text: String },
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Out {
    /// Texts to write once under their ids before the events.
    pub bodies: Vec<(String, String)>,
    pub events: Vec<Event>,
    pub effects: Vec<Effect>,
    /// For a submit: the message's id, or why it was refused.
    pub answer: Option<Result<String, String>>,
}

pub type NewId<'a> = &'a mut dyn FnMut() -> String;

/// One step: its time, a source of new ids and what it has written.
pub(super) struct Cx<'a> {
    pub now: Ms,
    pub new_id: NewId<'a>,
    pub out: Out,
}

impl Mail {
    /// The events to write for `input` at `now`; each is applied as it
    /// is written, so the state afterwards is the replay of them.
    pub fn step(&mut self, input: Input, now: Ms, new_id: NewId<'_>) -> Out {
        let mut cx = Cx { now, new_id, out: Out::default() };
        match input {
            Input::Submit(s) => self.submit(&mut cx, s),
            Input::HandOk { id, session } => self.hand_ok(&mut cx, &id, session),
            Input::HandFailed { id, reason } => {
                if self.open.get(&id).is_some_and(|m| m.attempt_open) {
                    self.emit(&mut cx, &id, Ev::AttemptFailed { reason });
                }
            }
            Input::Lookup { id, found, session } => self.looked_up(&mut cx, &id, found, session),
            Input::TurnStarted { pane, turn, ids, opened } => {
                let p = self.panes.entry(pane.clone()).or_default();
                // busy from the first word of a turn until its end
                if p.turn.as_deref() != Some(turn.as_str()) && p.busy_since.is_none() {
                    p.busy_since = Some(now);
                }
                p.turn = Some(turn.clone());
                self.started(&mut cx, &pane, &turn, &ids, &opened);
                // what was held for the pane goes into the turn under way
                self.let_go(&mut cx, &pane);
            }
            Input::TurnEnded { pane, turn, text, who } => self.turn_ended(&mut cx, &pane, &turn, text, who),
            Input::ThreadRead { pane, turn, ids, opened, ended, text, who } => {
                self.started(&mut cx, &pane, &turn, &ids, &opened);
                if ended {
                    self.turn_ended(&mut cx, &pane, &turn, text, who);
                }
            }
            Input::SessionChanged { pane, session } => self.session_changed(&mut cx, &pane, &session),
            Input::PaneClosed { pane } => self.pane_closed(&mut cx, &pane),
            Input::PaneEnded { pane } => self.pane_ended(&mut cx, &pane),
            Input::Busy { pane, since } => self.panes.entry(pane).or_default().busy_since = since,
            Input::Names(names) => self.names.extend(names),
            Input::Silent(panes) => self.silent = panes.into_iter().collect(),
            Input::IdleNotice { sub, to, line } => cx.out.effects.push(Effect::Notify { sub, to, line }),
            Input::Notified { sub, to, reason } => self.emit(&mut cx, &sub, Ev::Notified { to, reason }),
            Input::Refused { id, reason } => self.refused(&mut cx, &id, reason),
            Input::Kick => {
                for id in self.ids(|m| m.phase == Phase::Accepted && !m.attempt_open) {
                    self.attempt(&mut cx, &id);
                }
            }
            Input::Recover => {
                for id in self.ids(|m| m.attempt_open) {
                    let m = &self.open[&id];
                    cx.out.effects.push(Effect::Lookup { id: id.clone(), pane: m.to.clone(), session: None });
                }
            }
            Input::Tick => self.tick(&mut cx),
        }
        cx.out
    }

    pub(super) fn ids(&self, f: impl Fn(&super::machine::Msg) -> bool) -> Vec<String> {
        self.open.values().filter(|m| f(m)).map(|m| m.id.clone()).collect()
    }

    pub(super) fn emit(&mut self, cx: &mut Cx<'_>, id: &str, ev: Ev) {
        let e = Event::new(cx.now, id, ev);
        self.apply(&e);
        cx.out.events.push(e);
    }

    pub(super) fn attempt(&mut self, cx: &mut Cx<'_>, id: &str) {
        if self.open[id].phase != Phase::Held {
            // what was held for the pane goes before anything sent later
            let to = self.open[id].to.clone();
            self.let_go(cx, &to);
        }
        self.emit(cx, id, Ev::Attempt);
        let m = &self.open[id];
        let note = match (&m.note, m.kind, &m.in_reply_to) {
            (Some(n), ..) => Some(n.clone()),
            (None, Kind::Followup, Some(q)) => Some(format!("a follow-up to {}, which already has its answer", short(q))),
            _ => None,
        };
        let note = match note {
            Some(n) if m.held_until.is_some() => Some(format!("{n}; {HELD_NOTE}")),
            None if m.held_until.is_some() => Some(HELD_NOTE.to_string()),
            n => n,
        };
        let note = self.ask_for_a_message(m, note);
        cx.out.effects.push(Effect::Deliver { id: id.to_string(), pane: m.to.clone(), note });
    }

    /// Accept a message with its text, then try to hand it over.
    pub(super) fn accept(&mut self, cx: &mut Cx<'_>, id: &str, ev: Ev, body: String) {
        cx.out.bodies.push((id.to_string(), body));
        self.emit(cx, id, ev);
        if self.open.contains_key(id) {
            self.attempt(cx, id);
        }
    }

    fn submit(&mut self, cx: &mut Cx<'_>, mut s: Submit) {
        let refused = if let Some(r) = s.refuse.take() {
            Some(r)
        } else if self.open.contains_key(&s.id) {
            cx.out.answer = Some(Ok(s.id));
            return;
        } else if self.open.len() >= MAX_OPEN {
            Some(format!("too many open messages ({MAX_OPEN})"))
        } else if self.open_to(&s.to) >= MAX_OPEN_PER_PANE {
            Some(format!("{} has {MAX_OPEN_PER_PANE} messages not yet dealt with", s.to))
        } else {
            None
        };
        if let Some(r) = refused {
            cx.out.answer = Some(Err(r));
            return;
        }
        if let Some(n) = s.name.take() {
            self.names.insert(s.from.clone(), n);
        }
        let c = self.classify(&s);
        let held = Mail::holds(&s, c.kind);
        let len = s.body.len() as u64;
        let shell_relay = super::hold::relayed(&s.body);
        let ev = Ev::Accepted { kind: c.kind, from: s.from, to: s.to, in_reply_to: c.in_reply_to, expect_reply: c.expect_reply, len, relay: false, shell_relay };
        cx.out.bodies.push((s.id.clone(), s.body));
        self.emit(cx, &s.id, ev);
        for q in c.answers {
            self.emit(cx, &q, Ev::Answered { answer: s.id.clone(), how: How::Explicit, tell: false });
        }
        if held {
            self.hold(cx, &s.id);
        } else {
            self.attempt(cx, &s.id);
        }
        cx.out.answer = Some(Ok(s.id));
    }

    pub(super) fn hand_ok(&mut self, cx: &mut Cx<'_>, id: &str, session: String) {
        if !self.open.get(id).is_some_and(|m| m.phase == Phase::Accepted) {
            return;
        }
        self.emit(cx, id, Ev::Handed { session });
        let back: Vec<_> = self.answered_by(id).into_iter().filter_map(|q| self.open.get(&q).filter(|q| q.phase == Phase::Answered).cloned()).collect();
        for q in &back {
            self.emit(cx, &q.id, Ev::HandedBack);
        }
        // one word to the recipient for the one relayed answer, however many it answered
        if let Some(q) = back.iter().find(|q| q.tell && matches!(q.answer, Some((_, How::Relay | How::Notice)))) {
            let ids = back.iter().map(|q| short(&q.id)).collect::<Vec<_>>().join(", ");
            let text = format!("marspot: your turn's answer to message {ids} was delivered to {}. No reply needed", label(&self.names, &q.from));
            self.notice_held(cx, &q.to, text);
        }
        self.unheard(cx, id);
    }

    fn started(&mut self, cx: &mut Cx<'_>, pane: &str, turn: &str, ids: &[String], opened: &[String]) {
        for id in ids {
            if !self.open.get(id).is_some_and(|m| m.to == pane && m.phase <= Phase::Handed) {
                continue;
            }
            self.emit(cx, id, Ev::Started { turn: turn.to_string(), opened: Some(opened.contains(id)) });
            for q in self.answered_by(id) {
                if self.open.get(&q).is_some_and(|q| q.phase >= Phase::Answered) {
                    self.emit(cx, &q, Ev::Read);
                }
            }
        }
    }

    fn turn_ended(&mut self, cx: &mut Cx<'_>, pane: &str, turn: &str, text: Option<String>, who: Option<Who>) {
        if let Some(p) = self.panes.get_mut(pane)
            && p.turn.as_deref() == Some(turn)
        {
            p.turn = None;
            p.busy_since = None;
        }
        if let Some(w) = &who {
            self.names.insert(pane.to_string(), w.name.clone());
        }
        let text = text.filter(|t| !t.trim().is_empty());
        self.relay_turn(cx, pane, turn, text.as_deref(), who.as_ref());
    }

    fn session_changed(&mut self, cx: &mut Cx<'_>, pane: &str, session: &str) {
        // a session that stopped without ending its turn leaves nothing busy behind
        if let Some(p) = self.panes.get_mut(pane) {
            p.turn = None;
            p.busy_since = None;
        }
        for id in self.ids(|m| m.to == pane) {
            let m = &self.open[&id];
            match m.phase {
                Phase::Handed if m.session.as_deref() != Some(session) => {
                    let reason = format!("the session before this one in your pane was handed this message at {} UTC and stopped before reading it", clock_of(m.handed_at.unwrap_or(m.accepted_at)));
                    self.emit(cx, &id, Ev::Rehand { reason });
                    self.attempt(cx, &id);
                }
                Phase::Started if m.owes_reply() && m.answer.is_none() => {
                    cx.out.effects.push(Effect::Lookup { id: id.clone(), pane: pane.to_string(), session: Some(session.to_string()) });
                }
                Phase::Accepted if !m.attempt_open => self.attempt(cx, &id),
                _ => {}
            }
        }
    }
}
