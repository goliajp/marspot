//! A question that reached a Codex session without going through the
//! message record: written straight to the session's inbox by a sender
//! from before pane addresses, or by one that found no address.  The
//! record ignores its hand-over, so nothing there owes its asker an
//! answer; the shell keeps that much itself.  When the turn that took
//! the question up ends without sending anything to the asker's pane,
//! its last text goes to that pane's address, and the answering session
//! is told whether it got there.

use marspot_peer::envelope::{self, Header};
use marspot_peer::frame::{self, Priority, UserFrame};
use marspot_peer::json::{Value, obj};
use marspot_peer::mail::event::short;
use marspot_peer::mail::letter::{NO_REPLY, RELAY_PLUGIN};
use marspot_peer::panes::Pane;
use marspot_peer::rand::uuid_v4;
use marspot_term::{lx_info, lx_warn};

use super::turn_pages::PAGE_TURNS;
use super::{READ_AGAIN_MS, READ_TRIES};
use crate::plugins::peerbus::codex_turns::{client_ids, text_of};
use crate::plugins::peerbus::worker::{Binding, Worker};

const HELD_LET_GO: &str = "this pane had no address to send it from, and marspot stopped following this session before it had one";
const OWED_LET_GO: &str = "marspot stopped following this session before the turn that took the message up ended";

/// Questions waiting for their turn's end, per session.
const OWED_MAX: usize = 16;
/// Recipients a session's turns sent to, per session.
const SENT_MAX: usize = 32;
/// The newest turns an owed question is looked for in.
const OWED_TURNS_READ: i64 = 16;

/// One question the record does not have.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::plugins::peerbus) struct Owed {
    pub(in crate::plugins::peerbus) id: String,
    /// The asker's pane: its address and its full name.
    pub(in crate::plugins::peerbus) address: String,
    pub(in crate::plugins::peerbus) name: String,
    pub(in crate::plugins::peerbus) turn: Option<String>,
}

#[derive(Default)]
pub(in crate::plugins::peerbus) struct Fallback {
    owed: Vec<Owed>,
    /// `(turn, recipient)` of every `SendMessage` a turn completed.
    sent: Vec<(String, String)>,
    /// `(turn, text)`: the last text a running turn had said when it
    /// was read back; said before it was followed, it is heard nowhere.
    said: Vec<(String, String)>,
    /// Answers whose turn ended while the answering pane had no address
    /// to send them from, with the text to send once it has one.
    held: Vec<(Owed, String)>,
    /// Read-backs of the owed questions that failed in a row.
    pub(in crate::plugins::peerbus) read_fails: u8,
}

impl Fallback {
    /// Running turn `turn` was read back having said `text` last.
    fn read_said(&mut self, turn: &str, text: String) {
        self.said.retain(|(t, _)| t != turn);
        if self.said.len() == OWED_MAX {
            self.said.remove(0);
        }
        self.said.push((turn.to_string(), text));
    }

    pub(in crate::plugins::peerbus) fn owe(&mut self, o: Owed) {
        if self.owed.len() == OWED_MAX {
            self.owed.remove(0);
        }
        self.owed.push(o);
    }

    /// Keep `o`'s answer `text` until the pane has an address; the
    /// oldest one pushed out, if any.
    fn hold(&mut self, o: Owed, text: String) -> Option<Owed> {
        let out = (self.held.len() == OWED_MAX).then(|| self.held.remove(0).0);
        self.held.push((o, text));
        out
    }

    /// The answers held and the questions still owed, taken away: the
    /// shell carries neither past its binding to the session.
    fn let_go(&mut self) -> Vec<(Owed, &'static str)> {
        let held = std::mem::take(&mut self.held).into_iter().map(|(o, _)| (o, HELD_LET_GO));
        held.chain(std::mem::take(&mut self.owed).into_iter().map(|o| (o, OWED_LET_GO))).collect()
    }

    fn said_by(&self, turn: &str) -> Option<String> {
        self.said.iter().find(|(t, _)| t == turn).map(|(_, s)| s.clone())
    }

