//! What a pane that sent messages is told of them without asking
//! anyone: where each still open one stands, and how the last ones
//! ended.  The message process answers `{"op":"asked","from":…}` from
//! its state; the hooks and the MCP server turn the answer into the
//! lines the asking agent reads after a send and in its session list.

use std::collections::HashMap;
use std::path::Path;

use crate::json::{Value, obj};

use super::event::{Ev, Event, Kind, Ms, clock_of, short};
use super::machine::{Mail, Msg, Phase};

/// Outcomes kept for `asked`: what one listing needs, not a history.
pub const MAX_ENDED: usize = 256;
/// Open messages one listing names at most.
pub const MAX_LISTED: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    pub id: String,
    pub from: String,
    pub to: String,
    pub at: Ms,
    pub text: String,
}

impl Mail {
    /// Remember how message `m` ended, when a pane sent it and wants to
    /// know: its question was read, lapsed unread, or failed.
    pub(super) fn note_end(&mut self, m: &Msg, e: &Event) {
        if !m.from_pane() || !matches!(m.kind, Kind::Question | Kind::Followup) {
            return;
        }
        let from = label(&self.names, &m.from);
        let text = match &e.ev {
            Ev::Failed { reason } => format!("failed: {reason}"),
            Ev::Read => format!("answered, delivered to {from} and read"),
            Ev::Lapsed if m.answer.is_none() => {
                let to = label(&self.names, &m.to);
                format!("handed to {to}; whether it was read is not known, and an answer comes back only if {to} sends one. If none does, read {to}'s pane or ask again")
            }
            Ev::Lapsed => format!("answered, delivered to {from}"),
            _ if m.owes_reply() => return,
            _ => format!("taken up by {}; no answer was asked for", label(&self.names, &m.to)),
        };
        if self.ended.len() == MAX_ENDED {
            self.ended.pop_front();
        }
        self.ended.push_back(Ended { id: m.id.clone(), from: m.from.clone(), to: m.to.clone(), at: e.at, text });
    }

    /// The messages pane `from` sent that are open, newest first, and
    /// those that ended lately.
    pub fn asked(&self, from: &str) -> Value {
        let mut open: Vec<&Msg> = self.open.values().filter(|m| m.from == from && matches!(m.kind, Kind::Question | Kind::Followup)).collect();
        open.sort_by_key(|m| std::cmp::Reverse(m.accepted_at));
        let row = |id: &str, to: &str, at: Ms, owes: bool, status: String| {
            obj([("id", id.into()), ("to", label(&self.names, to).into()), ("address", to.into()), ("at", at.into()), ("owes", owes.into()), ("status", status.into())])
        };
        let open: Vec<Value> = open
            .into_iter()
            .take(MAX_LISTED)
            .map(|m| row(&m.id, &m.to, m.accepted_at, m.owes_reply() && m.answer.is_none(), self.status(&m.id).unwrap_or_default()))
            .collect();
        let ended: Vec<Value> = self.ended.iter().rev().filter(|e| e.from == from).take(MAX_LISTED).map(|e| row(&e.id, &e.to, e.at, false, e.text.clone())).collect();
        obj([("open", Value::Arr(open)), ("ended", Value::Arr(ended))])
    }

    /// Where a message stands, in words for a person or the asker.
    pub fn status(&self, id: &str) -> Option<String> {
        let m = self.open.get(id)?;
        let (to, from) = (label(&self.names, &m.to), label(&self.names, &m.from));
        let busy = self.panes.get(&m.to).and_then(|p| p.busy_since).map(|t| format!(", {to} has been busy since {} UTC and it waits for that turn to end", clock_of(t)));
        let owes = match (&m.in_reply_to, m.kind == Kind::Question && !m.expect_reply) {
            (Some(r), true) => format!("; it owes no answer: it is the first message you sent {to} in the turn that read {to}'s message {}, so it is taken as your reply to it. If it asks something, send it again: the next message owes an answer", short(r)),
            (None, true) => "; no answer was asked for".to_string(),
            _ => String::new(),
        };
        Some(match m.phase {
            // not "queued" nor "handed": the recipient has not been given it
            Phase::Held => format!(
                "held for {to} until its session is next at work, {} UTC at the latest: no answer was asked for, so it starts no turn there",
                clock_of(m.held_until.unwrap_or(m.accepted_at))
            ),
            Phase::Accepted if m.failures > 0 => format!("queued: no session in {to} could take it yet ({} tries); it is handed over as soon as one can{owes}", m.failures),
            Phase::Accepted => format!("queued: waiting for a session in {to} to take it{owes}"),
            Phase::Handed => format!("queued, handed to {to} at {} UTC{}{owes}", clock_of(m.handed_at.unwrap_or(m.accepted_at)), busy.unwrap_or_default()),
            Phase::Started => format!("{to} has been working on it since {} UTC", clock_of(m.started_at.unwrap_or(m.accepted_at))),
            Phase::Answered => format!("answered; the answer is on its way to {from}"),
            Phase::HandedBack => format!("answered, delivered to {from}"),
            Phase::Read | Phase::Lapsed | Phase::Failed => return None,
        })
    }
}

