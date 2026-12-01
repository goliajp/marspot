//! A helper's directory (`helpers/<id>/`: its task and its result)
//! outlives the helper by 7 days, so a host that missed the end event
//! can still read the result; then it is removed.  The end is stamped
//! in the directory itself, and the sweep runs whenever a helper ends
//! and when the host opens: no timer.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::root::Root;

const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
const STAMP: &str = "ended";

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
/// before `now`.  One with no stamp belongs to a helper still known.
pub(crate) fn sweep(root: &Root, now: SystemTime) {
    let Ok(rd) = std::fs::read_dir(root.path().join("helpers")) else { return };
    let cutoff = secs(now).saturating_sub(KEEP.as_secs());
    for e in rd.flatten() {
        let dir = e.path();
        if ended_at(&dir).is_some_and(|at| at < cutoff) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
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
        std::fs::remove_dir_all(dir).unwrap();
    }
}
