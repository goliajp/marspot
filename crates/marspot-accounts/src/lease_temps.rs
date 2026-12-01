//! Temporary lease files a write left behind: `.<name>.tmp`, never
//! renamed into place because its writer died or the write failed.

use std::time::{Duration, SystemTime};

use super::{MAX_LEASES, remove};
use crate::Dir;

/// How old a temporary file is before it counts as left over: a write
/// takes a moment, and one under way must not lose its file.
pub(super) const TEMP_LEFT: Duration = Duration::from_secs(60);

/// Remove the `.<name>.tmp` files older than `TEMP_LEFT`, at most
/// `MAX_LEASES` of them a sweep.
pub(super) fn remove_left_temps(dir: &Dir) {
    let Ok(entries) = std::fs::read_dir(dir.leases()) else { return };
    let now = SystemTime::now();
    let mut removed = 0;
    for e in entries.flatten() {
        if removed >= MAX_LEASES {
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.starts_with('.') && name.ends_with(".tmp")) {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age >= TEMP_LEFT));
        if !old {
            continue;
        }
        removed += 1;
        if let Err(e) = remove(dir, &name) {
            crate::warn::warn("temp_not_removed", &format!("{name}: {e}"));
        }
    }
}
