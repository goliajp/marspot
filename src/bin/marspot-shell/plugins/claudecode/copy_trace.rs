//! Whether claude took the Enter that copies a session to the account
//! it now runs under, judged from the copy rather than from the pane.
//!
//! Claude creates the copy as a new transcript in the project's folder
//! under the new profile the moment the Enter lands, its first line a
//! `session-owner` record naming the account, and fills it as it reads
//! the old one; it draws nothing until the copy is written, which for a
//! session of a few MB is more than a second or two.  Every new claude
//! transcript opens with an owner record, and every profile shares one
//! projects folder, so another pane starting a session on that account
//! in the same project writes one too: the copy is the new transcript
//! whose opening lines also say it was forked from this pane's session
//! (`"forkedFrom":{"sessionId":<the old session>}`, a member of its
//! third line and of each entry copied after it, normally the last).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::plugins::pty_op::answer::Witness;

/// How soon after the Enter the copy is found.  The check reads at most
/// `READ_PER_CHECK` a wake, so at one wake a second from `DRAWN_WITHIN`
/// on a copy decided anywhere up to `BOUND` is found inside it.  A copy
/// that is not found ends the switch as not answered, with the pane
/// unlocked.
pub(in crate::plugins) const COPY_SHOWS_WITHIN: Duration = Duration::from_secs(15);

/// A line longer than this is kept by its tail alone.  The check runs on
/// the shell's main loop, on every wake while the switch waits, so a new
/// transcript is read on from where the last wake stopped, each byte at
/// most once, and one judged not the copy is not read again.
const HEAD: u64 = 256 * 1024;

/// The most read in one go, and the most of a long line kept.
pub(in crate::plugins) const CHUNK: usize = 64 * 1024;

/// The most read from all new transcripts in one check; the rest is
/// read on the next wake, from where this one stopped.
// 8 mb: at one wake a second the 13 checks between 2 s and 15 s read past `BOUND`
pub(in crate::plugins) const READ_PER_CHECK: u64 = 8 * 1024 * 1024;

/// How far into a transcript the fork record is looked for before it is
/// given up on: the request claude sends a message in is capped at
/// 32 MB, so the first entry, and the one after it, start before this.
const BOUND: u64 = HEAD + 64 * 1024 * 1024;

/// New transcripts read on at once: each holds up to a long line's
/// worth of bytes until it is judged.  Slots go in name order; one past
/// this waits until a slot frees, by a verdict or the file going away.
const SCANS: usize = 16;

#[derive(Clone)]
pub(in crate::plugins) struct CopyTrace {
    /// The project's transcript folder under the new profile.
    dir: PathBuf,
    /// The new profile's account id.
    owner: String,
    /// The session being moved: the copy names it as forked from.
    from: String,
    /// What is known since the Enter went in.
    seen: Arc<Mutex<Option<Seen>>>,
}

struct Seen {
    /// The transcripts in `dir` when the Enter went in.
    before: HashSet<OsString>,
    /// New transcripts judged not the copy: transcripts only grow at the
    /// end, so the verdict stands.
    settled: HashSet<OsString>,
    /// New transcripts not yet judged, by how far they were read.
    scans: HashMap<OsString, Scan>,
    found: bool,
    /// The copy's file name, once found.
    copy: Option<OsString>,
    /// Bytes read from transcripts since the Enter.
    read: u64,
    /// One [`CHUNK`] read into, kept across checks.
    buf: Vec<u8>,
}

#[derive(Default)]
struct Scan {
    /// Bytes consumed from the start of the file.
    at: u64,
    /// The line being read: whole up to [`HEAD`], then its tail.
    line: Vec<u8>,
    long: bool,
    /// The first line was the new account's owner record.
    owned: bool,
}

enum Verdict {
    Copy,
    Not,
    Open,
}

impl CopyTrace {
    pub(in crate::plugins) fn new(dir: PathBuf, owner: String, from: String) -> Self {
        Self { dir, owner, from, seen: Arc::new(Mutex::new(None)) }
    }

    /// The trace of moving session `uuid`, recorded under `config`, to
    /// profile `to` under `home`; `None` when its transcript is not found
    /// or the new profile's account is not known.
    pub(in crate::plugins) fn of(home: &Path, to: u8, config: &Path, uuid: &str) -> Option<Self> {
        let transcript = crate::plugins::handoff::history::claude_transcript(config, uuid)?;
        let project = transcript.parent()?.file_name()?;
        let profile = super::super::profiles::profile_dir(home, to);
        let login = std::fs::read_to_string(profile.join(".claude.json")).ok()?;
        let owner = marspot_usage_claude::dirs::account_id_in(&login)?;
        Some(Self::new(profile.join("projects").join(project), owner, uuid.to_string()))
    }

    /// Note what is in the folder now: the Enter goes in next.
    pub(in crate::plugins) fn arm(&self) {
        let seen = Seen {
            before: self.names().into_iter().collect(),
            settled: HashSet::new(),
            scans: HashMap::new(),
            found: false,
            copy: None,
            read: 0,
            buf: vec![0; CHUNK],
        };
        *self.seen.lock().unwrap() = Some(seen);
    }

    /// Whether [`Self::arm`] was called: the Enter that copies went in.
    pub(in crate::plugins) fn armed(&self) -> bool {
        self.seen.lock().unwrap().is_some()
    }

