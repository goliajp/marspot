//! Which `say()`s handed to a helper its agent has taken.
//!
//! A message handed over during a turn waits in the agent's inbox until
//! the agent takes it.  Each frame carries a message id, and Claude
//! writes that id as `origin.msg_id` on the record that takes it.
//! Claude Code 2.1.340 writes a meta user record of the main
//! conversation with a top-level `origin` both for a message that
//! starts a turn and for one taken into the turn under way; earlier
//! versions write the latter as a `queued_command` attachment.  An id
//! is pending from the handover until such a record names it; a helper
//! with an id pending is not done.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use marspot_json::Value;

use crate::inner::Inner;

/// The most of a transcript read at one scan.
const MAX_READ: u64 = 16 << 20;

/// A helper's messages handed over and not yet taken.
#[derive(Debug, Default)]
pub(crate) struct Said {
    /// their ids, at most the host's `say_backlog`
    pub pending: Vec<String>,
    /// the transcript read up to here
    pub cursor: u64,
}

impl Said {
    /// Track `id`, handed over when the transcript was `len()` long.  A
    /// record begun before that cannot take it, so a scan with nothing
    /// pending starts there.
    pub(crate) fn add(&mut self, id: String, len: impl FnOnce() -> u64) {
        if self.pending.is_empty() {
            self.cursor = len();
        }
        self.pending.push(id);
    }

    /// Forget `id`: its message was not handed over.
    pub(crate) fn drop_id(&mut self, id: &str) {
        self.pending.retain(|i| i != id);
    }

    /// Take the ids `s`, a scan from `from`, found.  A cursor a `say`
    /// moved since the scan began is kept.
    pub(crate) fn apply(&mut self, from: u64, s: &Scan) {
        self.pending.retain(|i| !s.ids.contains(i));
        if self.cursor == from {
            self.cursor = s.end;
        }
    }
}

/// What a scan of a transcript found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    /// ids of messages taken by the main conversation
    pub ids: Vec<String>,
    /// where the next scan starts: the end of the last whole line read
    pub end: u64,
}

/// Each helper with a message pending, its transcript scanned from its
/// cursor: (helper, cursor, what was found).  The files are read with
/// the table unlocked; [`Said::apply`] takes the result under the lock.
pub(crate) fn read(inner: &Inner) -> Vec<(u64, u64, Scan)> {
    let wanted: Vec<(u64, PathBuf, u64)> = {
        let t = inner.table();
        let pending = t.sessions.iter().filter(|(_, l)| l.pid != 0 && l.meta.helper.is_some() && !l.said.pending.is_empty());
        pending.map(|(&id, l)| (id, crate::claude::transcript(&l.meta), l.said.cursor)).collect()
    };
    wanted.into_iter().filter_map(|(id, path, from)| Some((id, from, scan(&path, from).ok()?))).collect()
}

/// The message ids the transcript at `path` took after byte `from`,
/// reading at most [`MAX_READ`] of its end.  A line begun before `from`
/// is passed over; a file shorter than `from` is a new one, read from
/// the start.
pub(crate) fn scan(path: &Path, from: u64) -> io::Result<Scan> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let from = if from > len { 0 } else { from };
    let start = from.max(len.saturating_sub(MAX_READ));
    // one byte early: whether `start` begins a line
    let at = start.saturating_sub(1);
    f.seek(SeekFrom::Start(at))?;
    let mut buf = Vec::new();
    f.take(MAX_READ + 1).read_to_end(&mut buf)?;
    let first = if start == 0 {
        0
    } else {
        match buf.iter().position(|b| *b == b'\n') {
            Some(nl) => nl + 1,
            None => return Ok(Scan { ids: Vec::new(), end: start }),
        }
    };
    let whole = buf.iter().rposition(|b| *b == b'\n').map_or(first, |i| i + 1).max(first);
    let mut ids = Vec::new();
    for line in buf[first..whole].split(|b| *b == b'\n') {
        // cheap test first: most lines carry no message id
        if !line.windows(8).any(|w| w == b"\"msg_id\"") {
            continue;
        }
        let Some(v) = std::str::from_utf8(line).ok().and_then(|l| marspot_json::parse(l).ok()) else { continue };
        if let Some(id) = taken(&v) {
            ids.push(id.to_string());
        }
    }
    Ok(Scan { ids, end: at + whole as u64 })
}