/// How text names the pane at `addr`: by what it was last called, else
/// by the code in its address.
pub fn label(names: &HashMap<String, String>, addr: &str) -> String {
    if let Some(n) = names.get(addr) {
        return n.clone();
    }
    let code = addr.strip_suffix(".sock").and_then(|a| a.rsplit_once('-')).map(|(_, c)| c).filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()));
    match code {
        Some(c) => format!("pane #{c}"),
        None => addr.to_string(),
    }
}

/// The message process's answer about pane `address`'s messages, from
/// the record in `dir`; None when it cannot be asked.
pub fn ask(dir: &Path, address: &str) -> Option<Value> {
    super::report::ask(dir, &request(address, None)).ok().filter(|v| v.get("ok").and_then(Value::bool) == Some(true))
}

/// The request for [`ask`]; `sending`: the tool call whose send was
/// announced, so the answer says when.
pub fn request(address: &str, sending: Option<&str>) -> String {
    let mut req = obj([("op", "asked".into()), ("from", format!("uds:{address}").into())]);
    if let Some(s) = sending {
        req.set("sending", s.into());
    }
    req.to_json()
}

/// Where message `id` stands, from an answer of [`ask`].
pub fn status_of(answer: &Value, id: &str) -> Option<String> {
    row_of(answer, id).and_then(|r| r.str_at("status")).map(str::to_string)
}

/// Whether message `id` owes its sender an answer, from an answer of
/// [`ask`]; true when the answer does not say.
pub fn owes_of(answer: &Value, id: &str) -> bool {
    row_of(answer, id).and_then(|r| r.get("owes")).and_then(Value::bool) != Some(false)
}

fn row_of<'a>(answer: &'a Value, id: &str) -> Option<&'a Value> {
    ["open", "ended"].iter().flat_map(|k| answer.get(k).map_or(&[][..], Value::arr)).find(|r| r.str_at("id") == Some(id))
}

/// The newest message to the pane at `address` in an answer of
/// [`ask`] recorded at `since` or later: its id and where it stands.
pub fn newest_to(answer: &Value, address: &str, since: Ms) -> Option<(String, String)> {
    let to = format!("uds:{address}");
    let mut rows: Vec<&Value> = ["open", "ended"]
        .iter()
        .flat_map(|k| answer.get(k).map_or(&[][..], Value::arr))
        .filter(|r| r.str_at("address") == Some(to.as_str()) && r.get("at").and_then(Value::i64).is_some_and(|at| at >= since))
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.get("at").and_then(Value::i64).unwrap_or(0)));
    let r = rows.first()?;
    Some((r.str_at("id")?.to_string(), r.str_at("status")?.to_string()))
}

/// What a sender is told right after a send: the message's id, where it
/// stands, and, when it `owes` an answer, that the answer finds this
/// pane whatever session runs in it then.  `me`: this pane's full name.
pub fn sent_text(id: &str, status: Option<&str>, owes: bool, me: &str) -> String {
    let status = status.unwrap_or("sent, not yet in the record");
    if !owes {
        return format!("marspot message {}: {status}. Nothing comes back for it unless the recipient writes.", short(id));
    }
    format!("marspot message {}: {status}. Its answer comes back to this pane ({me}), also if this session restarts; nothing to poll.", short(id))
}

