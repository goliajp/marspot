//! The panes the user asked to be kept open: each row names a
//! directory, an agent and, optionally, its account and model, and the
//! session the pane runs as now.  The shell opens a kept pane that is
//! gone and starts its agent in it; closing the pane in the app takes
//! its row away (`forget_sid`, called where a session is closed).
//!
//! The file `kept-panes.tsv` in the state directory, one row per pane:
//! `name<TAB>cwd<TAB>agent<TAB>profile<TAB>model<TAB>sid`, an empty
//! column for what is not set, and under it, when any is set, its
//! extension line (`kept_extra`).  It is what the user set, replaced
//! whole under `kept-panes.lock`; a row that does not read is skipped.
//!
//! `kept-panes-pending.tsv`: a pane opened again for a row whose new
//! session could not be written into the rows yet (the lock was held),
//! as `sid<TAB>` and the row.  That pane is kept as the row is: a close
//! of it asks first and takes the row away.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

#[path = "kept_extra.rs"]
mod extra;
pub use extra::Extra;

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
    pub extra: Extra,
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

/// The six columns of `k`, newline included.
fn row_line(k: &Kept) -> String {
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    format!("{}\t{}\t{}\t{}\t{}\t{}\n", o(&k.name), k.cwd, k.agent, k.profile.map_or(String::new(), |p| p.to_string()), o(&k.model), k.sid.map_or(String::new(), |s| s.to_string()))
}

fn encode(rows: &[Kept]) -> String {
    rows.iter().map(|k| row_line(k) + &k.extra.line()).collect()
}

/// An empty column is `Some(None)`; one that does not read, `None`.
fn opt<T: std::str::FromStr>(v: &str) -> Option<Option<T>> {
    if v.is_empty() { Some(None) } else { v.parse().ok().map(Some) }
}