/// The id of the peer message record `v` of the main conversation took.
fn taken(v: &Value) -> Option<&str> {
    if v.get("isSidechain").and_then(Value::bool) == Some(true) {
        return None;
    }
    let origin = match v.str_at("type")? {
        "user" => v.get("origin")?,
        "attachment" => v.get("attachment").filter(|a| a.str_at("type") == Some("queued_command"))?.get("origin")?,
        _ => return None,
    };
    (origin.str_at("kind") == Some("peer")).then(|| origin.str_at("msg_id")).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn user(id: &str) -> String {
        format!(r#"{{"type":"user","message":{{"role":"user","content":"x"}},"origin":{{"kind":"peer","from":"uds:/x","msg_id":"{id}"}}}}"#) + "\n"
    }

    fn queued(id: &str) -> String {
        format!(r#"{{"type":"attachment","attachment":{{"type":"queued_command","prompt":"x","origin":{{"kind":"peer","msg_id":"{id}"}}}}}}"#) + "\n"
    }

    /// Only a record of the main conversation that carries a message's
    /// id takes it: a prompt or a message queued into the turn, not a
    /// subagent's record, a record of another kind, or one of another
    /// origin; a line begun before the cursor or not yet whole is not
    /// read.
    #[test]
    fn a_message_is_taken_by_the_main_conversation_record_that_names_it() {
        let dir = std::env::temp_dir().join(format!("embed-said-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        assert!(scan(&path, 0).is_err(), "no transcript yet");
        let append = |s: &str| std::fs::OpenOptions::new().append(true).create(true).open(&path).unwrap().write_all(s.as_bytes()).unwrap();
        let len = || std::fs::metadata(&path).unwrap().len();

        append(&user("a"));
        append("{\"type\":\"user\",\"mess");
        // handed over in the middle of a line: that line was begun before
        let mut said = Said::default();
        said.add("b".into(), len);
        said.add("c".into(), || len() + 100);
        assert_eq!(said.cursor, len(), "the first id pending sets the cursor");
        append("age\":{\"content\":\"begun before\"},\"origin\":{\"kind\":\"peer\",\"msg_id\":\"b\"}}\n");
        let s = scan(&path, said.cursor).unwrap();
        assert_eq!(s, Scan { ids: Vec::new(), end: len() }, "the begun line is passed over");
        said.apply(said.cursor, &s);

        append(&user("b").replace("\"type\":\"user\"", "\"type\":\"user\",\"isSidechain\":true"));
        append(&user("b").replace("\"peer\"", "\"task-notification\""));
        append(&user("b").replace("\"type\":\"user\"", "\"type\":\"assistant\""));
        append(&queued("b").replace("queued_command", "other"));
        append("{\"type\":\"user\",\"isMeta\":true,\"message\":{\"content\":\"<command-name>/x</command-name>\"}}\n");
        let s = scan(&path, said.cursor).unwrap();
        assert_eq!(s, Scan { ids: Vec::new(), end: len() }, "nothing takes it yet");
        said.apply(said.cursor, &s);

        append(&queued("b"));
        append(user("c").trim_end());
        let from = said.cursor;
        let s = scan(&path, from).unwrap();
        assert_eq!(s.ids, vec!["b".to_string()], "c's line is not whole");
        said.apply(from, &s);
        assert_eq!(said.pending, vec!["c".to_string()]);
        append("\n");
        let from = said.cursor;
        said.apply(from, &scan(&path, from).unwrap());
        assert!(said.pending.is_empty());
        assert_eq!(said.cursor, len());

        // a new transcript, shorter than the cursor, is read from its start
        std::fs::write(&path, user("d")).unwrap();
        said.add("d".into(), || 0);
        said.cursor = 1 << 20;
        let from = said.cursor;
        let s = scan(&path, from).unwrap();
        assert_eq!(s, Scan { ids: vec!["d".to_string()], end: len() });
        said.apply(from, &s);
        assert!(said.pending.is_empty());

        // a failed handover forgets only its own id
        said.add("e".into(), len);
        said.add("f".into(), len);
        said.drop_id("e");
        assert_eq!(said.pending, vec!["f".to_string()]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
