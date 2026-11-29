//! The panes the user asked to be kept open: each row names a
//! directory, an agent and, optionally, its account and model, and the
//! session the pane runs as now.  The shell opens a kept pane that is
//! gone and starts its agent in it; closing the pane in the app takes
//! its row away (`forget_sid`, called where a session is closed).
//!
//! The file `kept-panes.tsv` in the state directory, one row per pane:
//! `name<TAB>cwd<TAB>agent<TAB>profile<TAB>model<TAB>sid`, an empty
//! column for what is not set.  It is what the user set, replaced whole
//! under `kept-panes.lock`; a row that does not read is skipped.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Rows at most: each is a top pane with an agent running in it.
pub const CAP: usize = 16;

pub const AGENTS: [&str; 4] = ["claude", "codex", "gemini", "kimi"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The name the pane is given when it is opened again.
    pub name: Option<String>,
    pub cwd: String,
    pub agent: String,
    /// None: the account is picked as for a helper.
    pub profile: Option<u8>,
    pub model: Option<String>,
    /// The session the pane runs as; None until one is opened.
    pub sid: Option<u64>,
}

/// A model name that goes on a command line as one word.
pub fn model_ok(m: &str) -> bool {
    !m.is_empty() && m.len() <= 64 && !m.starts_with('-') && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '/' | '[' | ']'))
}

/// Whether `k` can be written and acted on; the reason when not.
pub fn check(k: &Kept) -> Result<(), String> {
    if let Some(n) = &k.name {
        crate::pane_names::check(n)?;
    }
    if !k.cwd.starts_with('/') || k.cwd.contains(['\t', '\n', '\r']) {
        return Err("the directory is an absolute path on one line".into());
    }
    if !AGENTS.contains(&k.agent.as_str()) {
        return Err(format!("the agent is one of {}", AGENTS.join(", ")));
    }
    if k.model.as_deref().is_some_and(|m| !model_ok(m)) {
        return Err("the model is one word of letters, digits and - . _ / [ ]".into());
    }
    Ok(())
}

fn file() -> PathBuf {
    crate::paths::state_root().join("kept-panes.tsv")
}

fn encode(rows: &[Kept]) -> String {
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    rows.iter()
        .map(|k| format!("{}\t{}\t{}\t{}\t{}\t{}\n", o(&k.name), k.cwd, k.agent, k.profile.map_or(String::new(), |p| p.to_string()), o(&k.model), k.sid.map_or(String::new(), |s| s.to_string())))
        .collect()
}

/// An empty column is `Some(None)`; one that does not read, `None`.
fn opt<T: std::str::FromStr>(v: &str) -> Option<Option<T>> {
    if v.is_empty() { Some(None) } else { v.parse().ok().map(Some) }
}

fn decode(text: &str) -> Vec<Kept> {
    let mut rows: Vec<Kept> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 6 {
            continue;
        }
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        let (Some(profile), Some(sid)) = (opt::<u8>(f[3]), opt::<u64>(f[5])) else { continue };
        let k = Kept { name: some(f[0]), cwd: f[1].into(), agent: f[2].into(), profile, model: some(f[4]), sid };
        let twice = rows.iter().any(|r| k.sid.is_some() && r.sid == k.sid);
        if check(&k).is_ok() && !twice && rows.len() < CAP {
            rows.push(k);
        }
    }
    rows
}

pub fn read() -> Vec<Kept> {
    read_in(&file())
}

fn read_in(path: &Path) -> Vec<Kept> {
    decode(&fs::read_to_string(path).unwrap_or_default())
}

/// Change the rows under the lock and write them back when `f` says
/// they changed; what `f` returned.
pub fn update<T>(f: impl FnOnce(&mut Vec<Kept>) -> io::Result<(bool, T)>) -> io::Result<T> {
    update_in(&file(), f)
}

fn update_in<T>(path: &Path, f: impl FnOnce(&mut Vec<Kept>) -> io::Result<(bool, T)>) -> io::Result<T> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let _lock = crate::pane_code::lock_file(&path.with_extension("lock"))?;
    let mut rows = read_in(path);
    let (changed, out) = f(&mut rows)?;
    if changed {
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, encode(&rows))?;
        fs::rename(&tmp, path)?;
    }
    Ok(out)
}

/// Put `k` in place of the row for the same pane (by session, else by
/// name), or add it within [`CAP`].
pub fn keep(k: Kept) -> io::Result<()> {
    check(&k).map_err(io::Error::other)?;
    update(|rows| put(rows, k).map(|()| (true, ())))
}

/// A name is one pane's: another pane kept under it is a clash, refused
/// rather than taken over.
fn put(rows: &mut Vec<Kept>, k: Kept) -> io::Result<()> {
    let same = |r: &Kept| k.sid.is_some() && r.sid == k.sid;
    if let Some(n) = &k.name
        && let Some(other) = rows.iter().find(|r| r.name.as_ref() == Some(n) && !same(r))
    {
        let who = other.sid.map_or_else(|| "a pane that is gone".to_string(), |s| format!("pane {s}"));
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{who} is kept under the name {n:?} already: take it out first (`pane keep --off {n}`)")));
    }
    match rows.iter().position(same) {
        Some(i) => rows[i] = k,
        None if rows.len() >= CAP => return Err(io::Error::new(io::ErrorKind::QuotaExceeded, format!("{CAP} panes are kept already"))),
        None => rows.push(k),
    }
    Ok(())
}

