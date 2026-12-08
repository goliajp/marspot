//! What one Codex thread's turns said, kept only until each ends: the
//! last text of a turn is what goes back to an asker whose question the
//! turn took up and did not answer (the message process decides that).

use std::collections::{HashMap, VecDeque};

use marspot_peer::json::Value;
use marspot_peer::{envelope, notice};

/// Turns followed at once; one thread runs one turn at a time, so more
/// are only turns whose end was never seen.
const TURNS_MAX: usize = 8;

#[derive(Default)]
pub(super) struct CodexTurns {
    /// The last text of each turn, and whether it was its final answer.
    texts: HashMap<String, (String, bool)>,
    /// How the thread's turns ended, for the thread view.
    pub(super) ends: super::refusal::TurnEnds,
    /// The last turns a user message was seen in, oldest first, and
    /// whether the person typed one of them there.
    prompted: VecDeque<(String, bool)>,
    /// A turn already running when this started listening, whose
    /// listing had no user message: what started it is not known here.
    opened_unseen: Option<String>,
    /// The ids of the messages marspot handed the thread lately.
    pub(super) handed: super::seen::Seen,
    /// The turns that ended unheard, or whose start was, were read
    /// (`codex_unheard`).
    pub(super) ends_read: bool,
    /// After a read of them failed: when to read them again, and how
    /// many reads failed in a row.
    pub(super) ends_again_at: Option<i64>,
    pub(super) ends_fails: u8,
    /// The last turn that had an item other than a user message: a
    /// queued message that comes after one was steered into a turn
    /// already working, and did not start it.
    worked: Option<String>,
    /// The questions its turns owe outside the record.
    pub(super) fallback: super::codex_mail::codex_fallback::Fallback,
}

impl CodexTurns {
    /// `item` is a user message marspot queued or steered.  Having a
    /// `clientId` says nothing: codex gives what is typed into its TUI
    /// one too.  A steered message has none, and the ids are this
    /// shell's only: those are told by the envelope they came in, or as
    /// a notice by how it begins.
    fn ours(&self, item: &Value) -> bool {
        let text = |c: &Value| c.str_at("text").is_some_and(|t| envelope::starts(t) || notice::starts(t));
        item.str_at("clientId").is_some_and(|c| self.handed.has(c)) || item.get("content").map_or(&[][..], Value::arr).iter().any(text)
    }

    /// `turn` took up `item`.
    pub(super) fn prompt(&mut self, turn: &str, item: &Value) {
        if item.str_at("type") != Some("userMessage") {
            return;
        }
        let ours = self.ours(item);
        match self.prompted.iter_mut().find(|(t, _)| t == turn) {
            Some((_, typed)) => *typed |= !ours,
            None => {
                if self.prompted.len() == TURNS_MAX {
                    self.prompted.pop_front();
                }
                self.prompted.push_back((turn.to_string(), !ours));
            }
        }
    }

    /// Whether `turn` was the person's: they were seen to type into it.
    /// One no message started, such as codex going on with a goal, is
    /// nobody's.
    pub(super) fn own(&self, turn: &str) -> bool {
        self.prompted.iter().any(|(t, typed)| t == turn && *typed)
    }

    /// `turn` ended, heard live: whether it was the person's.  With no
    /// user message seen in it, it had none or took it up before this
    /// was listening; the thread is read again, which knows.  So too
    /// when only marspot's messages were seen in a turn whose start
    /// came before this was listening.
    pub(super) fn heard_end(&mut self, turn: &str) -> bool {
        let unseen = self.opened_unseen.take_if(|t| t == turn).is_some();
        if !self.prompted.iter().any(|(t, _)| t == turn) || (unseen && !self.own(turn)) {
            self.ends_read = false;
        }
        self.own(turn)
    }