fn decode(text: &str) -> Vec<Kept> {
    let mut rows: Vec<Kept> = Vec::new();
    // whether the line before was a row taken: an extension belongs to it
    let mut taken = false;
    for line in text.lines() {
        if let Some(e) = extra::of_line(line) {
            if let Some(last) = rows.last_mut().filter(|_| taken) {
                last.extra = e;
            }
            taken = false;
            continue;
        }
        taken = false;
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 6 {
            continue;
        }
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        let (Some(profile), Some(sid)) = (opt::<u8>(f[3]), opt::<u64>(f[5])) else { continue };
        let k = Kept { name: some(f[0]), cwd: f[1].into(), agent: f[2].into(), profile, model: some(f[4]), sid, extra: Extra::default() };
        let twice = rows.iter().any(|r| k.sid.is_some() && r.sid == k.sid);
        if check(&k).is_ok() && !twice && rows.len() < CAP {
            rows.push(k);
            taken = true;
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

/// Take away the row of the pane running as session `sid`, also when
/// that pane was opened again for the row and its bind is not written
/// yet; whether there was one.  The file is not touched when there is
/// none.
pub fn forget_sid(sid: u64) -> io::Result<bool> {
    let opened_for: Vec<Kept> = read_pending().into_iter().filter(|(_, s)| *s == sid).map(|(k, _)| k).collect();
    let hit = |r: &Kept| r.sid == Some(sid) || opened_for.iter().any(|p| same_row(p, r));
    if !read().iter().any(hit) {
        return Ok(false);
    }
    SIDS.lock().unwrap().take();
    update(|rows| {
        let before = rows.len();
        rows.retain(|r| !hit(r));
        let gone = rows.len() != before;
        Ok((gone, gone))
    })
}

/// Whether `a` and `b` are one row: the same session, or for a row
/// written with none the same name, directory and agent.
pub fn same_row(a: &Kept, b: &Kept) -> bool {
    match a.sid {
        Some(s) => b.sid == Some(s),
        None => b.sid.is_none() && a.name == b.name && a.cwd == b.cwd && a.agent == b.agent,
    }
}

fn pending_file() -> PathBuf {
    crate::paths::state_root().join("kept-panes-pending.tsv")
}

/// The panes opened again for a row whose bind is not written yet: the
/// row as `kept-panes.tsv` has it, and the new pane's session.  Only
/// the keeper writes it, whole; an empty list removes the file.
pub fn write_pending(binds: &[(Kept, u64)]) -> io::Result<()> {
    let path = pending_file();
    if binds.is_empty() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let text: String = binds.iter().take(CAP).map(|(k, s)| format!("{s}\t{}", row_line(k))).collect();
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)
}

pub fn read_pending() -> Vec<(Kept, u64)> {
    let text = fs::read_to_string(pending_file()).unwrap_or_default();
    let mut out = Vec::new();
    for line in text.lines().take(CAP) {
        let Some((sid, row)) = line.split_once('\t') else { continue };
        let (Ok(sid), Some(k)) = (sid.parse(), decode(row).pop()) else { continue };
        out.push((k, sid));
    }
    out
}

type Sig = (SystemTime, u64, u64);

/// The kept sessions as this process last read them, for a look that
/// touches no file (the core, deciding whether a close asks first):
/// the file, the two files' signatures, the sessions.
type Sids = (PathBuf, [Option<Sig>; 2], Vec<u64>);
static SIDS: Mutex<Option<Sids>> = Mutex::new(None);

fn sig_of(path: &Path) -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}

/// Read the files again if they changed since they were last read;
/// true when the kept sessions changed.  Two `stat`s when they did not.
/// A pane opened again for a row whose bind is not written is kept.
pub fn refresh() -> bool {
    let path = file();
    let sig = [sig_of(&path), sig_of(&pending_file())];
    let mut t = SIDS.lock().unwrap();
    if t.as_ref().is_some_and(|(p, s, _)| *p == path && *s == sig) {
        return false;
    }
    let rows = read_in(&path);
    let mut sids: Vec<u64> = rows.iter().filter_map(|k| k.sid).collect();
    sids.extend(read_pending().into_iter().filter(|(k, _)| rows.iter().any(|r| same_row(k, r))).map(|(_, s)| s));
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
        Kept { name: Some(name.into()), cwd: format!("/w/{name}"), agent: "claude".into(), profile: Some(2), model: Some("claude-fable-5-2".into()), sid: Some(sid), extra: Default::default() }
    }

    #[test]
    fn rows_are_written_read_back_replaced_and_capped() {
        let path = file("rw");
        update_in(&path, |rows| put(rows, kept("cto", 7)).map(|()| (true, ()))).unwrap();
        let bare = Kept { name: None, cwd: "/w/x".into(), agent: "kimi".into(), profile: None, model: None, sid: None, extra: Default::default() };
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

    /// A row's extension reads back under it; a reader of six columns, as
    /// older builds are, reads the same rows; a file without extensions
    /// reads as before.
    #[test]
    fn extensions_read_back_and_older_readers_read_the_same_rows() {
        let path = file("ext");
        let mut cto = kept("cto", 7);
        cto.extra = Extra { code: Some(4321), shadow: true, parent: Some(3), trust_dir: true, starter: Some(3) };
        let cfo = kept("cfo", 8);
        update_in(&path, |rows| {
            rows.extend([cto.clone(), cfo.clone()]);
            Ok((true, ()))
        })
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert_eq!(read_in(&path), vec![cto.clone(), cfo.clone()]);
        let six: Vec<&str> = text.lines().filter(|l| l.split('\t').count() == 6).collect();
        assert_eq!(six.len(), 2, "an older reader sees both rows and skips the extension");
        let old: String = six.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, old).unwrap();
        assert_eq!(read_in(&path), vec![Kept { extra: Extra::default(), ..cto }, cfo], "an old file reads with nothing extra");
        // an extension under a row that does not read belongs to no row
        fs::write(&path, "x\trelative\tclaude\t\t\t\n@\tcode=1234\ncfo\t/w/cfo\tclaude\t\t\t8\n").unwrap();
        assert_eq!(read_in(&path)[0].extra, Extra::default());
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
        let bare = |sid| Kept { name: None, cwd: "/w/x".into(), agent: "codex".into(), profile: None, model: None, sid: Some(sid), extra: Default::default() };
        put_in(bare(20)).unwrap();
        put_in(bare(21)).unwrap();
        assert_eq!(read_in(&path).len(), 3);
    }

    #[test]
    fn a_pane_opened_again_whose_bind_is_pending_is_kept_and_closing_it_takes_the_row_away() {
        let _sandbox = crate::test_env::sandbox_state_dir();
        keep(kept("cto", 61)).unwrap();
        keep(kept("cfo", 62)).unwrap();
        let bare = Kept { name: None, cwd: "/w/x".into(), agent: "kimi".into(), profile: None, model: None, sid: None, extra: Default::default() };
        keep(bare.clone()).unwrap();
        write_pending(&[(kept("cto", 61), 610), (bare, 630)]).unwrap();
        assert_eq!(read_pending().iter().map(|(_, s)| *s).collect::<Vec<_>>(), vec![610, 630]);
        refresh();
        assert!(known(610) && known(630) && known(62));
        assert!(!forget_sid(611).unwrap(), "no row for a pane opened for nothing");
        assert!(forget_sid(610).unwrap(), "the row the pane was opened for goes");
        assert!(forget_sid(630).unwrap(), "also a row written with no session");
        assert_eq!(read().iter().map(|r| r.sid).collect::<Vec<_>>(), vec![Some(62)]);
        refresh();
        assert!(!known(610), "a pending pane whose row is gone is not kept");
        write_pending(&[]).unwrap();
        assert!(read_pending().is_empty() && !pending_file().exists());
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
