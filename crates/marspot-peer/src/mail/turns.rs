//! The turns of the agents whose own hooks report them (Claude, Gemini,
//! Kimi): which turn each pane is in, and which messages it took up.
//!
//! A hook reports a pane's session and either that a turn is under way
//! (`seen`) or that it ended (`end`, with its last text).  Turns are
//! numbered per session, so a turn is `<session>:<n>` from its first
//! report to its end.  For Claude the hook also names the session's
//! transcript: the messages a turn took up are the peer messages whose
//! `origin.msg_id` the transcript gained since the last report.
//!
//! What is kept here is a cache of what hooks said (`turns.state`): a
//! lost file only means the next turn starts counting again.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::json::{self, Value, obj};

use super::letter::Who;
use super::step::Input;

/// Panes kept at once.
const MAX_PANES: usize = 512;
/// The most of a transcript read at one report.
const MAX_READ: u64 = 16 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Pane {
    session: String,
    n: u64,
    transcript: Option<PathBuf>,
    /// How far the transcript was read.
    offset: u64,
}

/// One hook report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub pane: String,
    pub session: String,
    pub end: bool,
    /// Ids the hook itself saw the turn take up.
    pub ids: Vec<String>,
    /// A Claude transcript to read the ids from.
    pub transcript: Option<PathBuf>,
    pub text: Option<String>,
    pub who: Option<Who>,
}

pub struct Turns {
    file: PathBuf,
    panes: HashMap<String, Pane>,
}

impl Turns {
    pub fn load(dir: &Path) -> Turns {
        let file = dir.join("turns.state");
        let mut panes = HashMap::new();
        if let Some(v) = std::fs::read_to_string(&file).ok().and_then(|t| json::parse(&t).ok()) {
            for p in v.get("panes").map_or(&[][..], Value::arr) {
                let (Some(pane), Some(session)) = (p.str_at("pane"), p.str_at("session")) else { continue };
                let n = p.get("n").and_then(Value::i64).unwrap_or(0).max(0) as u64;
                let offset = p.get("offset").and_then(Value::i64).unwrap_or(0).max(0) as u64;
                let transcript = p.str_at("transcript").map(PathBuf::from);
                panes.insert(pane.to_string(), Pane { session: session.to_string(), n, transcript, offset });
            }
        }
        Turns { file, panes }
    }

    fn save(&self) {
        let rows = self.panes.iter().map(|(k, p)| {
            let mut v = obj([("pane", k.as_str().into()), ("session", p.session.as_str().into()), ("n", (p.n as i64).into()), ("offset", (p.offset as i64).into())]);
            if let Some(t) = &p.transcript {
                v.set("transcript", t.to_string_lossy().as_ref().into());
            }
            v
        });
        let tmp = self.file.with_extension("tmp");
        if std::fs::write(&tmp, obj([("panes", Value::Arr(rows.collect()))]).to_json()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.file);
        }
    }

    /// The inputs for the record that `r` makes.
    pub fn report(&mut self, r: Report) -> Vec<Input> {
        if !self.panes.contains_key(&r.pane) && self.panes.len() >= MAX_PANES {
            let any = self.panes.keys().next().cloned().expect("full");
            self.panes.remove(&any);
        }
        let p = self.panes.entry(r.pane.clone()).or_default();
        if p.session != r.session {
            *p = Pane { session: r.session.clone(), ..Pane::default() };
        }
        let mut ids = r.ids;
        if let Some(t) = r.transcript {
            if p.transcript.as_ref() != Some(&t) {
                p.transcript = Some(t);
                p.offset = 0;
            }
            let path = p.transcript.clone().expect("set above");
            if let Ok((found, offset)) = peer_ids(&path, p.offset) {
                for i in found {
                    if !ids.contains(&i) {
                        ids.push(i);
                    }
                }
                p.offset = offset;
            }
        }
        let turn = format!("{}:{}", p.session, p.n);
        let mut out = vec![Input::TurnStarted { pane: r.pane.clone(), turn: turn.clone(), ids }];
        if r.end {
            p.n += 1;
            out.push(Input::TurnEnded { pane: r.pane, turn, text: r.text, who: r.who });
        }
        self.save();
        out
    }

    /// The transcript last reported for `pane`.
    pub fn transcript(&self, pane: &str) -> Option<PathBuf> {
        self.panes.get(pane).and_then(|p| p.transcript.clone())
    }
}

