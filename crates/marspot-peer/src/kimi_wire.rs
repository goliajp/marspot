//! The last text of a Kimi session's turn, read from the session's own
//! record: Kimi's `Stop` hook is told that a turn ended and nothing of
//! what it said.  Kimi Code keeps each session at
//! `<home>/sessions/<workspace>/<session>/agents/main/wire.jsonl`, one
//! JSON object per line; a turn begins with `turn.prompt`, and what the
//! model says is a `context.append_message` whose message is the
//! assistant's, its text in `content[].text`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::json::{self, Value};

/// The most of a record read from its end.
const TAIL: u64 = 4 << 20;

/// Kimi Code's home: `KIMI_CODE_HOME`, else `~/.kimi-code`.
fn home() -> Option<PathBuf> {
    std::env::var_os("KIMI_CODE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".kimi-code")))
}

/// The record of session `session` (`session_<uuid>`).
pub fn wire_of(home: &Path, session: &str) -> Option<PathBuf> {
    let rd = std::fs::read_dir(home.join("sessions")).ok()?;
    rd.flatten().map(|w| w.path().join(session).join("agents").join("main").join("wire.jsonl")).find(|p| p.is_file())
}

/// The last thing the model said in the session's last turn, if it said
/// anything.
pub fn last_text(session: &str) -> Option<String> {
    if !crate::spool::is_session_name(session) {
        return None;
    }
    last_text_in(&wire_of(&home()?, session)?)
}

pub fn last_text_in(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut last = None;
    for line in text.lines() {
        let Ok(v) = json::parse(line) else { continue };
        match v.str_at("type") {
            Some("turn.prompt") => last = None,
            Some("context.append_message") if v.at(&["message", "role"]).and_then(Value::str) == Some("assistant") => {
                let said: Vec<&str> = v.at(&["message", "content"]).map_or(&[][..], Value::arr).iter().filter(|c| c.str_at("type") == Some("text")).filter_map(|c| c.str_at("text")).collect();
                let said = said.join("\n");
                if !said.trim().is_empty() {
                    last = Some(said);
                }
            }
            _ => {}
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_text_of_the_last_turn_is_read() {
        let d = std::env::temp_dir().join(format!("kimi-wire-{}", crate::rand::hex(6)));
        let dir = d.join("sessions/wd_x/session_1/agents/main");
        std::fs::create_dir_all(&dir).unwrap();
        let said = |t: &str| format!(r#"{{"type":"context.append_message","message":{{"role":"assistant","content":[{{"type":"text","text":"{t}"}}],"toolCalls":[]}}}}"#);
        let lines = [
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"q1"}]}"#.to_string(),
            said("first answer"),
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"q2"}]}"#.to_string(),
            said("thinking"),
            said("final"),
            r#"{"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":"x"}]}}"#.to_string(),
            r#"{"type":"turn.ended","turnId":1}"#.to_string(),
        ];
        std::fs::write(dir.join("wire.jsonl"), lines.join("\n") + "\n").unwrap();
        let path = wire_of(&d, "session_1").unwrap();
        assert_eq!(last_text_in(&path).as_deref(), Some("final"));
        std::fs::write(&path, format!("{}\n{}\n", lines[0], lines[2])).unwrap();
        assert_eq!(last_text_in(&path), None, "a turn that said nothing");
        assert_eq!(wire_of(&d, "session_2"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