    /// The questions still owed, and the turns heard to take some of
    /// them up: those turns' ends were not heard.
    fn unanswered(&self) -> (Vec<String>, Vec<String>) {
        let mut turns: Vec<String> = self.owed.iter().filter_map(|o| o.turn.clone()).collect();
        turns.sort();
        turns.dedup();
        (self.owed.iter().map(|o| o.id.clone()).collect(), turns)
    }

    /// A turn took message `id` up.
    pub(in crate::plugins::peerbus) fn started(&mut self, id: &str, turn: &str) {
        if let Some(o) = self.owed.iter_mut().find(|o| o.id == id) {
            o.turn = Some(turn.to_string());
        }
    }

    /// An item of `turn` completed: a `SendMessage` the turn made.
    pub(in crate::plugins::peerbus) fn item(&mut self, turn: &str, item: &Value) {
        let ours = item.str_at("type") == Some("mcpToolCall") && item.str_at("server") == Some("marspot") && item.str_at("tool") == Some("SendMessage");
        // a refused call reached nobody, whoever it named
        if !ours || item.str_at("status") != Some("completed") || !self.owed.iter().any(|o| o.turn.as_deref() == Some(turn)) {
            return;
        }
        let Some(to) = item.get("arguments").and_then(|a| a.str_at("to")) else { return };
        // a turn read back again lists what was heard of it before
        if !self.sent.iter().any(|(t, s)| t == turn && s == to) {
            if self.sent.len() == SENT_MAX {
                self.sent.remove(0);
            }
            self.sent.push((turn.to_string(), to.to_string()));
        }
    }

    /// The turn ended: the questions it took up and answered nowhere.
    /// `reaches(to, address)`: whether recipient `to` is the pane at
    /// `address`.
    pub(in crate::plugins::peerbus) fn ended(&mut self, turn: &str, reaches: impl Fn(&str, &str) -> bool) -> Vec<Owed> {
        let (mine, rest): (Vec<Owed>, Vec<Owed>) = self.owed.drain(..).partition(|o| o.turn.as_deref() == Some(turn));
        self.owed = rest;
        self.said.retain(|(t, _)| t != turn);
        let sent: Vec<String> = self.sent.iter().filter(|(t, _)| t == turn).map(|(_, to)| to.clone()).collect();
        self.sent.retain(|(t, _)| t != turn);
        mine.into_iter().filter(|o| !sent.iter().any(|to| reaches(to, &o.address))).collect()
    }
}

/// The pane `f` was sent from, when it came from a session's own inbox
/// in a pane that has an address: the frames that went around the
/// record.  Not a relayed answer, nor marspot's notice, nor an outside
/// sender's.
pub(in crate::plugins::peerbus) fn asker_pane(f: &UserFrame) -> Option<Pane> {
    let env = envelope::parse(&f.content)?;
    let from = env.from.as_deref()?.strip_prefix("uds:")?;
    if marspot_peer::panes::is_address(from) || env.from_plugin.as_deref() == Some(RELAY_PLUGIN) || env.from_name.as_deref().is_some_and(marspot_peer::external::starts_external) {
        return None;
    }
    let entries = marspot_peer::peers::live_entries();
    marspot_peer::panes::live(&entries).into_iter().find(|p| p.has_inbox() && p.socket == from && p.address.is_some())
}

/// Whether `to`, as a turn's `SendMessage` named it, reaches the pane
/// at `address` now.
fn reaches(to: &str, address: &str) -> bool {
    let entries = marspot_peer::peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    marspot_peer::peers::resolve(&entries, &panes, to).is_ok_and(|r| r.socket == address)
}

/// The answer for `o`: from the answering pane, asking for no answer.
fn answer_line(from: &str, name: &str, class: envelope::Mode, o: &Owed, text: &str) -> String {
    let body = format!(
        "{NO_REPLY}\n(Relayed by marspot: the last text of {name}'s turn that took up your message {}; it sent no answer itself.)\n\n{text}",
        short(&o.id)
    );
    let h = Header { from: from.to_string(), from_name: Some(marspot_peer::external::session_name(name)), from_mode: Some(class) };
    frame::user_line(&envelope::encode_from_plugin(&h, Some(RELAY_PLUGIN), &body), from, Priority::Next, &uuid_v4())
}

