//! A pane opened again for one that is gone takes the gone pane's code
//! back, so that what agents call it stays the same; and a process that
//! keeps codes in memory learns of such a move.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use super::{code_in, entropy, lock_file, now_secs, read, read_rows, seen, write_rows, PRUNE_GRACE};

/// Give pane `sid` the code `want` unless a pane that still runs holds
/// it; the code `sid` has afterwards (a new one, or the one it had, when
/// `want` is held).  A row of a session that is closed, or whose session
/// process is not running, holds nothing: the pane opened again stands
/// for it.  A row with no session entry yet holds its code while it is
/// younger than the prune grace: its pane was just opened and its
/// session process has not written the entry.
pub fn claim(sid: u64, want: u16) -> io::Result<u16> {
    use crate::session_registry as reg;
    let path = crate::paths::state_root().join("pane-codes");
    let held = |s: u64, young: bool| {
        !reg::is_closed(s)
            && match reg::read_session_entry(s) {
                Ok(e) => reg::pid_is_live_session(e.pid),
                Err(_) => young,
            }
    };
    let code = claim_in(&path, sid, want, held)?;
    seen().lock().unwrap().insert(sid, code);
    Ok(code)
}

/// `held(holder, young)`: whether the pane holding `want` keeps it,
/// `young` when its row was written within the prune grace.
pub(super) fn claim_in(path: &Path, sid: u64, want: u16, held: impl Fn(u64, bool) -> bool) -> io::Result<u16> {
    if !(super::FIRST..=super::LAST).contains(&want) {
        return code_in(path, sid, PRUNE_GRACE, crate::session_registry::list_session_dir_ids, entropy);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let lock = lock_file(&path.with_extension("lock"))?;
    let mut rows = read_rows(path);
    let now = now_secs();
    let holder = rows.iter().find(|r| r.1 == want).map(|r| (r.0, r.2.is_some_and(|t| now.saturating_sub(t) < PRUNE_GRACE.as_secs())));
    if holder.is_some_and(|(s, _)| s == sid) {
        return Ok(want);
    }
    if holder.is_some_and(|(s, young)| held(s, young)) {
        drop(lock);
        return code_in(path, sid, PRUNE_GRACE, Vec::new, entropy);
    }
    rows.retain(|r| r.0 != sid && r.1 != want);
    rows.push((sid, want, Some(now)));
    write_rows(path, &rows)?;
    Ok(want)
}

type Sig = (SystemTime, u64, u64);

static SIG: Mutex<Option<Sig>> = Mutex::new(None);

fn sig_of(path: &Path) -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}

/// Read the file again if it changed since the last call, and take the
/// code it now gives every pane this process knows a code of; true when
/// one changed.  One `stat` when the file did not change.
pub fn refresh() -> bool {
    let path = crate::paths::state_root().join("pane-codes");
    let sig = sig_of(&path);
    {
        let mut last = SIG.lock().unwrap();
        if *last == sig {
            return false;
        }
        *last = sig;
    }
    let rows = read(&path);
    let mut known = seen().lock().unwrap();
    let mut changed = false;
    for (sid, code) in known.iter_mut() {
        if let Some((_, now)) = rows.iter().find(|(s, _)| s == sid)
            && now != code
        {
            *code = *now;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("marspot-pane-claim-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("pane-codes")
    }

    #[test]
    fn a_pane_opened_again_takes_back_a_code_no_open_pane_holds() {
        let path = file("back");
        // pane 7 is gone; 20 is opened for it and got a code of its own first
        fs::write(&path, "7\t4242\n8\t1111\n20\t3000\n").unwrap();
        assert_eq!(claim_in(&path, 20, 4242, |s, _| [8, 20].contains(&s)).unwrap(), 4242);
        assert_eq!(read(&path), vec![(8, 1111), (20, 4242)], "the gone pane's row and the new pane's first code are dropped");
        assert_eq!(claim_in(&path, 20, 4242, |s, _| [8, 20].contains(&s)).unwrap(), 4242, "asked again: no change");
    }

    #[test]
    fn a_code_an_open_pane_holds_is_not_taken() {
        let path = file("held");
        fs::write(&path, "8\t1111\n").unwrap();
        let got = claim_in(&path, 21, 1111, |s, _| [8, 21].contains(&s)).unwrap();
        assert_ne!(got, 1111);
        assert_eq!(read(&path), vec![(8, 1111), (21, got)]);
        // a pane that has a code keeps it when the one asked for is held
        assert_eq!(claim_in(&path, 21, 1111, |s, _| [8, 21].contains(&s)).unwrap(), got);
    }

    /// A pane just opened has its code before its session entry exists;
    /// within the grace its row is young and the code stays its own.
    #[test]
    fn a_code_of_a_pane_opened_a_moment_ago_is_not_taken() {
        let path = file("young");
        let now = now_secs();
        fs::write(&path, format!("30\t5151\t{now}\n31\t6161\t{}\n", now - PRUNE_GRACE.as_secs() - 1)).unwrap();
        // what claim decides for a row with no session entry: young holds
        let no_entry = |_: u64, young: bool| young;
        let got = claim_in(&path, 40, 5151, no_entry).unwrap();
        assert_ne!(got, 5151, "the young holder keeps its code");
        assert_eq!(claim_in(&path, 41, 6161, no_entry).unwrap(), 6161, "a row past the grace with no entry holds nothing");
        let rows = read(&path);
        assert!(rows.contains(&(30, 5151)) && rows.contains(&(40, got)) && rows.contains(&(41, 6161)) && !rows.iter().any(|r| r.0 == 31), "{rows:?}");
    }
}
