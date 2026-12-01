//! The day budget of an event log directory.
//!
//! A day's file holds at most `SOFT` bytes of everything.  Past it the
//! kinds in `DROPPABLE` (the plan digest, the dry-run record of a
//! refused new pane and the main thread's gate answers, which nothing
//! reads back; `would_move` is not one: a dry run rebuilds its move caps
//! from it) are no longer written that
//! day; every other kind is a fact some reader rebuilds from and goes
//! on up to `HARD`, past which nothing is written; a kind dropped once
//! is dropped for the rest of that day.  A kind's first drop of a day
//! appends one `dropped` line, `kind=<k> lines=<n> bytes=<n>` with fixed-width
//! digits, and each later drop of it raises the counts in that line in
//! place, so the counts are on disk at every drop.
//!
//! The counts are kept in memory for every log on a directory in this
//! process, so the several logs that append to one directory share a
//! day; the file's length is taken from the open file at each append,
//! so another process's lines count too.  The first append of a day
//! scans that day's file once to rebuild the per-kind counts, and
//! deletes the day files older than `KEEP_DAYS`.

use std::fs::{self, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::allocation_events::prune_days;

/// Bytes of a day past which the droppable kinds are not written.
pub(super) const SOFT: u64 = 1 << 20;
/// Bytes of a day past which nothing is written.
pub(super) const HARD: u64 = 4 << 20;
/// The kinds dropped past `SOFT`.
pub(super) const DROPPABLE: [&str; 3] = ["plan", "would_refuse_new", super::alloc_gate::KIND];

/// The kind of the counter line.
pub(in crate::plugins) const DROPPED: &str = "dropped";

/// Kinds counted a day; the kinds are the code's own, far fewer.
const KINDS_CAP: usize = 64;
/// Directories with a day in memory; the shell has one per agent.
const DIRS_CAP: usize = 16;

const LINES_W: usize = 10;
const BYTES_W: usize = 12;
/// `<lines> bytes=<bytes>`, what a drop rewrites in place.
const COUNTS_LEN: usize = LINES_W + " bytes=".len() + BYTES_W;

#[derive(Debug)]
struct Kind {
    name: String,
    dropped_lines: u64,
    dropped_bytes: u64,
    /// Where the digits of today's `dropped` line for this kind start.
    count_at: Option<u64>,
}

#[derive(Debug)]
struct Day {
    dir: PathBuf,
    day: String,
    kinds: Vec<Kind>,
}

static DAYS: Mutex<Vec<Day>> = Mutex::new(Vec::new());

/// Append `line` (an event of `kind`, whole, newline included) to the
/// file `day` of `dir`, unless the day's budget drops it; whether it was
/// written.
pub(super) fn append(dir: &Path, day: &str, at: i64, agent: &str, kind: &str, line: &[u8]) -> io::Result<bool> {
    let path = dir.join(format!("{day}.tsv"));
    let mut days = DAYS.lock().unwrap_or_else(PoisonError::into_inner);
    let d = day_of(&mut days, dir, day, &path, at)?;
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    let len = f.metadata()?.len();
    let n = line.len() as u64;
    let room = if DROPPABLE.contains(&kind) { SOFT } else { HARD };
    let k = d.kind(kind);
    // a kind dropped once stays out for the rest of the day, though a
    // shorter line of it would still fit
    if len + n <= room && k.as_ref().is_none_or(|k| k.count_at.is_none()) {
        f.write_all(line)?;
        return Ok(true);
    }
    let Some(k) = k else { return Ok(false) };
    k.dropped_lines += 1;
    k.dropped_bytes += n;
    let mut counts = [0u8; COUNTS_LEN];
    write!(&mut counts[..], "{:0lw$} bytes={:0bw$}", k.dropped_lines, k.dropped_bytes, lw = LINES_W, bw = BYTES_W)?;
    match k.count_at {
        Some(at) => OpenOptions::new().write(true).open(&path)?.write_all_at(&counts, at)?,
        None => {
            let head = format!("{at}\t{agent}\t0\t{DROPPED}\t-\t-\tkind={kind} lines=");
            let mut l = Vec::with_capacity(head.len() + COUNTS_LEN + 1);
            l.extend_from_slice(head.as_bytes());
            l.extend_from_slice(&counts);
            l.push(b'\n');
            f.write_all(&l)?;
            // an append lands at the end whoever wrote last, so the offset is read back
            k.count_at = Some(f.stream_position()? - 1 - COUNTS_LEN as u64);
        }
    }
    Ok(false)
}

/// The day in memory for `dir`, made from its file when the day is new
/// to this process; a new day prunes the old files.
fn day_of<'a>(days: &'a mut Vec<Day>, dir: &Path, day: &str, path: &Path, at: i64) -> io::Result<&'a mut Day> {
    let i = match days.iter().position(|d| d.dir == dir) {
        Some(i) if days[i].day == day => i,
        found => {
            prune_days(dir, at)?;
            let fresh = Day { dir: dir.to_path_buf(), day: day.to_string(), kinds: scan(path)? };
            match found {
                Some(i) => {
                    days[i] = fresh;
                    i
                }
                None => {
                    if days.len() >= DIRS_CAP {
                        days.remove(0);
                    }
                    days.push(fresh);
                    days.len() - 1
                }
            }
        }
    };
    Ok(&mut days[i])
}

