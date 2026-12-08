//! The message record on disk.
//!
//! - `<dir>/<YYYYMMDD>.log`: the events, one JSON line each, appended
//!   and never rewritten; one file per UTC day.
//! - `<dir>/bodies/<YYYYMMDD>/pack`: the texts of the messages accepted
//!   that day, appended (`pack`).  Builds before it wrote each text to
//!   `<dir>/bodies/<YYYYMMDD>/<id>`; those are still read.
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
use super::pack;
use super::snapshot;
use super::store::{Retention, Sizes};

/// Events between two snapshots.
const SNAPSHOT_EVERY: u32 = 256;

/// Where the last few texts written are in their pack, so the delivery
/// right after a step finds its text without walking the pack.
const RECENT: usize = 16;

/// Every fsync goes through here; tests see which paths, in order.
#[derive(Default)]
pub(super) struct Syncs {
    #[cfg(test)]
    pub(super) seen: Vec<PathBuf>,
}

impl Syncs {
    fn file(&mut self, f: &File, _p: &Path) -> io::Result<()> {
        to_drive::file(f)?;
        #[cfg(test)]
        self.seen.push(_p.to_path_buf());
        Ok(())
    }

    fn dir(&mut self, p: &Path) -> io::Result<()> {
        to_drive::dir(p)?;
        #[cfg(test)]
        self.seen.push(p.to_path_buf());
        Ok(())
    }
}

/// The pack being appended to.
struct Pack {
    day: String,
    file: File,
    len: u64,
    /// Written since its last fsync.
    dirty: bool,
}

pub struct Log {
    pub(super) dir: PathBuf,
    /// The day of the file being appended to, and the file.
    day: String,
    file: Option<File>,
    /// Lines written to `file` since its last fsync.
    file_dirty: bool,
    pub(super) sizes: Sizes,
    pub(super) retention: Retention,
    since_snapshot: u32,
    /// The last submit was refused for want of room, and nothing has
    /// been removed since.
    pub full: bool,
    /// How often `full` changed, each change logged once.
    pub(super) full_changes: u32,
    pack: Option<Pack>,
    /// (day, id, offset, length) of the last texts written.
    recent: Vec<(String, String, u64, u64)>,
    pub(super) syncs: Syncs,
}

impl Log {
    /// Open the record in `dir` and replay it: from the snapshot when
    /// there is one this build reads, from the first file otherwise.
    pub fn open(dir: &Path, retention: Retention) -> io::Result<(Log, Mail)> {
        let mut syncs = Syncs::default();
        let made = !dir.exists();
        fs::create_dir_all(dir.join("bodies"))?;
        if let Some(parent) = dir.parent().filter(|_| made) {
            syncs.dir(parent)?;
        }
        // a name made by a run that ended before syncing it is never
        // synced by a later run, which finds it already there
        syncs.dir(dir)?;
        if let Some(newest) = sync_newest_body_day(&dir.join("bodies"), &mut syncs)? {
            pack::repair(&pack::path(&newest))?;
        }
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
        let log = Log { dir: dir.to_path_buf(), day: String::new(), file: None, file_dirty: false, sizes, retention, since_snapshot: 0, full: false, full_changes: 0, pack: None, recent: Vec::new(), syncs };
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
        // the day being left gets no later sync from this run
        if let Some(f) = self.file.as_ref().filter(|_| self.file_dirty) {
            self.syncs.file(f, &self.dir.join(format!("{}.log", self.day)))?;
            self.file_dirty = false;
        }
        let path = self.dir.join(format!("{day}.log"));
        let new = !path.exists();
        let f = OpenOptions::new().create(true).append(true).open(&path)?;
        if new {
            // the new name, or a synced line in a file nobody can find
            self.syncs.dir(&self.dir)?;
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
            self.file_dirty = true;
        }
        buf.clear();
        Ok(())
    }

    /// Put the texts and lines written so far on the drive, texts
    /// first, before a sender hears its message was taken: past the
    /// message process and the kernel (a line whose text did not
    /// survive is skipped where it is delivered).  Texts written in
    /// steps that answered nobody go with them: two fsyncs however many
    /// messages they hold.
    pub fn sync(&mut self) -> io::Result<()> {
        if let Some(p) = self.pack.as_mut().filter(|p| p.dirty) {
            let path = pack::path(&self.dir.join("bodies").join(&p.day));
            self.syncs.file(&p.file, &path)?;
            p.dirty = false;
        }
        if let Some(f) = self.file.as_ref() {
            self.syncs.file(f, &self.dir.join(format!("{}.log", self.day)))?;
            self.file_dirty = false;
        }
        Ok(())
    }

    /// Append message `id`'s text to the pack of the day it is
    /// accepted.  On the drive at the next `sync`.
    pub fn write_body(&mut self, at: Ms, id: &str, text: &str) -> io::Result<()> {
        let day = day_of(at);
        if self.pack.as_ref().is_none_or(|p| p.day != day) {
            self.open_pack(&day)?;
        }
        let rec = pack::record(id, text);
        let p = self.pack.as_mut().expect("opened above");
        p.file.write_all(&rec)?;
        let off = p.len + (rec.len() - text.len()) as u64;
        p.len += rec.len() as u64;
        p.dirty = true;
        if self.recent.len() == RECENT {
            self.recent.remove(0);
        }
        self.recent.push((day.clone(), id.to_string(), off, text.len() as u64));
        self.sizes.ensure(&day);
        self.sizes.add_body(&day, rec.len() as u64);
        Ok(())
    }

    fn open_pack(&mut self, day: &str) -> io::Result<()> {
        // the day being left gets no later sync from this run
        if let Some(p) = self.pack.as_ref().filter(|p| p.dirty) {
            self.syncs.file(&p.file, &pack::path(&self.dir.join("bodies").join(&p.day)))?;
        }
        let bodies = self.dir.join("bodies");
        let dir = bodies.join(day);
        if !dir.is_dir() {
            fs::create_dir_all(&dir)?;
            self.syncs.dir(&bodies)?;
        }
        let path = pack::path(&dir);
        let new = !path.exists();
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        if new {
            // the pack's name on disk before any event names a text in it
            self.syncs.dir(&dir)?;
        }
        let len = file.metadata()?.len();
        // what an earlier run appended and never synced
        let dirty = len > 0;
        self.pack = Some(Pack { day: day.to_string(), file, len, dirty });
        Ok(())
    }

    /// Message `id`'s text, accepted at `at`.
    pub fn read_body(&self, at: Ms, id: &str) -> io::Result<String> {
        let day = day_of(at);
        let dir = self.dir.join("bodies").join(&day);
        if let Some((.., off, n)) = self.recent.iter().rev().find(|r| r.0 == day && r.1 == id) {
            return pack::read(&pack::path(&dir), *off, *n);
        }
        match fs::read_to_string(dir.join(id)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            r => return r,
        }
        let path = pack::path(&dir);
        match pack::find(&path, id)? {
            Some((off, n)) => pack::read(&path, off, n),
            None => Err(io::Error::new(io::ErrorKind::NotFound, format!("no text for {id} in {}", path.display()))),
        }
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
/// have ended between making a name there and syncing it.  Returns
/// that directory.
fn sync_newest_body_day(bodies: &Path, syncs: &mut Syncs) -> io::Result<Option<PathBuf>> {
    syncs.dir(bodies)?;
    let newest = fs::read_dir(bodies)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.len() == 8 && n.bytes().all(|b| b.is_ascii_digit()))
        .max();
    let Some(day) = newest else { return Ok(None) };
    let dir = bodies.join(day);
    syncs.dir(&dir)?;
    Ok(Some(dir))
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
