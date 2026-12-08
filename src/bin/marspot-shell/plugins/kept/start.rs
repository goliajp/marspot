//! Starting a kept pane's agent: at the cold restore's pace, one at a
//! time, its line made on the keeper's thread.

use std::time::Instant;

use marspot_term::kept_panes::Kept;

use super::super::cold_restore::{self as cold, Held};
use super::super::{LogLevel, PluginHost};
use super::KeptPlugin;
use super::decide::Seen;
use crate::observe::Observation;

impl KeptPlugin {
    /// Start `k`'s agent in pane `sid`; when to look again, None when
    /// there is nothing more to do until the panes change.
    pub(super) fn start(&mut self, host: &dyn PluginHost, obs: &Observation, k: &Kept, sid: u64, seen: &Seen) -> Option<Instant> {
        // one start at a time: the next waits for this one's knock
        if self.started.contains(&sid) || self.building.is_some() {
            return None;
        }
        match self.pace.may_start() {
            Ok(()) => {}
            Err(Held::Stagger) => return self.pace.stagger_ends(),
            Err(Held::Capped { .. }) => {
                if !std::mem::replace(&mut self.capped_said, true) {
                    host.log(LogLevel::Warn, "capped", &format!("this shell started {} agents already; kept panes wait for the next shell", cold::CAP));
                }
                return None;
            }
        }
        let shell = obs.session(sid).and_then(|s| s.shell)?;
        if !self.pace.claim(sid) {
            // a cold restore took this pane; past its window the pane is
            // the keeper's again
            if seen.shell_age < cold::WINDOW {
                return Some(Instant::now() + cold::WINDOW.saturating_sub(seen.shell_age));
            }
        }
        self.started.insert(sid);
        // its line is made on the keeper's thread, which knocks when it is
        self.io.as_ref()?.build(sid, k, shell);
        self.building = Some(sid);
        None
    }
}