pub(in crate::plugins::peerbus) fn delivered_text(asker: &str, id: &str, queued: bool) -> String {
    let when = if queued { " (its marspot is restarting; it is handed over once it is back)" } else { "" };
    format!("marspot: your turn's answer to {asker} (message {}) was sent to {asker}{when}. No reply needed", short(id))
}

pub(in crate::plugins::peerbus) fn undelivered_text(asker: &str, id: &str, why: &str) -> String {
    format!(
        "marspot: your turn's answer to {asker} (message {}) was not delivered: {why}. {asker} did not get it. If it is still needed, send it to {asker} yourself with SendMessage, or tell the user",
        short(id)
    )
}

impl Worker {
    /// Message `id` from `f` was handed to pane `sid`'s session, and the
    /// record does not have it.
    pub(in crate::plugins::peerbus) fn owe_outside_record(&mut self, sid: u64, f: &UserFrame, id: &str, turn: Option<String>) {
        let Some(p) = asker_pane(f) else { return };
        let (Some(address), Some(b)) = (p.address.clone(), self.bindings.get_mut(&sid)) else { return };
        lx_info!("peerbus.fallback.owed", "a question the record does not have; the shell carries its answer", sid = sid);
        b.turns.fallback.owe(Owed { id: id.to_string(), address, name: p.target().full_name(), turn });
    }

    /// Pane `sid`'s thread is followed again: the questions still owed
    /// outside the record are looked up in its turns.  The first turn of
    /// a session runs before its thread can be followed, so its end is
    /// never heard; nor is the end of one heard to start before the
    /// thread stopped being followed.  Read back ended, it answers now.
    /// One still running is heard to end, and what it sent and said
    /// before it was followed counts then.
    /// Only the newest turns are looked in: a question none of them took
    /// up is waiting in the queue, whose turn is heard, or was lost.  A
    /// read that failed is made again from `now` on, `READ_TRIES` in a
    /// row at most; the time is returned.
    pub(in crate::plugins::peerbus) fn read_back_owed(&mut self, sid: u64, now: i64) -> Option<i64> {
        self.relay_held(sid);
        let b = self.bindings.get(&sid)?;
        let (ids, owed_turns) = b.turns.fallback.unanswered();
        if ids.is_empty() {
            return None;
        }
        let (home, thread) = (b.home.clone(), b.thread.clone());
        let wanted: Vec<Value> = ids.iter().map(|i| obj([("id", i.as_str().into())])).collect();
        let pages = (OWED_TURNS_READ as usize).div_ceil(PAGE_TURNS as usize);
        let read = self.turns_with_mail(sid, &home, &thread, &wanted, &owed_turns, pages);
        let f = &mut self.bindings.get_mut(&sid)?.turns.fallback;
        let turns = match read {
            Ok(t) => {
                f.read_fails = 0;
                t
            }
            Err(e) => {
                f.read_fails = f.read_fails.saturating_add(1);
                lx_warn!("peerbus.fallback.read_back_failed", &e.to_string(), sid = sid, tries = f.read_fails);
                if f.read_fails < READ_TRIES {
                    return Some(now + READ_AGAIN_MS);
                }
                lx_warn!("peerbus.fallback.read_back_given_up", "left owed until the thread is followed anew", sid = sid, tries = f.read_fails);
                return None;
            }
        };
        for t in &turns {
            let Some(turn) = t.str_at("id") else { continue };
            let b = self.bindings.get_mut(&sid)?;
            let f = &mut b.turns.fallback;
            client_ids(t).iter().for_each(|c| f.started(c, turn));
            t.get("items").map_or(&[][..], Value::arr).iter().for_each(|i| f.item(turn, i));
            if matches!(t.str_at("status"), Some("inProgress") | None) {
                if let Some(text) = text_of(t) {
                    f.read_said(turn, text);
                }
                continue;
            }
            lx_info!("peerbus.fallback.read_back", "a turn that ended unheard took up a question the record does not have", sid = sid);
            self.fallback_turn_ended(sid, turn, text_of(t).as_deref());
        }
        None
    }

