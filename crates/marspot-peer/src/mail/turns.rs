//! The turns of the agents whose own hooks report them (Claude, Gemini,
//! Kimi): which turn each pane is in, and which messages it took up.
//!
//! A hook reports a pane's session and either that a turn is under way
//! (`seen`) or that it ended (`end`, with its last text).  Turns are
//! numbered per session, so a turn is `<session>:<n>` from its first
//! report to its end.  For Claude the hook also names the session's
//! transcript: the messages a turn took up are the peer messages whose
//! `origin.msg_id` the transcript gained since the last report.  One on
//! a prompt line of its own started its turn; one in an attachment
//! (`queued_command`) was taken in while the turn was under way.
//!
//! What is kept here is a cache of what hooks said (`turns.state`): a
//! lost file only means the next turn starts counting again.  It also
//! says when each session's last turn ended, and its last turn that no
//! message started: the shell reads that (`ends`) as the end of a turn
//! the person at the pane started, also one a message was taken into on
//! the way.  A turn its hook says failed ends here as any other, and is
//! in neither time.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::json::{self, Value, obj};

use super::event::Ms;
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
    /// A message started the turn under way.
    took: bool,
    /// When the last turn that did not fail ended, and the last of
    /// those that no message started.
    ended_at: Option<Ms>,
    own_ended_at: Option<Ms>,
}

/// When a session's turns ended, as its hooks reported; one that failed
/// is left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ends {
    pub ended_at: Option<Ms>,
    /// The last end of a turn that no message started.
    pub own_ended_at: Option<Ms>,
}

/// One hook report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub pane: String,
    pub session: String,
    pub end: bool,
    /// Ids the hook itself saw the turn take up, and those of them it
    /// saw start the turn.
    pub ids: Vec<String>,
    pub opened: Vec<String>,
    /// A Claude transcript to read the ids from.
    pub transcript: Option<PathBuf>,
    pub text: Option<String>,
    pub who: Option<Who>,
    /// The turn that ended failed.
    pub failed: bool,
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
                let ends = ends_of(p);
                let took = p.get("took").and_then(Value::bool) == Some(true);
                let pane_state = Pane { session: session.to_string(), n, transcript, offset, took, ended_at: ends.ended_at, own_ended_at: ends.own_ended_at };
                panes.insert(pane.to_string(), pane_state);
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
            v.set("took", p.took.into());
            for (key, at) in [("ended_at", p.ended_at), ("own_ended_at", p.own_ended_at)] {
                if let Some(at) = at {
                    v.set(key, at.into());
                }
            }
            v
        });
        let tmp = self.file.with_extension("tmp");
        if std::fs::write(&tmp, obj([("panes", Value::Arr(rows.collect()))]).to_json()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.file);
        }
    }

    /// The inputs for the record that `r`, made at `now`, makes.
    pub fn report(&mut self, r: Report, now: Ms) -> Vec<Input> {
        if !self.panes.contains_key(&r.pane) && self.panes.len() >= MAX_PANES {
            let any = self.panes.keys().next().cloned().expect("full");
            self.panes.remove(&any);
        }
        let p = self.panes.entry(r.pane.clone()).or_default();
        if p.session != r.session {
            *p = Pane { session: r.session.clone(), ..Pane::default() };
        }
        let mut ids = r.ids;
        let mut opened = r.opened;
        if let Some(t) = r.transcript {
            if p.transcript.as_ref() != Some(&t) {
                p.transcript = Some(t);
                p.offset = 0;
            }
            let path = p.transcript.clone().expect("set above");
            if let Ok(read) = peer_ids(&path, p.offset) {
                for i in read.ids {
                    if !ids.contains(&i) {
                        ids.push(i);
                    }
                }
                opened.extend(read.opened);
                p.offset = read.end;
            }
        }
        let turn = format!("{}:{}", p.session, p.n);
        p.took |= !opened.is_empty();
        if !r.end {
            self.save();
            return vec![Input::TurnStarted { pane: r.pane, turn, ids, opened }];
        }
        // an end is read back, not started: a start lets held messages go
        // into a session that is about to be idle
        p.n += 1;
        let took = std::mem::take(&mut p.took);
        if !r.failed {
            p.ended_at = Some(now);
            if !took {
                p.own_ended_at = Some(now);
            }
        }
        self.save();
        vec![Input::ThreadRead { pane: r.pane, turn, ids, opened, ended: true, text: r.text, who: r.who }]
    }

    /// The transcript last reported for `pane`.
    pub fn transcript(&self, pane: &str) -> Option<PathBuf> {
        self.panes.get(pane).and_then(|p| p.transcript.clone())
    }
}

