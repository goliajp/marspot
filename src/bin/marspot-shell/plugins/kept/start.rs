//! Starting a kept pane's agent: at the cold restore's pace, one at a
//! time, its line made on the keeper's thread.

use std::time::Instant;

use marspot_term::kept_panes::Kept;

use super::super::cold_restore::{self as cold, Held};
use super::super::{LogLevel, PluginHost};
use super::{KeptPlugin, Unusable, ACCOUNT_AGAIN, ACCOUNT_AGAIN_MAX};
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
        // its account could not be used: asked again when its wait ends
        if let Some(w) = self.unusable.get(&sid).filter(|w| Instant::now() < w.next) {
            return Some(w.next);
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
        // a pane waiting for its account was claimed by the keeper itself
        if !self.pace.claim(sid) && !self.unusable.contains_key(&sid) {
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

    /// Pane `sid`'s own account could not be used (`why`): the pane may
    /// be started again, once its wait ends.  The first wait is
    /// `ACCOUNT_AGAIN`, each after it twice as long up to
    /// `ACCOUNT_AGAIN_MAX`; said once per pane while it waits.
    pub(super) fn wait_for_account(&mut self, host: &dyn PluginHost, k: &Kept, sid: u64, why: &str, now: Instant) {
        self.started.remove(&sid);
        let gap = match self.unusable.get(&sid) {
            Some(w) => (w.gap * 2).min(ACCOUNT_AGAIN_MAX),
            None => {
                host.log(LogLevel::Warn, "account_not_usable", &format!("pane {sid}: {} is not started: {why}; asked again from time to time", k.agent));
                ACCOUNT_AGAIN
            }
        };
        self.unusable.insert(sid, Unusable { gap, next: now + gap });
    }
}
