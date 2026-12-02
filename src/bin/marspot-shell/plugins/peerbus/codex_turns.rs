//! What one Codex thread's turns said, kept only until each ends: the
//! last text of a turn is what goes back to an asker whose question the
//! turn took up and did not answer (the message process decides that).

use std::collections::HashMap;

use marspot_peer::json::Value;

/// Turns followed at once; one thread runs one turn at a time, so more
/// are only turns whose end was never seen.
const TURNS_MAX: usize = 8;

#[derive(Default)]
pub(super) struct CodexTurns {
    /// The last text of each turn, and whether it was its final answer.
    texts: HashMap<String, (String, bool)>,
    /// How the thread's turns ended, for the thread view.
    pub(super) ends: super::refusal::TurnEnds,
    /// The last turn that took up a message marspot handed.
    pub(super) took: Option<String>,
    /// The questions its turns owe outside the record.
    pub(super) fallback: super::codex_mail::codex_fallback::Fallback,
}

impl CodexTurns {
    /// An item of `turn` completed: the client id of a user message
    /// that a queued message became.
    pub(super) fn item(&mut self, turn: &str, item: &Value) -> Option<String> {
        match item.str_at("type") {
            Some("userMessage") => item.str_at("clientId").map(str::to_string),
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
        assert_eq!(t.item("t1", &user).as_deref(), Some("c1"));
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
    }
}
