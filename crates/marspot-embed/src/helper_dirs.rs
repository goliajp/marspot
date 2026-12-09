//! A helper's directory (`helpers/<id>/`: its task, its result and the
//! record of its run) outlives the helper by 7 days, so a host that
//! missed the end event can still read the result; then it is removed,
//! and so is every one past the newest 256 ended.  The end is stamped
//! in the directory itself, and the sweep runs whenever a helper ends
//! and when the host opens: no timer.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::inner::Inner;
use crate::root::Root;

const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
const KEEP_RUNS: usize = 256;
const STAMP: &str = "ended";

/// The most of `result.md` an event carries.
const RESULT_MAX: usize = 256 * 1024;
/// The rows of the last screen an ended helper reports.
const SCREEN_ROWS: usize = 20;

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Write when helper `id` ended into its directory.
pub(crate) fn stamp_ended(root: &Root, id: u64) {
    stamp_at(root, id, SystemTime::now());
}

fn stamp_at(root: &Root, id: u64, at: SystemTime) {
    let dir = root.helper_dir(id);
    if dir.is_dir() {
        let _ = std::fs::write(dir.join(STAMP), format!("{}\n", secs(at)));
    }
}

fn ended_at(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(dir.join(STAMP)).ok()?.trim().parse().ok()
}

/// Remove every helper directory whose helper ended more than 7 days
/// before `now`, and the oldest ended ones past 256.  One with no stamp
/// belongs to a helper still known.
pub(crate) fn sweep(root: &Root, now: SystemTime) {
    let Ok(rd) = std::fs::read_dir(root.path().join("helpers")) else { return };
    let cutoff = secs(now).saturating_sub(KEEP.as_secs());
    let mut ended: Vec<(u64, std::path::PathBuf)> = rd.flatten().filter_map(|e| Some((ended_at(&e.path())?, e.path()))).collect();
    ended.sort_by(|a, b| b.cmp(a));
    for (n, (at, dir)) in ended.iter().enumerate() {
        if *at < cutoff || n >= KEEP_RUNS {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub(crate) fn read_result(inner: &Inner, id: u64) -> Option<String> {
    let bytes = std::fs::read(inner.root.helper_dir(id).join("result.md")).ok().filter(|b| !b.is_empty())?;
    if bytes.len() <= RESULT_MAX {
        return Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    let mut s = String::from_utf8_lossy(&bytes[..RESULT_MAX]).into_owned();
    s.push_str(&format!("\n[cut at {RESULT_MAX} bytes of {}]", bytes.len()));
    Some(s)
}

/// The last rows of the helper's screen with something on them.
pub(crate) fn last_screen(inner: &Inner, id: u64) -> String {
    let regions = crate::l3::regions(&inner.root, id);
    let Ok(Some(f)) = marspot_term::grid_shm::peek_frame(&regions) else { return String::new() };
    let cols = usize::from(f.cols.max(1));
    let rows: Vec<String> = f
        .cells
        .chunks(cols)
        .map(|r| r.iter().map(|c| if c.ch == '\0' { ' ' } else { c.ch }).collect::<String>().trim_end().to_string())
        .collect();
    let end = rows.iter().rposition(|r| !r.is_empty()).map_or(0, |i| i + 1);
    rows[end.saturating_sub(SCREEN_ROWS)..end].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_directory_goes_seven_days_after_its_end_and_not_before() {
        let dir = std::env::temp_dir().join(format!("embed-helpers-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        let root = Root::new(dir.clone()).unwrap();
        let now = SystemTime::now();
        for id in [1, 2, 3] {
            std::fs::create_dir_all(root.helper_dir(id)).unwrap();
            std::fs::write(root.helper_dir(id).join("result.md"), "r").unwrap();
        }
        stamp_at(&root, 1, now - KEEP - Duration::from_secs(60));
        stamp_at(&root, 2, now - KEEP + Duration::from_secs(60));
        sweep(&root, now);
        assert!(!root.helper_dir(1).exists(), "ended over 7 days ago");
        assert!(root.helper_dir(2).join("result.md").exists(), "ended under 7 days ago");
        assert!(root.helper_dir(3).exists(), "still running, no stamp");
        for id in 10..10 + KEEP_RUNS as u64 + 2 {
            std::fs::create_dir_all(root.helper_dir(id)).unwrap();
            stamp_at(&root, id, now - Duration::from_secs(1000 - id));
        }
        sweep(&root, now);
        assert!(!root.helper_dir(10).exists() && !root.helper_dir(11).exists(), "the two oldest of the newest runs go");
        assert!(root.helper_dir(12).exists() && root.helper_dir(3).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
