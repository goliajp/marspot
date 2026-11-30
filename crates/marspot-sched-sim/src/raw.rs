//! The day files copied out of the state directory before the app
//! deletes them, and the bound on everything the collector keeps.
//!
//! `raw/<YYYYMMDD>/<path under the state root>`: a day file goes under
//! its own day, a file that is not one day's (the month of fleet hours,
//! the credit lots) under the day it was copied.  A copy is taken again
//! while the source is longer, since a day's file grows until the day
//! ends.  The state directory is only read.  A day the cap deleted is
//! not copied again: `deleted-through` names the newest such day.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::words::ymd;

/// Directories of day files `YYYYMMDD.tsv`, under the state root.
pub const DAY_DIRS: [&str; 5] = [
    "plugins/claudecode/alloc_events",
    "plugins/codex/alloc_events",
    "usage/usage_samples",
    "usage/resets",
    "usage/reset_claims",
];

/// Files that are not one day's, copied under the day of the copy.
pub const WHOLE_FILES: [&str; 2] = ["plugins/codex/credit_lots.tsv", "plugins/codex/wallet_periods.tsv"];

/// A directory of month files, copied whole under the day of the copy.
pub const MONTH_DIR: &str = "plugins/claudecode/alloc_hours";

/// What one copy pass did.
#[derive(Debug, Default, PartialEq)]
pub struct Copied {
    pub files: usize,
    pub bytes: u64,
}

fn day_name(p: &Path) -> Option<String> {
    let n = p.file_name()?.to_str()?.strip_suffix(".tsv")?;
    (n.len() == 8 && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.to_string())
}

fn copy_if_longer(src: &Path, dst: &Path, got: &mut Copied) -> io::Result<()> {
    let len = fs::metadata(src)?.len();
    if fs::metadata(dst).is_ok_and(|m| m.len() >= len) {
        return Ok(());
    }
    fs::create_dir_all(dst.parent().unwrap_or(Path::new(".")))?;
    let tmp = dst.with_extension("tsv.part");
    fs::copy(src, &tmp)?;
    fs::rename(&tmp, dst)?;
    got.files += 1;
    got.bytes += len;
    Ok(())
}

fn listed(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()).map(|e| e.path()).collect();
    marspot_sort::all(&mut v);
    v
}

/// Names the newest day the cap deleted: a day at or before it is not
/// copied again while the app still keeps it.
const HORIZON: &str = "deleted-through";

fn horizon(out: &Path) -> Option<String> {
    let d = fs::read_to_string(out.join(HORIZON)).ok()?.trim().to_string();
    (d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).then_some(d)
}

/// Copy what is new in `state` under `out/raw`, `now` naming the day of
/// the files that are not one day's.
pub fn copy(state: &Path, out: &Path, now: i64) -> io::Result<Copied> {
    let raw = out.join("raw");
    let mut got = Copied::default();
    let gone = horizon(out);
    for dir in DAY_DIRS {
        for src in listed(&state.join(dir)) {
            if let Some(day) = day_name(&src).filter(|d| gone.as_ref().is_none_or(|g| d > g)) {
                copy_if_longer(&src, &raw.join(&day).join(dir).join(format!("{day}.tsv")), &mut got)?;
            }
        }
    }
    let today = raw.join(ymd(now));
    for f in WHOLE_FILES {
        if state.join(f).is_file() {
            copy_if_longer(&state.join(f), &today.join(f), &mut got)?;
        }
    }
    for src in listed(&state.join(MONTH_DIR)) {
        if let Some(name) = src.file_name() {
            copy_if_longer(&src, &today.join(MONTH_DIR).join(name), &mut got)?;
        }
    }
    Ok(got)
}

/// The days under `out/raw`, oldest first.
pub fn days(out: &Path) -> Vec<String> {
    listed(&out.join("raw")).iter().filter_map(|p| Some(p.file_name()?.to_str()?.to_string())).filter(|d| d.len() == 8).collect()
}

/// Every copy of `rel` (a day directory's file or a whole file) kept,
/// oldest day first.
pub fn copies(out: &Path, rel: &str) -> Vec<PathBuf> {
    days(out).iter().map(|d| out.join("raw").join(d).join(rel)).filter(|p| p.exists()).collect()
}

/// The day files of `dir` kept, oldest first.
pub fn day_files(out: &Path, dir: &str) -> Vec<PathBuf> {
    days(out).iter().map(|d| out.join("raw").join(d).join(dir).join(format!("{d}.tsv"))).filter(|p| p.exists()).collect()
}

fn size(p: &Path) -> u64 {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => listed(p).iter().map(|c| size(c)).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Delete whole days, oldest first, raw copies, trace and check together,
/// until everything under `out` fits in `cap` bytes; the days deleted.
pub fn bound(out: &Path, cap: u64) -> io::Result<Vec<String>> {
    let mut gone = Vec::new();
    let mut total = size(out);
    for day in days(out) {
        if total <= cap {
            break;
        }
        for p in [out.join("raw").join(&day), out.join("trace").join(format!("{day}.tsv")), out.join("check").join(format!("{day}.tsv"))] {
            let n = size(&p);
            if p.is_dir() {
                fs::remove_dir_all(&p)?;
            } else if p.exists() {
                fs::remove_file(&p)?;
            }
            total -= n;
        }
        gone.push(day);
    }
    if let Some(last) = gone.last().filter(|d| horizon(out).is_none_or(|h| *d > &h)) {
        fs::write(out.join(HORIZON), format!("{last}\n"))?;
    }
    Ok(gone)
}