/// The peer message ids a Claude transcript gained after `from`, and
/// where its last whole line ends.  A file shorter than `from` is a new
/// one and is read from the start.
pub fn peer_ids(path: &Path, from: u64) -> io::Result<(Vec<String>, u64)> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let start = if from > len { 0 } else { from };
    let start = start.max(len.saturating_sub(MAX_READ));
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(MAX_READ).read_to_end(&mut buf)?;
    let whole = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let mut ids = Vec::new();
    for line in buf[..whole].split(|b| *b == b'\n') {
        // cheap test first: most lines carry no peer message
        if !line.windows(8).any(|w| w == b"\"msg_id\"") {
            continue;
        }
        let Some(v) = std::str::from_utf8(line).ok().and_then(|l| json::parse(l).ok()) else { continue };
        collect(&v, &mut ids, 0);
    }
    Ok((ids, start + whole as u64))
}

/// Every `origin` of kind `peer` in `v`, wherever the transcript put it.
fn collect(v: &Value, ids: &mut Vec<String>, depth: u32) {
    if depth > 6 {
        return;
    }
    if let Some(o) = v.get("origin")
        && o.str_at("kind") == Some("peer")
        && let Some(id) = o.str_at("msg_id").filter(|i| super::event::valid_id(i))
        && !ids.iter().any(|x| x == id)
    {
        ids.push(id.to_string());
    }
    match v {
        Value::Obj(fields) => fields.iter().for_each(|(_, x)| collect(x, ids, depth + 1)),
        Value::Arr(xs) => xs.iter().for_each(|x| collect(x, ids, depth + 1)),
        _ => {}
    }
}

/// Whether the transcript at `path` took up message `id`.
pub fn took_up(path: &Path, id: &str) -> bool {
    peer_ids(path, 0).is_ok_and(|(ids, _)| ids.iter().any(|i| i == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("mail-turns-{}", crate::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn peer_line(id: &str) -> String {
        format!(r#"{{"type":"attachment","attachment":{{"type":"queued_command","origin":{{"kind":"peer","from":"uds:/x.sock","msg_id":"{id}"}}}}}}"#)
    }

    #[test]
    fn a_claude_turn_takes_up_what_its_transcript_gained_and_ends_once() {
        let d = dir();
        let t = d.join("s.jsonl");
        std::fs::write(&t, format!("{}\n{{\"type\":\"assistant\"}}\n", peer_line("q-1"))).unwrap();
        let mut turns = Turns::load(&d);
        let r = |end: bool, text: Option<&str>| Report { pane: "uds:/p.sock".into(), session: "s".into(), end, ids: vec![], transcript: Some(t.clone()), text: text.map(Into::into), who: None };
        assert_eq!(turns.report(r(false, None)), vec![Input::TurnStarted { pane: "uds:/p.sock".into(), turn: "s:0".into(), ids: vec!["q-1".into()] }]);
        std::fs::write(&t, format!("{}\n{{\"type\":\"assistant\"}}\n{}\n{{\"half", peer_line("q-1"), peer_line("q-2"))).unwrap();
        let out = turns.report(r(true, Some("done")));
        assert_eq!(out[0], Input::TurnStarted { pane: "uds:/p.sock".into(), turn: "s:0".into(), ids: vec!["q-2".into()] }, "only what is new, only whole lines");
        assert_eq!(out[1], Input::TurnEnded { pane: "uds:/p.sock".into(), turn: "s:0".into(), text: Some("done".into()), who: None });
        let again = Turns::load(&d);
        assert_eq!(again.panes["uds:/p.sock"].n, 1, "the count is kept across a restart");
        assert!(took_up(&t, "q-2") && !took_up(&t, "q-3"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_new_session_in_the_pane_counts_its_turns_afresh() {
        let d = dir();
        let mut turns = Turns::load(&d);
        let r = |session: &str, end: bool| Report { pane: "p".into(), session: session.into(), end, ids: vec!["m".into()], transcript: None, text: None, who: None };
        turns.report(r("a", true));
        let out = turns.report(r("b", false));
        assert_eq!(out, vec![Input::TurnStarted { pane: "p".into(), turn: "b:0".into(), ids: vec!["m".into()] }]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