    /// The thread's `turns`, newest first, as `thread/turns/list` gives
    /// them: those that ended unheard, each dated by the daemon.
    pub(super) fn listed(&mut self, turns: &[Value]) {
        for t in turns.iter().rev() {
            let Some(id) = t.str_at("id") else { continue };
            let items = t.get("items").map_or(&[][..], Value::arr);
            if let Some(at) = t.get("completedAt").and_then(Value::i64) {
                let typed = self.own(id) || items.iter().any(|i| i.str_at("type") == Some("userMessage") && !self.ours(i));
                self.ends.listed(t, at, typed);
            } else {
                // a running turn's end will be heard, what it took up
                // before is only read here
                items.iter().for_each(|i| self.prompt(id, i));
                if !items.iter().any(|i| i.str_at("type") == Some("userMessage")) {
                    self.opened_unseen = Some(id.to_string());
                }
            }
        }
    }

    /// An item of `turn` completed: the client id of a user message
    /// that a queued message became, and whether it started the turn.
    pub(super) fn item(&mut self, turn: &str, item: &Value) -> Option<(String, bool)> {
        if item.str_at("type") != Some("userMessage") {
            self.worked = Some(turn.to_string());
        }
        match item.str_at("type") {
            Some("userMessage") => item.str_at("clientId").map(|c| (c.to_string(), self.worked.as_deref() != Some(turn))),
            Some("agentMessage") => {
                let text = item.str_at("text").filter(|s| !s.trim().is_empty())?;
                let fin = item.str_at("phase") == Some("final_answer");
                if !self.texts.contains_key(turn) && self.texts.len() == TURNS_MAX {
                    let stale = self.texts.keys().next().cloned().expect("full");
                    self.texts.remove(&stale);
                }
                let t = self.texts.entry(turn.to_string()).or_insert_with(|| (String::new(), false));
                // a final answer is not replaced by commentary after it
                if !(t.1 && !fin) {
                    *t = (text.to_string(), fin);
                }
                None
            }
            _ => None,
        }
    }

    /// The turn ended: its last text, if it said anything.
    pub(super) fn completed(&mut self, turn: &str) -> Option<String> {
        self.texts.remove(turn).map(|(t, _)| t)
    }
}

/// The last text of a turn as `thread/read` gives it: its last final
/// answer, else its last text at all.
pub(super) fn text_of(turn: &Value) -> Option<String> {
    let items = turn.get("items").map_or(&[][..], Value::arr);
    let said = |fin: bool| {
        items
            .iter()
            .rev()
            .filter(|i| i.str_at("type") == Some("agentMessage") && (!fin || i.str_at("phase") == Some("final_answer")))
            .find_map(|i| i.str_at("text").filter(|t| !t.trim().is_empty()).map(str::to_string))
    };
    said(true).or_else(|| said(false))
}

/// The client ids of the user messages a turn took up.
pub(super) fn client_ids(turn: &Value) -> Vec<String> {
    let items = turn.get("items").map_or(&[][..], Value::arr);
    items.iter().filter(|i| i.str_at("type") == Some("userMessage")).filter_map(|i| i.str_at("clientId").map(str::to_string)).collect()
}

