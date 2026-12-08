//! A day's message texts in one append-only file, `bodies/<day>/pack`.
//!
//! Each record is `id length (u32 LE), text length (u64 LE), id, text`.
//! One file per day, not one per message, so the texts a step wrote
//! reach the drive with one fsync and no directory entry per message.
//! A crash in the middle of a record leaves a short tail; `repair` cuts
//! it before anything is appended after it.

use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const NAME: &str = "pack";

const HEAD: usize = 12;

/// The bytes of one record of `id` and `text`.
pub fn record(id: &str, text: &str) -> Vec<u8> {
    let mut r = Vec::with_capacity(HEAD + id.len() + text.len());
    r.extend_from_slice(&(id.len() as u32).to_le_bytes());
    r.extend_from_slice(&(text.len() as u64).to_le_bytes());
    r.extend_from_slice(id.as_bytes());
    r.extend_from_slice(text.as_bytes());
    r
}

pub fn path(day_dir: &Path) -> PathBuf {
    day_dir.join(NAME)
}

/// Walk the records of `f` from its start: `each(id, text offset, text
/// length)` until it returns true.  Returns the end of the last whole
/// record.
fn walk(f: &File, mut each: impl FnMut(&[u8], u64, u64) -> bool) -> io::Result<u64> {
    let len = f.metadata()?.len();
    let mut r = BufReader::new(f);
    r.seek(SeekFrom::Start(0))?;
    let (mut pos, mut id) = (0u64, Vec::new());
    loop {
        let mut head = [0u8; HEAD];
        match r.read_exact(&mut head) {
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(pos),
            r => r?,
        }
        let id_len = u32::from_le_bytes(head[..4].try_into().unwrap()) as u64;
        let text_len = u64::from_le_bytes(head[4..].try_into().unwrap());
        let text_at = pos + HEAD as u64 + id_len;
        let end = text_at.saturating_add(text_len);
        if end > len {
            return Ok(pos);
        }
        id.resize(id_len as usize, 0);
        r.read_exact(&mut id)?;
        if each(&id, text_at, text_len) {
            return Ok(end);
        }
        r.seek_relative(text_len as i64)?;
        pos = end;
    }
}

/// Where `id`'s text is in the pack at `p`: offset and length.
pub fn find(p: &Path, id: &str) -> io::Result<Option<(u64, u64)>> {
    let f = File::open(p)?;
    let mut found = None;
    walk(&f, |i, at, n| {
        let hit = i == id.as_bytes();
        if hit {
            found = Some((at, n));
        }
        hit
    })?;
    Ok(found)
}

/// The `n` bytes at `at` in the pack at `p`, as text.
pub fn read(p: &Path, at: u64, n: u64) -> io::Result<String> {
    let mut f = File::open(p)?;
    f.seek(SeekFrom::Start(at))?;
    let mut text = String::with_capacity(n as usize);
    f.take(n).read_to_string(&mut text)?;
    Ok(text)
}

/// Cut a record a crash left short off the end of the pack at `p`.
pub fn repair(p: &Path) -> io::Result<()> {
    let f = match fs::OpenOptions::new().read(true).write(true).open(p) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        f => f?,
    };
    let whole = walk(&f, |_, _, _| false)?;
    if whole < f.metadata()?.len() {
        f.set_len(whole)?;
    }
    Ok(())
}
