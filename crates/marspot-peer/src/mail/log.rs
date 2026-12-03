//! The message record on disk.
//!
//! - `<dir>/<YYYYMMDD>.log`: the events, one JSON line each, appended
//!   and never rewritten; one file per UTC day.
//! - `<dir>/bodies/<YYYYMMDD>/<id>`: each message's text, written once
//!   (a temporary file renamed into place) under the day it was
//!   accepted.
//! - `<dir>/open.snapshot`: the open messages and how far into the
//!   record they reach.  A derivation: deleted, the same state comes
//!   back from replaying the record.
//!
//! What is kept, and how it stays bounded, is in `store`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use marspot_term::to_drive;

use super::event::{Event, Ms, day_of};
use super::machine::Mail;
use super::snapshot;
use super::store::{Retention, Sizes};

/// Events between two snapshots.
const SNAPSHOT_EVERY: u32 = 256;

pub struct Log {
    pub(super) dir: PathBuf,
    /// The day of the file being appended to, and the file.
    day: String,
    file: Option<File>,
    pub(super) sizes: Sizes,
    pub(super) retention: Retention,
    since_snapshot: u32,
    /// The last submit was refused for want of room, and nothing has
    /// been removed since.
    pub full: bool,
    /// How often `full` changed, each change logged once.
    pub(super) full_changes: u32,
}

impl Log {
    /// Open the record in `dir` and replay it: from the snapshot when
    /// there is one this build reads, from the first file otherwise.
    pub fn open(dir: &Path, retention: Retention) -> io::Result<(Log, Mail)> {
        let made = !dir.exists();
        fs::create_dir_all(dir.join("bodies"))?;
        if let Some(parent) = dir.parent().filter(|_| made) {
            to_drive::dir(parent)?;
        }
        // a name made by a run that ended before syncing it is never
        // synced by a later run, which finds it already there
        to_drive::dir(dir)?;
        sync_newest_body_day(&dir.join("bodies"))?;
        let days = days_in(dir)?;
        if let Some(last) = days.last() {
            cut_partial_tail(&dir.join(format!("{last}.log")))?;
        }
        let mut mail = Mail::default();
        let start = snapshot::load(dir, &days).map(|(taken, day, pos)| {
            mail.open = taken.open;
            mail.replying = taken.replying;
            (day, pos)
        });
        let (first, mut pos) = start.unwrap_or_else(|| (days.first().cloned().unwrap_or_default(), 0));
        for day in days.iter().filter(|d| **d >= first) {
            replay_file(&dir.join(format!("{day}.log")), pos, &mut mail)?;
            pos = 0;
        }
        // what an earlier build kept open and this one's rules call over
        mail.open.retain(|_, m| !m.closed());
        let sizes = Sizes::scan(dir, &days)?;
        let log = Log { dir: dir.to_path_buf(), day: String::new(), file: None, sizes, retention, since_snapshot: 0, full: false, full_changes: 0 };
        Ok((log, mail))
    }

    /// Append `events`, in order, each to its day's file.  Returns
    /// whether a new day began (time to prune).
    pub fn append(&mut self, events: &[Event], mail: &Mail) -> io::Result<bool> {
        let mut new_day = false;
        let mut buf = String::new();
        for e in events {
            let day = day_of(e.at);
            if day != self.day {
                self.flush(&mut buf)?;
                new_day |= !self.day.is_empty() && day > self.day;
                self.switch(&day)?;
            }
            buf.push_str(&e.to_line());
            buf.push('\n');
        }
        self.flush(&mut buf)?;
        self.since_snapshot += events.len() as u32;
        if self.since_snapshot >= SNAPSHOT_EVERY {
            self.snapshot(mail)?;
        }
        Ok(new_day)
    }

    fn switch(&mut self, day: &str) -> io::Result<()> {
        let path = self.dir.join(format!("{day}.log"));
        let new = !path.exists();
        let f = OpenOptions::new().create(true).append(true).open(&path)?;
        if new {
            // the new name, or a synced line in a file nobody can find
            to_drive::dir(&self.dir)?;
        }
        self.sizes.ensure(day);
        self.day = day.to_string();
        self.file = Some(f);
        Ok(())
    }

