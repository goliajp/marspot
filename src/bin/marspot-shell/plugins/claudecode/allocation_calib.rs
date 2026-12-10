//! `sched/calib.txt`: the planner's calibration kept across restarts.
//!
//! The shell starts again on every self-update, often more than once in
//! the six hours a calibration window lasts, and a calibration that
//! started empty each time would seldom close a window: its factor would
//! stay at 1 whatever the accounts read.  The text is written when the
//! window or the factor changes and at least once a minute; a restart
//! loses at most that minute's ask, which the first reading after it
//! fills in at the speeds then, since a reading adds the ask over the
//! whole time since the one before.

use std::path::{Path, PathBuf};

use marspot_agent::sched::calib::Calib;
use marspot_agent::sched::drive::Planner;

/// Written at least this often, seconds.
const EVERY_S: i64 = 60;

pub(super) struct CalibFile {
    path: PathBuf,
    /// The mark and the time it was last written at.
    said: ((i64, f64), i64),
}

impl CalibFile {
    /// The file under `state_root`, and the calibration it holds.
    pub(super) fn open(state_root: &Path) -> (CalibFile, Option<Calib>) {
        let path = state_root.join("sched").join("calib.txt");
        let kept = std::fs::read_to_string(&path).ok().and_then(|t| Calib::from_text(&t));
        let mark = kept.as_ref().map_or_else(|| Calib::default().mark(), Calib::mark);
        (CalibFile { path, said: (mark, i64::MIN) }, kept)
    }

    /// Writes the planner's calibration when it is due.
    pub(super) fn save(&mut self, drive: &Planner, now: i64, log: &mut Vec<(&'static str, String)>) {
        let mark = drive.calib().mark();
        if mark == self.said.0 && now.saturating_sub(self.said.1) < EVERY_S {
            return;
        }
        self.said = (mark, now);
        if let Err(e) = super::write_atomic(&self.path, &drive.calib().text()) {
            log.push(("sched.calib_failed", format!("{e}")));
        }
    }
}

#[cfg(test)]
#[path = "allocation_calib_tests.rs"]
mod tests;