    /// Turn `turn` of pane `sid` ended with `text`, heard live: the
    /// answers it owes outside the record.  Its session is told of each,
    /// also of one it had no text for.
    pub(in crate::plugins::peerbus) fn fallback_turn_ended(&mut self, sid: u64, turn: &str, text: Option<&str>) {
        let Some(b) = self.bindings.get_mut(&sid) else { return };
        let f = &mut b.turns.fallback;
        let read = f.said_by(turn);
        let owed = f.ended(turn, reaches);
        // said live is said after what was read back
        let text = text.map(str::to_string).or(read).filter(|t| !t.trim().is_empty());
        for o in owed {
            match &text {
                None => {
                    lx_warn!("peerbus.fallback.no_text", "the turn ended with no text to relay", sid = sid);
                    let told = undelivered_text(&o.name, &o.id, "the turn ended with no text to relay");
                    self.tell(sid, told);
                }
                Some(text) => self.relay(sid, o, text.clone()),
            }
        }
    }

    /// The answers held while pane `sid` had no address, sent if it has
    /// one now.
    fn relay_held(&mut self, sid: u64) {
        let Some(b) = self.bindings.get_mut(&sid) else { return };
        for (o, text) in std::mem::take(&mut b.turns.fallback.held) {
            self.relay(sid, o, text);
        }
    }

    /// `o`'s answer `text` goes to the asker's pane from pane `sid`, and
    /// the session is told whether it got there.  A pane with no address
    /// yet keeps it until the thread is read back with one.
    fn relay(&mut self, sid: u64, o: Owed, text: String) {
        let me = self.pane_table.iter().find(|p| p.sid == Some(sid));
        let from = me.and_then(|p| Some((format!("uds:{}", p.address.as_ref()?), p.target().full_name())));
        let Some(b) = self.bindings.get_mut(&sid) else { return };
        let class = b.class;
        let Some((from, name)) = from else {
            lx_info!("peerbus.fallback.held", "the answering pane has no address yet; the answer waits for one", sid = sid);
            let now = marspot_peer::mail::daemon::now_ms();
            b.recheck_at = Some(b.recheck_at.map_or(now + READ_AGAIN_MS, |t| t.min(now + READ_AGAIN_MS)));
            if let Some(out) = b.turns.fallback.hold(o, text) {
                lx_warn!("peerbus.fallback.held_dropped", "too many answers wait for an address", sid = sid);
                self.tell(sid, undelivered_text(&out.name, &out.id, "this pane had no address to send it from for too long"));
            }
            return;
        };
        let told = match marspot_peer::peers::put(&o.address, &answer_line(&from, &name, class, &o, &text)) {
            Ok(queued) => {
                lx_info!("peerbus.fallback.relayed", "the turn's answer went to the asker's pane", sid = sid, queued = queued);
                delivered_text(&o.name, &o.id, queued)
            }
            Err(e) => {
                lx_warn!("peerbus.fallback.undelivered", &e, sid = sid);
                undelivered_text(&o.name, &o.id, &e)
            }
        };
        self.tell(sid, told);
    }

    /// Pane `sid`'s binding `b` is gone, and what the shell carried for
    /// its session with it: the session is told of each answer held and
    /// each question still owed, to send them itself.
    pub(in crate::plugins::peerbus) fn let_go_of_owed(&mut self, sid: u64, b: &mut Binding) {
        for (o, why) in b.turns.fallback.let_go() {
            if self.moving(sid) {
                lx_warn!("peerbus.fallback.untold", "the session is moving to another account", sid = sid);
                continue;
            }
            let told = undelivered_text(&o.name, &o.id, why);
            if let (Err(e), via) = self.hand_over(&b.home, &b.thread, told, None, uuid_v4()) {
                lx_warn!("peerbus.fallback.untold", &e.to_string(), sid = sid, via = via);
            }
        }
    }