fn ends_of(p: &Value) -> Ends {
    let at = |key: &str| p.get(key).and_then(Value::i64);
    Ends { ended_at: at("ended_at"), own_ended_at: at("own_ended_at") }
}

/// What `turns.state` in `dir` says of each session's turn ends; empty
/// when there is no such file or it does not read.
pub fn ends(dir: &Path) -> HashMap<String, Ends> {
    let Some(v) = std::fs::read_to_string(dir.join("turns.state")).ok().and_then(|t| json::parse(&t).ok()) else { return HashMap::new() };
    let rows = v.get("panes").map_or(&[][..], Value::arr);
    rows.iter().filter_map(|p| Some((p.str_at("session")?.to_string(), ends_of(p)))).collect()
}

/// What a Claude transcript gained after a place in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Gained {
    /// The peer message ids.
    pub ids: Vec<String>,
    /// Those of them that started a turn, not taken in mid-turn.
    pub opened: Vec<String>,
    /// Where its last whole line ends.
    pub end: u64,
}

/// What a Claude transcript gained after `from`.  A file shorter than
/// `from` is a new one and is read from the start.
pub fn peer_ids(path: &Path, from: u64) -> io::Result<Gained> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let start = if from > len { 0 } else { from };
    let start = start.max(len.saturating_sub(MAX_READ));
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(MAX_READ).read_to_end(&mut buf)?;
    let whole = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let mut g = Gained { end: start + whole as u64, ..Gained::default() };
    for line in buf[..whole].split(|b| *b == b'\n') {
        // cheap test first: most lines carry no peer message
        if !line.windows(8).any(|w| w == b"\"msg_id\"") {
            continue;
        }
        let Some(v) = std::str::from_utf8(line).ok().and_then(|l| json::parse(l).ok()) else { continue };
        record_ids(&v, &mut g);
    }
    Ok(g)
}

/// Add to `g` the peer message ids transcript record `v` names, in
/// every place Claude puts one: a top-level `origin` (a prompt, or a
/// meta user record for a message taken in mid-turn) or one inside an
/// attachment (a `queued_command`).  Every reader of message ids in a
/// Claude transcript goes through this, so all accept the same records.
pub fn record_ids(v: &Value, g: &mut Gained) {
    collect(v, g, false, 0);
}

/// Every `origin` of kind `peer` in `v`, wherever the transcript put it;
/// `mid`: `v` is inside an attachment.
fn collect(v: &Value, g: &mut Gained, mid: bool, depth: u32) {
    if depth > 6 {
        return;
    }
    if let Some(o) = v.get("origin")
        && o.str_at("kind") == Some("peer")
        && let Some(id) = o.str_at("msg_id").filter(|i| super::event::valid_id(i))
        && !g.ids.iter().any(|x| x == id)
    {
        g.ids.push(id.to_string());
        if !mid {
            g.opened.push(id.to_string());
        }
    }
    match v {
        Value::Obj(fields) => fields.iter().for_each(|(k, x)| collect(x, g, mid || k == "attachment", depth + 1)),
        Value::Arr(xs) => xs.iter().for_each(|x| collect(x, g, mid, depth + 1)),
        _ => {}
    }
}