    fn flush(&mut self, buf: &mut String) -> io::Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        if let Some(f) = self.file.as_mut() {
            f.write_all(buf.as_bytes())?;
            self.sizes.add_log(&self.day, buf.len() as u64);
        }
        buf.clear();
        Ok(())
    }

    /// Put what was appended on disk, before a sender hears its
    /// message was taken: past the message process and the kernel,
    /// not a power cut (a line whose text did not survive is skipped
    /// where it is delivered).
    pub fn sync(&mut self) -> io::Result<()> {
        match self.file.as_ref() {
            Some(f) => to_drive::file(f),
            None => Ok(()),
        }
    }

    /// Write message `id`'s text once, under the day it is accepted.
    pub fn write_body(&mut self, at: Ms, id: &str, text: &str) -> io::Result<()> {
        let day = day_of(at);
        let bodies = self.dir.join("bodies");
        let dir = bodies.join(&day);
        if !dir.is_dir() {
            fs::create_dir_all(&dir)?;
            to_drive::dir(&bodies)?;
        }
        let tmp = dir.join(format!(".{id}.tmp"));
        let mut f = File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        to_drive::file(&f)?;
        fs::rename(&tmp, dir.join(id))?;
        // the rename is an entry of the day's directory: on disk before
        // any event names the text
        to_drive::dir(&dir)?;
        self.sizes.ensure(&day);
        self.sizes.add_body(&day, text.len() as u64);
        Ok(())
    }

    /// Message `id`'s text, accepted at `at`.
    pub fn read_body(&self, at: Ms, id: &str) -> io::Result<String> {
        fs::read_to_string(self.dir.join("bodies").join(day_of(at)).join(id))
    }

    /// Write the snapshot now: the open messages, and the end of the
    /// file being appended to.
    pub fn snapshot(&mut self, mail: &Mail) -> io::Result<()> {
        self.since_snapshot = 0;
        let (day, pos) = match self.day.is_empty() {
            true => match days_in(&self.dir)?.pop() {
                Some(d) => {
                    let pos = fs::metadata(self.dir.join(format!("{d}.log")))?.len();
                    (d, pos)
                }
                None => return Ok(()),
            },
            false => (self.day.clone(), fs::metadata(self.dir.join(format!("{}.log", self.day)))?.len()),
        };
        snapshot::save(&self.dir, mail, &day, pos)
    }

    /// The day being appended to, if any.
    pub(super) fn current_day(&self) -> &str {
        &self.day
    }
}

/// The days that have a record file, oldest first.
pub(super) fn days_in(dir: &Path) -> io::Result<Vec<String>> {
    let mut days: Vec<String> = fs::read_dir(dir)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".log").filter(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).map(str::to_string))
        .collect();
    days.sort();
    Ok(days)
}

/// `bodies/` and its newest day directory synced: the last run may
/// have ended between making a name there and syncing it.
fn sync_newest_body_day(bodies: &Path) -> io::Result<()> {
    to_drive::dir(bodies)?;
    let newest = fs::read_dir(bodies)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.len() == 8 && n.bytes().all(|b| b.is_ascii_digit()))
        .max();
    match newest {
        Some(day) => to_drive::dir(&bodies.join(day)),
        None => Ok(()),
    }
}

/// Apply every whole line of `path` from byte `from` on.
fn replay_file(path: &Path, from: u64, mail: &mut Mail) -> io::Result<()> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let mut text = Vec::new();
    f.read_to_end(&mut text)?;
    for line in text.split(|b| *b == b'\n') {
        if let Some(e) = std::str::from_utf8(line).ok().and_then(Event::parse) {
            mail.apply(&e);
        }
    }
    Ok(())
}

/// A crash in the middle of a write leaves a line with no newline;
/// cut it off, so the next line does not run on from it.
fn cut_partial_tail(path: &Path) -> io::Result<()> {
    let text = fs::read(path)?;
    let keep = text.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    if keep < text.len() {
        OpenOptions::new().write(true).open(path)?.set_len(keep as u64)?;
    }
    Ok(())
}
