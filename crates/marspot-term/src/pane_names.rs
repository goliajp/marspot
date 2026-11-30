//! A pane's explicit name: given over the control socket, bound to its
//! session id as its code is, and kept for as long as that session
//! exists, through updates and restarts.  A pane without one is named
//! by its directory.
//!
//! The file `pane-names` in the state directory holds one
//! `sid<TAB>name` line per named pane, replaced whole under the lock
//! file `pane-names.lock`.  A line that does not read as that is
//! skipped, so a build that cannot read a name shows the directory's.
//!
//! The writer keeps its table in memory; another process (the core,
//! drawing names) calls [`refresh`] where it already looks at its
//! panes, never while drawing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

pub const MAX_LEN: usize = 32;

/// Words a target already means something else as, or that read as an
/// agent in front of a name (`claude:spg`).
const RESERVED: [&str; 6] = ["claude", "codex", "gemini", "kimi", "self", "external"];

/// Rows kept at most; rows of sessions that are gone are dropped first.
/// Far above the session cap.
pub const ROWS_CAP: usize = 256;

/// As in `pane_code`: a pane named as it opens may have no session
/// directory yet.
const PRUNE_GRACE: Duration = Duration::from_secs(10);

/// Whether `name` may be a pane's name; the reason when not.
pub fn check(name: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if name.is_empty() || name.len() > MAX_LEN || !name.chars().all(allowed) {
        return Err(format!("a pane name is 1 to {MAX_LEN} of the letters, digits, `.`, `_` and `-`"));
    }
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err("a pane name starts with a letter or a digit".into());
    }
    // a bare number is a session id
    if name.chars().all(|c| c.is_ascii_digit()) {
        return Err("a pane name is not only digits: a number names a session id".into());
    }
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name)) {
        return Err(format!("`{name}` is taken: a pane name is none of {}", RESERVED.join(", ")));
    }
    Ok(())
}

type Sig = (SystemTime, u64, u64);

struct Loaded {
    path: PathBuf,
    sig: Option<Sig>,
    rows: Vec<(u64, String)>,
}

static TABLE: Mutex<Option<Loaded>> = Mutex::new(None);

fn file() -> PathBuf {
    crate::paths::state_root().join("pane-names")
}

fn sig_of(path: &Path) -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}

/// The rows that read as `sid<TAB>name`; of two rows for one sid, the
/// first.
fn read(path: &Path) -> Vec<(u64, String)> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut rows: Vec<(u64, String)> = Vec::new();
    for line in text.lines() {
        let mut cols = line.split('\t');
        let (Some(Ok(sid)), Some(name)) = (cols.next().map(str::parse::<u64>), cols.next()) else { continue };
        if check(name).is_ok() && !rows.iter().any(|(s, _)| *s == sid) && rows.len() < ROWS_CAP {
            rows.push((sid, name.to_string()));
        }
    }
    rows
}

/// Read the file again if it changed since it was last read; true when
/// a name changed.  One `stat` when it did not.
pub fn refresh() -> bool {
    let path = file();
    let sig = sig_of(&path);
    let mut t = TABLE.lock().unwrap();
    if t.as_ref().is_some_and(|l| l.path == path && l.sig == sig) {
        return false;
    }
    let rows = read(&path);
    let changed = t.as_ref().is_none_or(|l| l.rows != rows);
    *t = Some(Loaded { path, sig, rows });
    changed
}

/// Pane `sid`'s explicit name as last read; touches no file.
pub fn known(sid: u64) -> Option<String> {
    let t = TABLE.lock().unwrap();
    t.as_ref()?.rows.iter().find(|(s, _)| *s == sid).map(|(_, n)| n.clone())
}

/// The panes named `name` of their own, the file read again if it changed.
pub fn sids_named(name: &str) -> Vec<u64> {
    refresh();
    let t = TABLE.lock().unwrap();
    t.as_ref().map_or_else(Vec::new, |l| l.rows.iter().filter(|(_, n)| n == name).map(|(s, _)| *s).collect())
}

