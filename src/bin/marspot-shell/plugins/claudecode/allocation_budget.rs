//! The day budget of an event log directory.
//!
//! Each kind has a share of a day (`SHARES`, `OTHER` for a kind not
//! named), sized at about twice the most one busy day wrote of it, so a
//! kind that suddenly writes far more than usual stops at its own share.
//! The kinds in `FACTS` have no share: a restart reads state back from
//! them, so they go on up to `HARD`.  Only the codex directory writes
//! them, and there they can crowd the others out: facts written early
//! in a day can use up `HARD`, after which every kind of that directory,
//! within its share or not, is dropped for the rest of the day.  A
//! day's file holds at most `HARD` bytes of events, past which no event
//! is written; the shares fit in it with room for `OTHER_KINDS` kinds
//! not named.  So the disk holds at most `KEEP_DAYS` whole days of
//! `HARD` each, and on top of that the `dropped` lines below, one of
//! about 90 bytes per kind dropped that day: old days go whole, never a
//! part of one.  A kind dropped once is dropped for the rest of that
//! day, and its first drop of a day appends one `dropped` line,
//! `kind=<k> lines=<n> bytes=<n>` with fixed-width digits; each later
//! drop of it raises the counts in that line in place, so the counts
//! are on disk at every drop and a reader of the day knows it is
//! incomplete and by how much.
//!
//! The counts are kept in memory for every log on a directory in this
//! process, so the several logs that append to one directory share a
//! day; the file's length is taken from the open file at each append,
//! so another process's lines count to `HARD` too, though not to a
//! kind's share.  The first append of a day scans that day's file once
//! to rebuild the per-kind bytes and counts, and deletes the day files
//! older than `KEEP_DAYS`.

use std::fs::{self, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::allocation_events::{DAY, prune_days, ymd};

/// Bytes of a day past which nothing is written.
pub(super) const HARD: u64 = 4 << 20;
const KIB: u64 = 1 << 10;
/// Each named kind's bytes a day.  The most one day wrote of each, in
/// KiB, kept and dropped, by the files of 2026-11-25 to 12-09: would_move
/// 577 (11-27), used 573 (12-04), boundary 344 (12-04), reading 197
/// (12-03), gate 191 (12-03), busy 98 and rest 97 (12-04), placed 55
/// (12-02), bound 23 (12-04), moved 14 (11-29); plan 74 (12-03) before
/// a search loop on 12-08 wrote 486, nearly all of it the structure
/// standing already (`Standing::adopt`); leave_plan at most
/// `LEAVE_PLAN_DAY` by its own rate; session, a helper's session named
/// once it is known, twice `OTHER` so a busy helper day keeps them;
/// routed, one line of about 90 bytes per live placement of the
/// routing table, nearly twice the busiest day's helpers and moved
/// panes (122 and 41, 15 KiB) had the table placed every one.  With
/// `OTHER_KINDS` unnamed kinds the shares leave 4 KiB under `HARD`,
/// so a new named kind takes its bytes from another share.
pub(super) const SHARES: [(&str, u64); 14] = [
    ("would_move", 1024 * KIB),
    ("used", 768 * KIB),
    ("boundary", 448 * KIB),
    ("reading", 384 * KIB),
    (super::alloc_gate::KIND, 384 * KIB),
    ("plan", 192 * KIB),
    ("placed", 128 * KIB),
    ("busy", 128 * KIB),
    ("rest", 128 * KIB),
    ("bound", 64 * KIB),
    ("moved", 64 * KIB),
    (marspot_agent::sched::drive::leave_record::KIND, LEAVE_PLAN_DAY),
    ("session", 32 * KIB),
    (super::allocation_route::ROUTED, 28 * KIB),
];
/// The `leave_plan` lines' share: ten accounts' lines at their most
/// a busy day, about twice over.
pub(super) const LEAVE_PLAN_DAY: u64 = 64 * KIB;
/// The share of a kind `SHARES` does not name; the most one day wrote
/// of any of them, `FACTS` aside, is 8.7 KiB (attend, 2026-12-02).
pub(super) const OTHER: u64 = 16 * KIB;
/// Kinds a restart reads state back from, codex's paid balance and
/// what it spent: no share, only `HARD`.  The busiest day, 2026-12-07,
/// two accounts spending all day at one fact a reply, is about 24200
/// spend lines, 2.8 MiB; the codex directory's other kinds wrote 0.2
/// MiB that day, so the day fits `HARD` with 1 MiB to spare.  A share
/// twice that would not fit beside the others.
pub(in crate::plugins) const FACTS: [&str; 2] = ["spend", "wallet_drop"];
/// Kinds not named the shares leave room for under `HARD`.
pub(super) const OTHER_KINDS: u64 = 16;

const fn named() -> u64 {
    let (mut i, mut sum) = (0, 0);
    while i < SHARES.len() {
        sum += SHARES[i].1;
        i += 1;
    }
    sum
}
const _: () = assert!(named() + OTHER * OTHER_KINDS <= HARD, "the shares fit in a day");

/// A kind's share of a day.
pub(super) fn share(kind: &str) -> u64 {
    SHARES.iter().find(|s| s.0 == kind).map_or(OTHER, |s| s.1)
}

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
    /// Bytes of it in the day's file.
    written: u64,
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
    let mut k = d.kind(kind);
    // a kind dropped once stays out for the rest of the day, though a
    // shorter line of it would still fit
    let fact = FACTS.contains(&kind);
    if len + n <= HARD && k.as_ref().is_none_or(|k| k.count_at.is_none() && (fact || k.written + n <= share(kind))) {
        f.write_all(line)?;
        if let Some(k) = k.as_mut() {
            k.written += n;
        }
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
        kind_in(&mut self.kinds, name)
    }
}

