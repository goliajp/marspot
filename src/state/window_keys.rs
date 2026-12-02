//! Which saved window is which, by a key that does not move when the
//! window list closes up, and the windows closed while the app kept
//! running.
//!
//! The shell remembers the key of every window it closes, in a file of
//! its own; a core reads that file when it starts and drops the saved
//! record of each such window before any slot is counted.  So a close
//! the running core never heard of (it died, or its socket stalled,
//! before it read the frame) is finished by the next core, and since
//! only a record carrying one of those keys is ever dropped, a mismatch
//! can keep a window it should have dropped, never drop one still open.

use std::io::{self, Cursor, Write};
use std::path::PathBuf;

use super::{SavedWindowLayout, read_u16, read_u32, read_u64};

/// Trailer after the window list of `shell-state.bin`: one key per
/// window, in the same order.  A reader that predates it stops before
/// it, and a file without it reads as all-zero keys.
const KEYS_TAG: u32 = 0x5359_454B;
const CLOSED_MAGIC: u32 = 0xA550_5013;
/// Keys outlive their record by a few closes at most, so an old one
/// falling off the end costs nothing but a window coming back once.
pub const CLOSED_CAP: usize = 32;

pub(super) fn write_trailer(body: &mut Vec<u8>, windows: &[SavedWindowLayout]) {
    body.extend_from_slice(&KEYS_TAG.to_le_bytes());
    body.extend_from_slice(&(windows.len() as u16).to_le_bytes());
    for w in windows {
        body.extend_from_slice(&w.key.to_le_bytes());
    }
}

/// Keys only when the trailer names exactly as many windows as were
/// read; anything else leaves them all unknown (0).
pub(super) fn read_trailer(cur: &mut Cursor<&[u8]>, windows: &mut [SavedWindowLayout]) {
    if read_u32(cur) != Some(KEYS_TAG) || read_u16(cur).map(usize::from) != Some(windows.len()) {
        return;
    }
    let keys: Option<Vec<u64>> = windows.iter().map(|_| read_u64(cur)).collect();
    if let Some(keys) = keys {
        windows.iter_mut().zip(keys).for_each(|(w, k)| w.key = k);
    }
}

/// A key no other window has: random, never 0 (0 is "unknown").
pub fn fresh_key() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    h.write_u128(nanos.map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    h.finish().max(1)
}

pub fn closed_windows_path() -> PathBuf {
    marspot_term::paths::state_root().join("closed-windows.bin")
}

/// Keys of the windows closed while the app kept running, oldest
/// first.  Missing or corrupt reads as none.
pub fn read_closed_windows() -> Vec<u64> {
    let Ok(body) = std::fs::read(closed_windows_path()) else { return Vec::new() };
    let mut cur = Cursor::new(body.as_slice());
    if read_u32(&mut cur) != Some(CLOSED_MAGIC) {
        return Vec::new();
    }
    let n = read_u16(&mut cur).map_or(0, usize::from).min(CLOSED_CAP);
    (0..n).map_while(|_| read_u64(&mut cur)).collect()
}

/// Add `key` to the closed list (the shell is its only writer), the
/// oldest falling off past `CLOSED_CAP`.
pub fn remember_closed_window(key: u64) -> io::Result<()> {
    if key == 0 {
        return Ok(());
    }
    super::refuse_if_test_binary("closed-windows.bin")?;
    let mut keys = read_closed_windows();
    if keys.contains(&key) {
        return Ok(());
    }
    keys.push(key);
    let drop = keys.len().saturating_sub(CLOSED_CAP);
    keys.drain(..drop);
    let path = closed_windows_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut body = Vec::with_capacity(6 + 8 * keys.len());
    body.extend_from_slice(&CLOSED_MAGIC.to_le_bytes());
    body.extend_from_slice(&(keys.len() as u16).to_le_bytes());
    keys.iter().for_each(|k| body.extend_from_slice(&k.to_le_bytes()));
    let tmp = path.with_extension("bin.tmp");
    std::fs::File::create(&tmp)?.write_all(&body)?;
    std::fs::rename(&tmp, &path)
}

/// Take out of `windows` every record whose key is in `closed`, and
/// return the sessions to end: those of the dropped records that no
/// remaining record names.  Keyless records (written by an older
/// build) are never dropped.
pub fn drop_closed(windows: &mut Vec<SavedWindowLayout>, closed: &[u64]) -> Vec<u64> {
    let gone = |w: &SavedWindowLayout| w.key != 0 && closed.contains(&w.key);
    let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(windows).into_iter().partition(gone);
    *windows = kept;
    let still = |sid: u64| windows.iter().any(|w| w.panes.iter().any(|p| p.sid == sid));
    let sids = dropped.iter().flat_map(|w| w.panes.iter().map(|p| p.sid));
    sids.filter(|&sid| sid != 0 && !still(sid)).collect()
}

#[cfg(test)]
mod tests;