/// Take away the row of the pane running as session `sid`; whether
/// there was one.  The file is not touched when there is none.
pub fn forget_sid(sid: u64) -> io::Result<bool> {
    if !read().iter().any(|r| r.sid == Some(sid)) {
        return Ok(false);
    }
    SIDS.lock().unwrap().take();
    update(|rows| {
        let before = rows.len();
        rows.retain(|r| r.sid != Some(sid));
        let gone = rows.len() != before;
        Ok((gone, gone))
    })
}

type Sig = (SystemTime, u64, u64);

/// The kept sessions as this process last read them, for a look that
/// touches no file (the core, deciding whether a close asks first).
static SIDS: Mutex<Option<(PathBuf, Option<Sig>, Vec<u64>)>> = Mutex::new(None);

fn sig_of(path: &Path) -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}

/// Read the file again if it changed since it was last read; true when
/// the kept sessions changed.  One `stat` when it did not.
pub fn refresh() -> bool {
    let path = file();
    let sig = sig_of(&path);
    let mut t = SIDS.lock().unwrap();
    if t.as_ref().is_some_and(|(p, s, _)| *p == path && *s == sig) {
        return false;
    }
    let sids: Vec<u64> = read_in(&path).iter().filter_map(|k| k.sid).collect();
    let changed = t.as_ref().is_none_or(|(_, _, was)| *was != sids);
    *t = Some((path, sig, sids));
    changed
}

/// Whether session `sid` was kept as last read; touches no file.
pub fn known(sid: u64) -> bool {
    SIDS.lock().unwrap().as_ref().is_some_and(|(_, _, sids)| sids.contains(&sid))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("marspot-kept-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("kept-panes.tsv")
    }

    fn kept(name: &str, sid: u64) -> Kept {
        Kept { name: Some(name.into()), cwd: format!("/w/{name}"), agent: "claude".into(), profile: Some(2), model: Some("claude-fable-5-2".into()), sid: Some(sid) }
    }

    #[test]
    fn rows_are_written_read_back_replaced_and_capped() {
        let path = file("rw");
        update_in(&path, |rows| put(rows, kept("cto", 7)).map(|()| (true, ()))).unwrap();
        let bare = Kept { name: None, cwd: "/w/x".into(), agent: "kimi".into(), profile: None, model: None, sid: None };
        update_in(&path, |rows| put(rows, bare.clone()).map(|()| (true, ()))).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "cto\t/w/cto\tclaude\t2\tclaude-fable-5-2\t7\n\t/w/x\tkimi\t\t\t\n");
        assert_eq!(read_in(&path), vec![kept("cto", 7), bare]);
        // the same pane again replaces its row
        let moved = Kept { cwd: "/w/elsewhere".into(), ..kept("cto", 7) };
        update_in(&path, |rows| put(rows, moved.clone()).map(|()| (true, ()))).unwrap();
        assert_eq!(read_in(&path)[0], moved);
        let full = update_in(&path, |rows| {
            for i in 0..CAP as u64 {
                let _ = put(rows, kept(&format!("p{i}"), 100 + i));
            }
            Ok((true, rows.len()))
        })
        .unwrap();
        assert_eq!(full, CAP);
        let over = update_in(&path, |rows| put(rows, kept("one-more", 999)).map(|()| (true, ())));
        assert!(over.is_err(), "past the cap");
    }

    #[test]
    fn rows_that_do_not_read_are_skipped() {
        let path = file("bad");
        let text = "cto\t/w/cto\tclaude\t2\t\t7\nx\trelative\tclaude\t\t\t\nx\t/w\tvim\t\t\t\nx\t/w\tcodex\t300\t\t\nx\t/w\tcodex\t\t-rf\t\n\t/w/y\tcodex\t\t\t7\nshort\n";
        fs::write(&path, text).unwrap();
        let rows = read_in(&path);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].name.as_deref(), Some("cto"));
    }

    #[test]
    fn a_closed_pane_takes_its_row_away() {
        let _sandbox = crate::test_env::sandbox_state_dir();
        keep(kept("cto", 41)).unwrap();
        keep(kept("cfo", 42)).unwrap();
        assert!(forget_sid(41).unwrap());
        assert!(!forget_sid(41).unwrap());
        assert_eq!(read().iter().map(|r| r.sid).collect::<Vec<_>>(), vec![Some(42)]);
        assert!(keep(Kept { agent: "vim".into(), ..kept("x", 1) }).is_err());
    }

    #[test]
    fn a_name_kept_for_one_pane_is_refused_for_another() {
        let path = file("clash");
        let put_in = |k: Kept| update_in(&path, |rows| put(rows, k).map(|()| (true, ())));
        put_in(kept("cto", 7)).unwrap();
        let e = put_in(kept("cto", 8)).unwrap_err().to_string();
        assert!(e.contains("pane 7") && e.contains("\"cto\""), "{e}");
        assert_eq!(read_in(&path), vec![kept("cto", 7)], "the first pane stays kept");
        // the same pane under its name again is no clash
        put_in(Kept { model: None, ..kept("cto", 7) }).unwrap();
        // two panes with no name in one directory are two rows
        let bare = |sid| Kept { name: None, cwd: "/w/x".into(), agent: "codex".into(), profile: None, model: None, sid: Some(sid) };
        put_in(bare(20)).unwrap();
        put_in(bare(21)).unwrap();
        assert_eq!(read_in(&path).len(), 3);
    }

    #[test]
    fn the_kept_sessions_are_known_from_memory_until_the_file_changes() {
        let _sandbox = crate::test_env::sandbox_state_dir();
        refresh();
        assert!(!known(51));
        keep(kept("cto", 51)).unwrap();
        assert!(!known(51), "not read yet");
        assert!(refresh());
        assert!(known(51));
        assert!(!refresh(), "unchanged");
        forget_sid(51).unwrap();
        assert!(!known(51), "a forget in this process is known at once");
    }
}