/// Whether the transcript at `path` took up message `id`.
pub fn took_up(path: &Path, id: &str) -> bool {
    peer_ids(path, 0).is_ok_and(|g| g.ids.iter().any(|i| i == id))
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
        let r = |end: bool, text: Option<&str>| Report { pane: "uds:/p.sock".into(), session: "s".into(), end, ids: vec![], opened: vec![], transcript: Some(t.clone()), text: text.map(Into::into), who: None, failed: false };
        assert_eq!(turns.report(r(false, None), 1), vec![Input::TurnStarted { pane: "uds:/p.sock".into(), turn: "s:0".into(), ids: vec!["q-1".into()], opened: vec![] }]);
        std::fs::write(&t, format!("{}\n{{\"type\":\"assistant\"}}\n{}\n{{\"half", peer_line("q-1"), peer_line("q-2"))).unwrap();
        let out = turns.report(r(true, Some("done")), 2);
        // an end is read back, never a start: a start lets held messages go
        // to a session that is about to be idle
        assert_eq!(
            out,
            vec![Input::ThreadRead { pane: "uds:/p.sock".into(), turn: "s:0".into(), ids: vec!["q-2".into()], opened: vec![], ended: true, text: Some("done".into()), who: None }],
            "only what is new, only whole lines"
        );
        let again = Turns::load(&d);
        assert_eq!(again.panes["uds:/p.sock"].n, 1, "the count is kept across a restart");
        assert!(took_up(&t, "q-2") && !took_up(&t, "q-3"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A message on a prompt line of its own started the turn; one in an
    /// attachment was taken in while the turn ran.
    #[test]
    fn a_claude_transcript_tells_a_message_that_started_its_turn() {
        let d = dir();
        let t = d.join("s.jsonl");
        let prompt = r#"{"type":"user","message":{"role":"user","content":"x"},"origin":{"kind":"peer","from":"uds:/x.sock","msg_id":"q-open"}}"#;
        std::fs::write(&t, format!("{prompt}\n{{\"type\":\"assistant\"}}\n{}\n", peer_line("q-mid"))).unwrap();
        let g = peer_ids(&t, 0).unwrap();
        assert_eq!((g.ids, g.opened), (vec!["q-open".to_string(), "q-mid".to_string()], vec!["q-open".to_string()]));
        let mut turns = Turns::load(&d);
        let r = Report { pane: "p".into(), session: "s".into(), end: false, ids: vec![], opened: vec![], transcript: Some(t.clone()), text: None, who: None, failed: false };
        let out = turns.report(r, 1);
        assert_eq!(out, vec![Input::TurnStarted { pane: "p".into(), turn: "s:0".into(), ids: vec!["q-open".into(), "q-mid".into()], opened: vec!["q-open".into()] }]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A hook that sees the message start the turn itself (Kimi's wake
    /// line) says so; the record keeps it.
    #[test]
    fn a_hook_says_which_messages_started_the_turn() {
        let d = dir();
        let mut turns = Turns::load(&d);
        let r = Report { pane: "p".into(), session: "k".into(), end: false, ids: vec!["m-1".into()], opened: vec!["m-1".into()], transcript: None, text: None, who: None, failed: false };
        assert_eq!(turns.report(r, 1), vec![Input::TurnStarted { pane: "p".into(), turn: "k:0".into(), ids: vec!["m-1".into()], opened: vec!["m-1".into()] }]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_new_session_in_the_pane_counts_its_turns_afresh() {
        let d = dir();
        let mut turns = Turns::load(&d);
        let r = |session: &str, end: bool| Report { pane: "p".into(), session: session.into(), end, ids: vec!["m".into()], opened: vec![], transcript: None, text: None, who: None, failed: false };
        turns.report(r("a", true), 1);
        let out = turns.report(r("b", false), 2);
        assert_eq!(out, vec![Input::TurnStarted { pane: "p".into(), turn: "b:0".into(), ids: vec!["m".into()], opened: vec![] }]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A turn a message started is not the person's; one no message
    /// started is, also when messages were taken into it on the way, and
    /// both ends are read back by session.
    #[test]
    fn a_turn_no_message_started_ends_as_the_persons_own() {
        let d = dir();
        let mut turns = Turns::load(&d);
        let r = |end: bool, ids: &[&str], opened: &[&str]| Report {
            pane: "p".into(),
            session: "g".into(),
            end,
            ids: ids.iter().map(|i| i.to_string()).collect(),
            opened: opened.iter().map(|i| i.to_string()).collect(),
            transcript: None,
            text: None,
            who: None,
            failed: false,
        };
        turns.report(r(false, &["m-1"], &["m-1"]), 10);
        turns.report(r(true, &[], &[]), 20);
        assert_eq!(ends(&d)["g"], Ends { ended_at: Some(20), own_ended_at: None }, "m-1 started the turn");
        turns.report(r(true, &[], &[]), 30);
        assert_eq!(ends(&d)["g"], Ends { ended_at: Some(30), own_ended_at: Some(30) });
        // the person's turn, a message handed at its stop
        turns.report(r(false, &["m-4"], &[]), 31);
        turns.report(r(true, &[], &[]), 32);
        assert_eq!(ends(&d)["g"], Ends { ended_at: Some(32), own_ended_at: Some(32) }, "m-4 rode along");
        let failed = Report { failed: true, ..r(true, &["m-2"], &[]) };
        assert!(matches!(&turns.report(failed, 35)[..], [Input::ThreadRead { turn, ended: true, .. }] if turn == "g:3"), "a failed turn ends for the mail");
        assert_eq!(ends(&d)["g"], Ends { ended_at: Some(32), own_ended_at: Some(32) }, "and is no end of a person's");
        turns.report(r(false, &["m-3"], &["m-3"]), 40);
        let again = Turns::load(&d);
        assert!(again.panes["p"].took, "a turn under way keeps what started it across a restart");
        assert!(ends(&d.join("none")).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