/// The lines for a session list: the questions not yet answered, and
/// how the last ones ended.  None when there is nothing to say.
pub fn pending_text(answer: &Value) -> Option<String> {
    let rows = |k: &str| answer.get(k).map_or(&[][..], Value::arr).to_vec();
    let (open, ended) = (rows("open"), rows("ended"));
    if open.is_empty() && ended.is_empty() {
        return None;
    }
    let mut out = String::new();
    let line = |r: &Value| format!("  {}  to {}  ·  {}\n", short(r.str_at("id").unwrap_or("?")), r.str_at("to").unwrap_or("?"), r.str_at("status").unwrap_or("?"));
    if !open.is_empty() {
        out.push_str(&format!("Messages this pane sent that are still open ({}):\n", open.len()));
        open.iter().for_each(|r| out.push_str(&line(r)));
    }
    if !ended.is_empty() {
        out.push_str(&format!("Messages this pane sent that ended lately ({}):\n", ended.len().min(8)));
        ended.iter().take(8).for_each(|r| out.push_str(&line(r)));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::step::{Input, Submit};

    const A: &str = "uds:/tmp/cc-socks/mp-abcdef-11.sock";
    const B: &str = "uds:/tmp/cc-socks/mp-abcdef-22.sock";

    fn submit(id: &str, from: &str, to: &str, expect: bool) -> Input {
        Input::Submit(Submit { id: id.into(), from: from.into(), to: to.into(), body: "b".into(), in_reply_to: None, expect_reply: expect, name: Some("asker#11".into()), refuse: None })
    }

    fn run(m: &mut Mail, input: Input, at: Ms) {
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            format!("gen-{n}")
        };
        m.step(input, at, &mut new_id);
    }

    /// The asker reads where each of its messages stands: queued
    /// behind a busy receiver, answered and delivered, failed; another
    /// pane's messages are not in its list.
    #[test]
    fn the_asker_reads_each_message_where_it_stands() {
        let mut m = Mail::default();
        let t0 = 1_800_000_000_000;
        run(&mut m, Input::TurnStarted { pane: B.into(), turn: "t0".into(), ids: vec![], opened: vec![] }, t0);
        run(&mut m, submit("q-1", A, B, true), t0 + 60_000);
        run(&mut m, Input::HandOk { id: "q-1".into(), session: "s".into() }, t0 + 61_000);
        let a = m.asked(A);
        let st = status_of(&a, "q-1").unwrap();
        assert!(st.starts_with("queued, handed to pane #22 at ") && st.contains("pane #22 has been busy since ") && st.ends_with("it waits for that turn to end"), "{st}");
        let to = "/tmp/cc-socks/mp-abcdef-22.sock";
        assert_eq!(newest_to(&a, to, t0 + 60_000).map(|(id, _)| id).as_deref(), Some("q-1"));
        assert_eq!(newest_to(&a, to, t0 + 60_001), None, "older than the announced send: not this one");

        run(&mut m, Input::TurnEnded { pane: B.into(), turn: "t0".into(), text: None, who: None }, t0 + 70_000);
        run(&mut m, Input::TurnStarted { pane: B.into(), turn: "t1".into(), ids: vec!["q-1".into()], opened: vec![] }, t0 + 71_000);
        run(&mut m, Input::TurnEnded { pane: B.into(), turn: "t1".into(), text: Some("yes".into()), who: None }, t0 + 80_000);
        let answer = m.open["q-1"].answer.clone().unwrap().0;
        run(&mut m, Input::HandOk { id: answer, session: "s2".into() }, t0 + 81_000);
        assert_eq!(status_of(&m.asked(A), "q-1").as_deref(), Some("answered, delivered to asker#11"));

        run(&mut m, submit("q-2", A, B, true), t0 + 90_000);
        run(&mut m, Input::PaneClosed { pane: B.into() }, t0 + 91_000);
        let a = m.asked(A);
        assert_eq!(status_of(&a, "q-2").as_deref(), Some("failed: pane #22 closed"));
        assert!(m.asked(B).get("open").unwrap().arr().is_empty() && m.asked(B).get("ended").unwrap().arr().is_empty());
        let text = pending_text(&a).unwrap();
        assert!(text.contains("still open (1):") && text.contains("ended lately (1):") && text.contains("failed: pane #22 closed"), "{text}");
    }

    /// A message its recipient's session turns away for good fails at
    /// once (no retry), and its sender reads why.
    #[test]
    fn a_message_turned_away_fails_with_the_reason() {
        let mut m = Mail::default();
        run(&mut m, submit("q-1", A, B, true), 1);
        run(&mut m, Input::Refused { id: "q-1".into(), reason: "class differs".into() }, 2);
        assert!(!m.open.contains_key("q-1"));
        assert_eq!(status_of(&m.asked(A), "q-1").as_deref(), Some("failed: pane #22 turned it away: class differs"));
        let told = m.open.values().find(|n| n.to == A && n.kind == Kind::Notice);
        assert!(told.is_some(), "the sender gets a notice");
    }

    /// A replay of the same events ends with the same outcomes.
    #[test]
    fn the_outcomes_are_what_the_events_say() {
        let mut m = Mail::default();
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            format!("gen-{n}")
        };
        let mut events = Vec::new();
        events.extend(m.step(submit("q-1", A, B, false), 1, &mut new_id).events);
        events.extend(m.step(Input::HandOk { id: "q-1".into(), session: "s".into() }, 2, &mut new_id).events);
        events.extend(m.step(Input::TurnStarted { pane: B.into(), turn: "t".into(), ids: vec!["q-1".into()], opened: vec![] }, 3, &mut new_id).events);
        let mut again = Mail::default();
        events.iter().for_each(|e| again.apply(e));
        assert_eq!(again.ended, m.ended);
        assert_eq!(m.ended[0].text, "taken up by pane #22; no answer was asked for");
    }
}
