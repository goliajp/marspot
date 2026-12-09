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
use std::time::{Duration, Instant};

use marspot_json::Value;

use crate::helper_types::EndWhy;
use crate::inner::{Inner, Live};
use crate::types::State;

/// The most of a transcript held in memory at once.
const MAX_READ: u64 = 16 << 20;

/// A helper's messages handed over and not yet taken.
#[derive(Debug, Default)]
pub(crate) struct Said {
    /// their ids, at most the host's `say_backlog`
    pub pending: Vec<String>,
    /// the transcript read up to here
    pub cursor: u64,
    /// since when only these ids keep a helper whose agent waits for
    /// input with its result written from its end
    pub held: Option<Instant>,
}

impl Said {
    /// Track `id`, handed over when the transcript was at least `len`
    /// long.  A record begun before that cannot take it, so a scan with
    /// nothing pending starts there.
    pub(crate) fn add(&mut self, id: String, len: u64) {
        if self.pending.is_empty() {
            self.cursor = len;
        }
        self.pending.push(id);
        // a new message is given its own time to be taken
        self.held = None;
    }

    /// Forget `id`: its message was not handed over.  True when that
    /// left nothing pending.
    pub(crate) fn drop_id(&mut self, id: &str) -> bool {
        let before = self.pending.len();
        self.pending.retain(|i| i != id);
        before != self.pending.len() && self.pending.is_empty()
    }

