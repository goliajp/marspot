//! A pane's four-digit identity code: bound to its session id, kept
//! for as long as that session exists, never shared by two panes.
//!
//! The file `pane-codes` in the state directory holds one
//! `sid<TAB>code<TAB>written` line per pane, `written` in seconds since
//! the epoch (older builds wrote no third column).  A line whose first
//! two columns do not read is skipped, and anything after the third
//! column is ignored.

use crate::id_hash::IdMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const FIRST: u16 = 1000;
pub const LAST: u16 = 9999;
const CODES: usize = (LAST - FIRST + 1) as usize;

/// Holders read a small file, list a directory and rename; this is far
/// above that, and the caller may be a main loop.
const LOCK_TIMEOUT: Duration = Duration::from_millis(500);

/// Nothing is pruned while the file was written this recently: a new
/// pane's session directory is made by its own process a moment after
/// the pane gets its code, and until then the code looks unowned.
const PRUNE_GRACE: Duration = Duration::from_secs(10);

#[path = "pane_code_claim.rs"]
mod claim;
pub use claim::{claim, refresh};

fn seen() -> &'static Mutex<IdMap<u64, u16>> {
    static SEEN: OnceLock<Mutex<IdMap<u64, u16>>> = OnceLock::new();
    SEEN.get_or_init(Mutex::default)
}

/// The code of pane `sid`, allocated on first ask.
pub fn code_for(sid: u64) -> io::Result<u16> {
    if let Some(code) = known(sid) {
        return Ok(code);
    }
    let path = crate::paths::state_root().join("pane-codes");
    let code = code_in(&path, sid, PRUNE_GRACE, crate::session_registry::list_session_dir_ids, entropy)?;
    seen().lock().unwrap().insert(sid, code);
    Ok(code)
}

/// The code of pane `sid` if this process has asked for it before; no
/// file is touched, for a caller that must not wait, such as drawing.
pub fn known(sid: u64) -> Option<u16> {
    seen().lock().unwrap().get(&sid).copied()
}

fn code_in(path: &Path, sid: u64, grace: Duration, live: impl FnOnce() -> Vec<u64>, rand: impl FnOnce() -> u64) -> io::Result<u16> {
    let known = |rows: &[Row]| rows.iter().find(|r| r.0 == sid).map(|r| r.1);
    if let Some(code) = known(&read_rows(path)) {
        return Ok(code);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // a file of its own: the table is replaced by rename, and a lock
    // on the replaced file would guard nothing
    let _lock = lock_file(&path.with_extension("lock"))?;
    let mut rows = read_rows(path);
    if let Some(code) = known(&rows) {
        return Ok(code);
    }
    let settled = fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= grace));
    if settled {
        let live = live();
        rows.retain(|r| live.contains(&r.0));
    }
    let used: Vec<u16> = rows.iter().map(|r| r.1).collect();
    let code = pick(&used, rand()).ok_or_else(|| io::Error::other("every pane code is taken"))?;
    rows.push((sid, code, Some(now_secs())));
    write_rows(path, &rows)?;
    Ok(code)
}

/// A row: sid, code, and when it was written in seconds since the epoch
/// (None for a row of an older build, which wrote no time).
type Row = (u64, u16, Option<u64>);

/// The rows that read as `sid<TAB>code`; of two rows with one sid or
/// one code, the first.
fn read(path: &Path) -> Vec<(u64, u16)> {
    read_rows(path).into_iter().map(|(s, c, _)| (s, c)).collect()
}

/// [`read`] with each row's time, when its third column has one.
fn read_rows(path: &Path) -> Vec<Row> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut rows: Vec<Row> = Vec::new();
    for line in text.lines() {
        let mut cols = line.split('\t');
        let (Some(sid), Some(code)) = (cols.next().and_then(|s| s.parse::<u64>().ok()), cols.next().and_then(|c| c.parse::<u16>().ok())) else {
            continue;
        };
        if (FIRST..=LAST).contains(&code) && !rows.iter().any(|r| r.0 == sid || r.1 == code) {
            rows.push((sid, code, cols.next().and_then(|t| t.parse().ok())));
        }
    }
    rows
}

fn write_rows(path: &Path, rows: &[Row]) -> io::Result<()> {
    let line = |(s, c, at): &Row| at.map_or_else(|| format!("{s}\t{c}\n"), |t| format!("{s}\t{c}\t{t}\n"));
    let text: String = rows.iter().map(line).collect();
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// One of the codes not in `used`, each equally likely for a uniform
/// `rand`; None when all are taken.
fn pick(used: &[u16], rand: u64) -> Option<u16> {
    let mut taken = [false; CODES];
    for code in used.iter().filter(|c| (FIRST..=LAST).contains(*c)) {
        taken[usize::from(code - FIRST)] = true;
    }
    let free = taken.iter().filter(|t| !**t).count();
    if free == 0 {
        return None;
    }
    let nth = (rand % free as u64) as usize;
    taken.iter().enumerate().filter(|(_, t)| !**t).nth(nth).map(|(i, _)| FIRST + i as u16)
}

/// An exclusive lock on `path`, waited for at most `LOCK_TIMEOUT`.
pub(crate) fn lock_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    let deadline = Instant::now() + LOCK_TIMEOUT;
    loop {
        // SAFETY: `file` is an open descriptor; the lock goes when it closes
        if unsafe { marspot_sys::flock(file.as_raw_fd(), marspot_sys::LOCK_EX | marspot_sys::LOCK_NB) } == 0 {
            return Ok(file);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::WouldBlock {
            return Err(err);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{} is held", path.display())));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn entropy() -> u64 {
    let mut b = [0u8; 8];
    // SAFETY: a valid 8-byte buffer; getentropy only fails for a bad
    // pointer or more than 256 bytes
    let rc = unsafe { marspot_sys::getentropy(b.as_mut_ptr().cast(), b.len()) };
    assert_eq!(rc, 0, "getentropy failed");
    u64::from_ne_bytes(b)
}

#[cfg(test)]
#[path = "pane_code_tests.rs"]
mod tests;