    /// A transcript new since [`Self::arm`] that is this session's copy.
    pub(in crate::plugins) fn taken(&self) -> bool {
        let mut seen = self.seen.lock().unwrap();
        let Some(seen) = seen.as_mut() else { return false };
        if seen.found {
            return true;
        }
        let names = self.names();
        seen.scans.retain(|n, _| names.binary_search(n).is_ok());
        let mut left = READ_PER_CHECK;
        for n in names {
            if left == 0 {
                break;
            }
            if seen.before.contains(&n) || seen.settled.contains(&n) || (!seen.scans.contains_key(&n) && seen.scans.len() >= SCANS) {
                continue;
            }
            let scan = seen.scans.entry(n.clone()).or_default();
            match self.read_on(&self.dir.join(&n), scan, &mut seen.buf, &mut seen.read, &mut left) {
                Verdict::Open => {}
                Verdict::Not => {
                    seen.scans.remove(&n);
                    seen.settled.insert(n);
                }
                Verdict::Copy => {
                    seen.scans.clear();
                    seen.found = true;
                    seen.copy = Some(n);
                    return true;
                }
            }
        }
        false
    }

    /// The copy's session id, its transcript's name: looked for as
    /// [`Self::taken`] does, since a pane that drew at once after the
    /// Enter never had the trace asked.
    pub(in crate::plugins) fn copied(&self) -> Option<String> {
        if !self.taken() {
            return None;
        }
        let seen = self.seen.lock().unwrap();
        let name = seen.as_ref()?.copy.as_ref()?;
        Path::new(name).file_stem()?.to_str().map(str::to_string)
    }

    /// Bytes read from transcripts since [`Self::arm`].
    #[cfg(test)]
    pub(in crate::plugins) fn bytes_read(&self) -> u64 {
        self.seen.lock().unwrap().as_ref().map_or(0, |s| s.read)
    }

    pub(in crate::plugins) fn witness(&self) -> Witness {
        let me = self.clone();
        Witness {
            taken: Arc::new(move || me.taken()),
            within: COPY_SHOWS_WITHIN,
            what: format!("copy of the session in {}", self.dir.display()),
        }
    }

    /// The folder's transcripts, sorted by name.
    fn names(&self) -> Vec<OsString> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut names: Vec<_> = rd.flatten().map(|e| e.file_name()).filter(|n| Path::new(n).extension().is_some_and(|x| x == "jsonl")).collect();
        names.sort();
        names
    }

    /// Read `path` on from where `s` stopped, judging each line as it
    /// ends, until `left` bytes are used up; `Open` until a line decides
    /// or [`BOUND`] is passed.
    fn read_on(&self, path: &Path, s: &mut Scan, buf: &mut [u8], read: &mut u64, left: &mut u64) -> Verdict {
        let Ok(mut f) = std::fs::File::open(path) else { return Verdict::Open };
        let Ok(len) = f.metadata().map(|m| m.len()) else { return Verdict::Open };
        if len < s.at {
            // rewritten shorter: not a transcript growing at its end
            *s = Scan::default();
        }
        if len == s.at || f.seek(SeekFrom::Start(s.at)).is_err() {
            return Verdict::Open;
        }
        let mut f = f.take(BOUND - s.at);
        while *left > 0 {
            let n = match f.read(buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            *read += n as u64;
            *left = left.saturating_sub(n as u64);
            let mut rest = &buf[..n];
            while !rest.is_empty() {
                let end = rest.iter().position(|&b| b == b'\n');
                s.line.extend_from_slice(&rest[..end.unwrap_or(rest.len())]);
                let used = end.map_or(rest.len(), |i| i + 1);
                s.at += used as u64;
                rest = &rest[used..];
                if s.line.len() > if s.long { 2 * CHUNK } else { HEAD as usize } {
                    s.long = true;
                    s.line.drain(..s.line.len() - CHUNK);
                }
                if end.is_some() {
                    if let Some(v) = self.judge(&s.line, s.long, &mut s.owned) {
                        return v;
                    }
                    s.line.clear();
                    s.long = false;
                }
            }
        }
        if s.at >= BOUND { Verdict::Not } else { Verdict::Open }
    }

    /// The first line must be the new account's owner record; after it,
    /// the first line naming a session as forked from decides.  A line
    /// longer than [`HEAD`] is judged by its tail, and one whose tail
    /// does not end in the fork record leaves it to the lines after.
    fn judge(&self, line: &[u8], long: bool, owned: &mut bool) -> Option<Verdict> {
        let line = String::from_utf8_lossy(line);
        if !*owned {
            let first = (!long).then(|| marspot_json::parse(&line).ok()).flatten();
            let ok = first.is_some_and(|v| v.str_at("type") == Some("session-owner") && v.str_at("accountUuid") == Some(&self.owner));
            *owned = ok;
            return (!ok).then_some(Verdict::Not);
        }
        let from = if long {
            forked_from_at_end(&line)
        } else if line.contains("\"forkedFrom\"") {
            let v = marspot_json::parse(&line).ok()?;
            v.at(&["forkedFrom", "sessionId"]).and_then(marspot_json::Value::str).map(str::to_string)
        } else {
            None
        };
        from.map(|f| if f == self.from { Verdict::Copy } else { Verdict::Not })
    }
}

/// The session a line names as forked from, from its end alone: claude
/// normally writes the fork record as the entry's last member, after the
/// message.  Inside a JSON string every quote is escaped, so
/// `,"forkedFrom":` only matches a key, and the one closing brace left
/// after the record's object makes it a member of the entry itself.
fn forked_from_at_end(tail: &str) -> Option<String> {
    const KEY: &str = ",\"forkedFrom\":";
    let at = tail.rfind(KEY)?;
    let record = marspot_json::parse(tail[at + KEY.len()..].strip_suffix('}')?).ok()?;
    record.str_at("sessionId").map(str::to_string)
}