/// Those that started the turn: before any item that is not a user
/// message.
pub(super) fn opened_ids(turn: &Value) -> Vec<String> {
    let items = turn.get("items").map_or(&[][..], Value::arr);
    items.iter().take_while(|i| i.str_at("type") == Some("userMessage")).filter_map(|i| i.str_at("clientId").map(str::to_string)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_peer::json::parse;

    fn says(phase: &str, text: &str) -> Value {
        parse(&format!(r#"{{"type":"agentMessage","id":"m","text":"{text}","phase":"{phase}"}}"#)).unwrap()
    }

    /// The final answer of a turn, not the commentary after it.
    #[test]
    fn a_turn_keeps_its_final_answer() {
        let mut t = CodexTurns::default();
        let user = parse(r#"{"type":"userMessage","id":"u","clientId":"c1","content":[]}"#).unwrap();
        assert_eq!(t.item("t1", &user), Some(("c1".to_string(), true)));
        t.item("t1", &says("commentary", "checking"));
        t.item("t1", &says("final_answer", "Safari, by AppleScript"));
        t.item("t1", &says("commentary", "done"));
        assert_eq!(t.completed("t1").as_deref(), Some("Safari, by AppleScript"));
        assert_eq!(t.completed("t1"), None, "once");
        for i in 0..20 {
            t.item(&format!("x{i}"), &says("commentary", "a"));
        }
        assert_eq!(t.texts.len(), TURNS_MAX);
    }

    #[test]
    fn a_turn_read_back_gives_its_answer_and_its_messages() {
        let turn = parse(r#"{"id":"t","status":"completed","items":[{"type":"userMessage","clientId":"q-1"},{"type":"agentMessage","text":"x","phase":"final_answer"},{"type":"agentMessage","text":"later","phase":"commentary"}]}"#).unwrap();
        assert_eq!(text_of(&turn).as_deref(), Some("x"));
        assert_eq!(client_ids(&turn), vec!["q-1".to_string()]);
        assert_eq!(opened_ids(&turn), vec!["q-1".to_string()]);
    }

    /// Listening began in the middle of a turn whose listing showed no
    /// user message; marspot then steered one in.  Who started the turn
    /// is not known here, so its end is read back from the thread.
    #[test]
    fn a_turn_joined_midway_is_read_back_though_marspot_steered_into_it() {
        let mut t = CodexTurns::default();
        t.listed(&[parse(r#"{"id":"t1","status":"inProgress","items":[]}"#).unwrap()]);
        t.handed.again(Some("m-1"));
        t.prompt("t1", &parse(r#"{"type":"userMessage","id":"u","clientId":"m-1","content":[]}"#).unwrap());
        t.ends_read = true;
        assert!(!t.heard_end("t1"));
        assert!(!t.ends_read, "read again");
        // a turn seen from its start, into which only marspot wrote
        t.prompt("t2", &parse(r#"{"type":"userMessage","id":"u","clientId":"m-1","content":[]}"#).unwrap());
        t.ends_read = true;
        assert!(!t.heard_end("t2"));
        assert!(t.ends_read, "known to be marspot's");
    }

    /// The person's turn whose end was not heard before marspot's next
    /// one began stays the person's.
    #[test]
    fn a_later_turn_does_not_forget_who_started_an_earlier_one() {
        let mut t = CodexTurns::default();
        let msg = |c: &str| parse(&format!(r#"{{"type":"userMessage","id":"u","clientId":"{c}","content":[]}}"#)).unwrap();
        t.handed.again(Some("m-1"));
        t.prompt("t1", &msg("typed"));
        t.prompt("t2", &msg("m-1"));
        assert!(t.own("t1") && !t.own("t2"));
        assert!(t.heard_end("t1"));
        for i in 0..20 {
            t.prompt(&format!("x{i}"), &msg("m-1"));
        }
        assert_eq!(t.prompted.len(), TURNS_MAX);
    }

    /// A message steered into a turn that already said something did
    /// not start it.
    #[test]
    fn a_message_steered_into_a_working_turn_did_not_start_it() {
        let mut t = CodexTurns::default();
        let user = |c: &str| parse(&format!(r#"{{"type":"userMessage","id":"u","clientId":"{c}","content":[]}}"#)).unwrap();
        t.item("t1", &says("commentary", "looking"));
        assert_eq!(t.item("t1", &user("c2")), Some(("c2".to_string(), false)));
        assert_eq!(t.item("t2", &user("c3")), Some(("c3".to_string(), true)), "a new turn starts afresh");
        let turn = parse(r#"{"id":"t","items":[{"type":"agentMessage","text":"x"},{"type":"userMessage","clientId":"q-9"}]}"#).unwrap();
        assert!(opened_ids(&turn).is_empty());
    }
}