/// Pane `sid`'s explicit name, the file read first if this process has
/// not read it yet (or the state root moved).
pub fn name_of(sid: u64) -> Option<String> {
    let loaded = TABLE.lock().unwrap().as_ref().is_some_and(|l| l.path == file());
    if !loaded {
        refresh();
    }
    known(sid)
}

/// Give pane `sid` the name `name`, or take its name away (`None`).
pub fn set(sid: u64, name: Option<&str>) -> io::Result<()> {
    let path = file();
    let rows = set_in(&path, sid, name, PRUNE_GRACE, crate::session_registry::list_session_dir_ids)?;
    *TABLE.lock().unwrap() = Some(Loaded { sig: sig_of(&path), path, rows });
    Ok(())
}

fn set_in(path: &Path, sid: u64, name: Option<&str>, grace: Duration, live: impl FnOnce() -> Vec<u64>) -> io::Result<Vec<(u64, String)>> {
    if let Some(n) = name {
        check(n).map_err(io::Error::other)?;
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let _lock = crate::pane_code::lock_file(&path.with_extension("lock"))?;
    let mut rows = read(path);
    let settled = fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= grace));
    if settled {
        let live = live();
        rows.retain(|(s, _)| *s == sid || live.contains(s));
    }
    rows.retain(|(s, _)| *s != sid);
    if let Some(n) = name {
        if rows.len() >= ROWS_CAP {
            return Err(io::Error::other(format!("{ROWS_CAP} panes are named already")));
        }
        rows.push((sid, n.to_string()));
    }
    let text: String = rows.iter().map(|(s, n)| format!("{s}\t{n}\n")).collect();
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("marspot-pane-names-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("pane-names")
    }

    #[test]
    fn only_plain_short_names_that_mean_nothing_else_are_taken() {
        for ok in ["cto", "CTO-2", "legal.v2", "a", "x_y", "3d", &"n".repeat(MAX_LEN)] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
        for bad in ["", "two words", "spg#3381", "w(1,1,1)", "-x", ".hidden", "4145", "claude", "Self", "external", "日本", &"n".repeat(MAX_LEN + 1)] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_name_is_set_replaced_and_cleared_and_survives_a_reread() {
        let path = file("set");
        let none = Vec::new;
        set_in(&path, 7, Some("cto"), PRUNE_GRACE, none).unwrap();
        set_in(&path, 8, Some("finance"), PRUNE_GRACE, none).unwrap();
        set_in(&path, 7, Some("cfo"), PRUNE_GRACE, none).unwrap();
        assert_eq!(read(&path), vec![(8, "finance".into()), (7, "cfo".into())]);
        set_in(&path, 8, None, PRUNE_GRACE, none).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "7\tcfo\n");
        assert!(set_in(&path, 9, Some("kimi"), PRUNE_GRACE, none).is_err());
        assert_eq!(read(&path), vec![(7, "cfo".into())], "a refused name writes nothing");
    }

    #[test]
    fn a_closed_pane_loses_its_name_once_the_file_has_settled() {
        let path = file("prune");
        set_in(&path, 1, Some("one"), PRUNE_GRACE, Vec::new).unwrap();
        set_in(&path, 2, Some("two"), PRUNE_GRACE, Vec::new).unwrap();
        assert_eq!(read(&path).len(), 2, "fresh: a new pane's directory may not be there yet");
        set_in(&path, 3, Some("three"), Duration::ZERO, || vec![2]).unwrap();
        assert_eq!(read(&path), vec![(2, "two".into()), (3, "three".into())]);
    }

    #[test]
    fn lines_that_do_not_read_are_skipped() {
        let path = file("garbled");
        fs::write(&path, "junk\n5\tclaude\n6\tok\tlater\n6\tagain\nx\tbad\n7\tsp ace\n").unwrap();
        assert_eq!(read(&path), vec![(6, "ok".into())]);
    }
}