    /// Whether the ids pending have kept a finished helper from its end
    /// for `limit`.
    pub(crate) fn held_out(&self, limit: Duration) -> bool {
        !self.pending.is_empty() && self.held.is_some_and(|t| t.elapsed() >= limit)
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

/// How long a finished helper is kept for messages not taken.
pub(crate) fn unread_limit(inner: &Inner) -> Duration {
    Duration::from_secs(u64::from(inner.limits.unread_s))
}

/// When a finished helper held only by messages not taken is ended.
pub(crate) fn unread_due(live: &Live, limit: Duration) -> Option<Instant> {
    let held = live.said.held?;
    (live.meta.helper.is_some() && !live.said.pending.is_empty()).then_some(held + limit)
}

/// Whether an end queued for `why` no longer holds when the slow thread
/// comes to it: as done, a `say` handed over after it was queued is not
/// taken yet, or one taken meanwhile started a turn; for messages not
/// taken, they were taken meanwhile or a new one was handed over, which
/// gets its own time.
pub(crate) fn declined(l: &Live, why: &EndWhy, unread: Duration) -> bool {
    match why {
        EndWhy::Done => !l.said.pending.is_empty() || l.state != State::AwaitingInput,
        EndWhy::Unread { .. } => !l.said.held_out(unread),
        _ => false,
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
/// the table unlocked, through one buffer; [`Said::apply`] takes the
/// result under the lock.
pub(crate) fn read(inner: &Inner) -> Vec<(u64, u64, Scan)> {
    let wanted: Vec<(u64, PathBuf, u64)> = {
        let t = inner.table();
        let pending = t.sessions.iter().filter(|(_, l)| l.pid != 0 && l.meta.helper.is_some() && !l.said.pending.is_empty());
        pending.map(|(&id, l)| (id, crate::claude::transcript(&l.meta), l.said.cursor)).collect()
    };
    let mut buf = Vec::new();
    wanted.into_iter().filter_map(|(id, path, from)| Some((id, from, scan_in(&path, from, MAX_READ, &mut buf).ok()?))).collect()
}

/// The message ids the transcript at `path` took after byte `from`.  A
/// line begun before `from` is passed over; a file shorter than `from`
/// is a new one, read from the start.
#[cfg(test)]
pub(crate) fn scan(path: &Path, from: u64) -> io::Result<Scan> {
    scan_in(path, from, MAX_READ, &mut Vec::new())
}

/// [`scan`], reading forward to the end of the file in chunks of at
/// most `max` bytes through `buf`, each chunk cut at its last whole
/// line.  A line longer than `max` is passed over, so a scan always
/// moves on.
pub(crate) fn scan_in(path: &Path, from: u64, max: u64, buf: &mut Vec<u8>) -> io::Result<Scan> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut pos = if from > len { 0 } else { from };
    // a cursor inside a line: the rest of that line is not read
    let mut skip = pos > 0 && {
        let mut b = [0u8];
        f.seek(SeekFrom::Start(pos - 1))?;
        f.read_exact(&mut b)?;
        b[0] != b'\n'
    };
    let mut ids = Vec::new();
    while pos < len {
        buf.clear();
        f.seek(SeekFrom::Start(pos))?;
        (&mut f).take(max.min(len - pos)).read_to_end(buf)?;
        if buf.is_empty() {
            break;
        }
        let at_end = pos + buf.len() as u64 >= len;
        let first = if skip {
            match buf.iter().position(|b| *b == b'\n') {
                Some(nl) => {
                    skip = false;
                    nl + 1
                }
                None if at_end => break,
                None => {
                    pos += buf.len() as u64;
                    continue;
                }
            }
        } else {
            0
        };
        let Some(last) = buf[first..].iter().rposition(|b| *b == b'\n') else {
            // no whole line from `first` on: it is not written to its
            // end yet, or it is longer than the buffer
            pos += first as u64;
            if at_end {
                break;
            }
            if first == 0 {
                pos += buf.len() as u64;
                skip = true;
            }
            continue;
        };
        let whole = first + last + 1;
        for line in buf[first..whole].split(|b| *b == b'\n') {
            // cheap test first: most lines carry no message id
            if !line.windows(8).any(|w| w == b"\"msg_id\"") {
                continue;
            }
            let Some(v) = std::str::from_utf8(line).ok().and_then(|l| marspot_json::parse(l).ok()) else { continue };
            ids.extend(taken(&v));
        }
        pos += whole as u64;
    }
    Ok(Scan { ids, end: pos })
}

/// The ids of the peer messages record `v` of the main conversation
/// took, found where marspot-peer's own reading finds them.
fn taken(v: &Value) -> Vec<String> {
    if v.get("isSidechain").and_then(Value::bool) == Some(true) {
        return Vec::new();
    }
    let mut g = marspot_peer::mail::turns::Gained::default();
    marspot_peer::mail::turns::record_ids(v, &mut g);
    g.ids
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
    /// subagent's record or one of another origin; a line begun before
    /// the cursor or not yet whole is not read.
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
        said.add("b".into(), len());
        said.add("c".into(), len() + 100);
        assert_eq!(said.cursor, len(), "the first id pending sets the cursor");
        append("age\":{\"content\":\"begun before\"},\"origin\":{\"kind\":\"peer\",\"msg_id\":\"b\"}}\n");
        let s = scan(&path, said.cursor).unwrap();
        assert_eq!(s, Scan { ids: Vec::new(), end: len() }, "the begun line is passed over");
        said.apply(said.cursor, &s);

        append(&user("b").replace("\"type\":\"user\"", "\"type\":\"user\",\"isSidechain\":true"));
        append(&user("b").replace("\"peer\"", "\"task-notification\""));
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
        said.add("d".into(), 0);
        said.cursor = 1 << 20;
        let from = said.cursor;
        let s = scan(&path, from).unwrap();
        assert_eq!(s, Scan { ids: vec!["d".to_string()], end: len() });
        said.apply(from, &s);
        assert!(said.pending.is_empty());

        // a failed handover forgets only its own id
        said.add("e".into(), len());
        said.add("f".into(), len());
        assert!(!said.drop_id("e"), "f is still pending");
        assert_eq!(said.pending, vec!["f".to_string()]);
        assert!(said.drop_id("f") && !said.drop_id("f"), "only the drop that empties it says so");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn transcript(name: &str, text: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("embed-said-{name}-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    /// Read in chunks smaller than the file, a record that a chunk's end
    /// cuts in two is read whole from the next chunk; nothing between
    /// the cursor and the end is skipped.
    #[test]
    fn a_said_id_in_a_record_across_two_chunks_is_found() {
        let filler = format!("{{\"type\":\"assistant\",\"pad\":\"{}\"}}\n", "x".repeat(60));
        let text = [filler.as_str(), &user("a"), &filler, &queued("b"), &filler, &user("c")].concat();
        let (dir, path) = transcript("chunks", &text);
        let mut buf = Vec::new();
        for max in [150, 200, 257] {
            let s = scan_in(&path, 0, max, &mut buf).unwrap();
            assert_eq!(s, Scan { ids: vec!["a".into(), "b".into(), "c".into()], end: text.len() as u64 }, "chunks of {max}");
            assert!(buf.capacity() >= max as usize && buf.len() <= max as usize);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A line longer than the buffer is passed over and the scan goes
    /// on past it, also from a cursor inside it; a line after it is read.
    #[test]
    fn a_said_id_after_a_line_longer_than_the_buffer_is_found() {
        let long = format!("{{\"type\":\"user\",\"msg_id\":\"{}\"}}\n", "y".repeat(500));
        let text = [user("a"), long.clone(), user("b"), long, user("c").trim_end().to_string()].concat();
        let (dir, path) = transcript("long", &text);
        let mut buf = Vec::new();
        let s = scan_in(&path, 0, 128, &mut buf).unwrap();
        let tail = user("c").trim_end().len() as u64;
        assert_eq!(s, Scan { ids: vec!["a".into(), "b".into()], end: text.len() as u64 - tail }, "c's line is not whole");
        let inside = user("a").len() as u64 + 10;
        assert_eq!(scan_in(&path, inside, 128, &mut buf).unwrap().ids, vec!["b".to_string()], "from inside the long line");
        let _ = std::fs::remove_dir_all(dir);
    }
}