impl Day {
    fn kind(&mut self, name: &str) -> Option<&mut Kind> {
        match self.kinds.iter().position(|k| k.name == name) {
            Some(i) => Some(&mut self.kinds[i]),
            None if self.kinds.len() < KINDS_CAP => {
                self.kinds.push(Kind { name: name.to_string(), dropped_lines: 0, dropped_bytes: 0, count_at: None });
                self.kinds.last_mut()
            }
            None => None,
        }
    }
}

/// The `dropped` lines of a day's file, read once; no file is no line.
fn scan(path: &Path) -> io::Result<Vec<Kind>> {
    let text = match fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut kinds: Vec<Kind> = Vec::new();
    let mut start = 0usize;
    for line in text.split_inclusive(|b| *b == b'\n').filter(|l| l.ends_with(b"\n")) {
        if let Some((k, at)) = counter(line).filter(|_| kinds.len() < KINDS_CAP) {
            kinds.retain(|x| x.name != k.name);
            kinds.push(Kind { count_at: Some((start + at) as u64), ..k });
        }
        start += line.len();
    }
    Ok(kinds)
}

/// A `dropped` line's kind and counts, and where its digits start in it.
fn counter(line: &[u8]) -> Option<(Kind, usize)> {
    let line = std::str::from_utf8(line).ok()?;
    let mut f = line.splitn(7, '\t');
    let kind = f.nth(3)?;
    if kind != DROPPED {
        return None;
    }
    let detail = f.nth(2)?.trim_end_matches('\n');
    let name = detail.split(' ').find_map(|w| w.strip_prefix("kind="))?;
    let lines_word = detail.split(' ').find_map(|w| w.strip_prefix("lines="))?;
    let bytes_word = detail.split(' ').find_map(|w| w.strip_prefix("bytes="))?;
    if lines_word.len() != LINES_W || bytes_word.len() != BYTES_W {
        return None;
    }
    let at = line.len().checked_sub(1 + COUNTS_LEN)?;
    if !line.get(..at)?.ends_with("lines=") {
        return None;
    }
    let k = Kind { name: name.to_string(), dropped_lines: lines_word.parse().ok()?, dropped_bytes: bytes_word.parse().ok()?, count_at: None };
    Some((k, at))
}

/// What the counter lines of a day's file say, per kind: (kind, lines,
/// bytes).
#[cfg(test)]
pub(super) fn dropped_in(path: &Path) -> Vec<(String, u64, u64)> {
    scan(path).unwrap().into_iter().map(|k| (k.name, k.dropped_lines, k.dropped_bytes)).collect()
}

/// Forget every day in memory, as a new process would.
#[cfg(test)]
pub(super) fn forget() {
    DAYS.lock().unwrap_or_else(PoisonError::into_inner).clear();
}

#[cfg(test)]
#[path = "allocation_budget_tests.rs"]
mod tests;