/// Kind `name` of `kinds`, added if new while there is room for it.
fn kind_in<'a>(kinds: &'a mut Vec<Kind>, name: &str) -> Option<&'a mut Kind> {
    match kinds.iter().position(|k| k.name == name) {
        Some(i) => Some(&mut kinds[i]),
        None if kinds.len() < KINDS_CAP => {
            kinds.push(Kind { name: name.to_string(), written: 0, dropped_lines: 0, dropped_bytes: 0, count_at: None });
            kinds.last_mut()
        }
        None => None,
    }
}

/// Each kind's bytes in a day's file and its `dropped` line, read once;
/// no file is no kind.
fn scan(path: &Path) -> io::Result<Vec<Kind>> {
    let text = match fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut kinds: Vec<Kind> = Vec::new();
    let mut start = 0usize;
    for line in text.split_inclusive(|b| *b == b'\n').filter(|l| l.ends_with(b"\n")) {
        if let Some((k, at)) = counter(line) {
            if let Some(x) = kind_in(&mut kinds, &k.name) {
                *x = Kind { written: x.written, count_at: Some((start + at) as u64), ..k };
            }
        } else if let Some(x) = line.split(|b| *b == b'\t').nth(3).and_then(|n| std::str::from_utf8(n).ok()).and_then(|n| kind_in(&mut kinds, n)) {
            x.written += line.len() as u64;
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
    let k = Kind { name: name.to_string(), written: 0, dropped_lines: lines_word.parse().ok()?, dropped_bytes: bytes_word.parse().ok()?, count_at: None };
    Some((k, at))
}

/// The first second of each day from `from` to `now` whose file in
/// `dir` has a `dropped` line for a kind of `kinds`: a day some of them
/// are missing from.
pub(in crate::plugins) fn short_days(dir: &Path, kinds: &[&str], from: i64, now: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let mut day = from - from.rem_euclid(DAY);
    while day <= now {
        let path = dir.join(format!("{}.tsv", ymd(day)));
        if scan(&path).is_ok_and(|ks| ks.iter().any(|k| k.count_at.is_some() && kinds.contains(&k.name.as_str()))) {
            out.push(day);
        }
        day += DAY;
    }
    out
}

/// What the counter lines of a day's file say, per kind: (kind, lines,
/// bytes).
#[cfg(test)]
pub(super) fn dropped_in(path: &Path) -> Vec<(String, u64, u64)> {
    scan(path).unwrap().into_iter().filter(|k| k.count_at.is_some()).map(|k| (k.name, k.dropped_lines, k.dropped_bytes)).collect()
}

/// Forget every day in memory, as a new process would.
#[cfg(test)]
pub(super) fn forget() {
    DAYS.lock().unwrap_or_else(PoisonError::into_inner).clear();
}

#[cfg(test)]
#[path = "allocation_budget_tests.rs"]
mod tests;