    fn tell(&mut self, sid: u64, told: String) {
        let Some(b) = self.bindings.get(&sid) else { return };
        let (home, thread) = (b.home.clone(), b.thread.clone());
        if let (Err(e), via) = self.hand_over(&home, &thread, told, None, uuid_v4()) {
            lx_warn!("peerbus.fallback.untold", &e.to_string(), sid = sid, via = via);
        }
    }
}

#[cfg(test)]
#[path = "codex_fallback_tests.rs"]
mod world_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_peer::json::parse;

    fn owed(id: &str, turn: Option<&str>) -> Owed {
        Owed { id: id.into(), address: "/a/mp-abcdef-11.sock".into(), name: "asker#11".into(), turn: turn.map(str::to_string) }
    }

    fn call(to: &str, status: &str) -> Value {
        parse(&format!(r#"{{"type":"mcpToolCall","server":"marspot","tool":"SendMessage","status":"{status}","arguments":{{"to":"{to}"}}}}"#)).unwrap()
    }

    #[test]
    fn a_turn_owes_what_it_took_up_unless_it_answered_the_pane() {
        let mut f = Fallback::default();
        f.owe(owed("q-1", None));
        f.owe(owed("q-2", None));
        f.started("q-1", "t1");
        let at = |to: &str, a: &str| to == "asker" && a == "/a/mp-abcdef-11.sock";
        assert!(f.ended("t0", at).is_empty(), "another turn");
        f.item("t1", &call("asker", "failed"));
        assert_eq!(f.ended("t1", at), vec![owed("q-1", Some("t1"))], "a refused call answered nobody");
        f.started("q-2", "t2");
        f.item("t2", &call("asker", "completed"));
        assert!(f.ended("t2", at).is_empty(), "the turn answered itself");
        f.owe(owed("q-3", Some("t3")));
        f.item("t3", &call("someone", "completed"));
        assert_eq!(f.ended("t3", at).len(), 1);
        for i in 0..40 {
            f.owe(owed(&format!("x{i}"), Some("t")));
            f.item("t", &call(&format!("x{i}"), "completed"));
            f.item("t", &call(&format!("x{i}"), "completed"));
        }
        assert_eq!((f.owed.len(), f.sent.len()), (OWED_MAX, SENT_MAX));
        assert_eq!(f.sent.iter().filter(|(_, to)| to == "x39").count(), 1, "a call read back again counts once");
    }

    #[test]
    fn answers_held_for_an_address_are_capped_oldest_out() {
        let mut f = Fallback::default();
        let out: Vec<Option<Owed>> = (0..=OWED_MAX).map(|i| f.hold(owed(&format!("h{i}"), None), "x".into())).collect();
        assert!(out[..OWED_MAX].iter().all(Option::is_none));
        assert_eq!(out[OWED_MAX].as_ref().map(|o| o.id.as_str()), Some("h0"));
        assert_eq!(f.held.len(), OWED_MAX);
    }

    #[test]
    fn the_answer_asks_for_none_and_is_marked_relayed() {
        let line = answer_line("uds:/a/mp-abcdef-22.sock", "worker#22", envelope::Mode::Bypass, &owed("q-123456789", None), "done");
        let Ok(frame::Inbound::User(f)) = frame::parse_line(line.trim_end()) else { panic!("{line}") };
        let p = envelope::parse(&f.content).unwrap();
        assert_eq!(p.from_plugin.as_deref(), Some(RELAY_PLUGIN));
        assert_eq!(marspot_peer::mail::letter::marks(&p.body), (None, false));
        assert!(p.body.contains("q-123456") && p.body.ends_with("done"), "{}", p.body);
        assert!(asker_pane(&f).is_none(), "a relayed answer owes nothing");
    }
}
