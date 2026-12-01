//! Placements a person made by hand.
//!
//! A pane switched from its badge (a click or a menu row), or whose
//! model was changed by a `/model` confirmed at the keyboard, stays
//! where the person put it: no automatic move of any kind (the refusal
//! path, leaving early, the planner's orders and notices, resting
//! moves, spreading) takes it from there.  Only a refusal newer than
//! the pick, of the model the pane now runs, lifts that; an older
//! refusal, a Fable mark from before the pick, or the feed reading
//! another model spent does not.
//!
//! The pick also drops the pane's Fable mark: from then on it is judged
//! by the model it runs, and a Fable refusal read again from the
//! resumed conversation (older than the pick) does not mark it again.
//!
//! Persisted (`manual_pick.tsv`, one row per pane: `sid  picked_at`):
//! an L1 self-update starts a new process, and a pick lost there lets
//! the next pass move the pane after all.

use std::collections::HashMap;

use super::quota::Refusal;
use super::{BindMeta, ClaudecodePlugin, ScanResult};
use crate::plugins::{LogLevel, PluginHost};

pub(super) const FILE: &str = "manual_pick.tsv";

/// The panes a person placed, by unix seconds of the pick. Bounded by
/// the panes: a pane that is gone is forgotten.
#[derive(Debug, Default)]
pub(super) struct Picks {
    by_pane: HashMap<u64, i64>,
    dirty: bool,
}

impl Picks {
    pub(super) fn note(&mut self, sid: u64, at: i64) {
        self.dirty |= self.by_pane.insert(sid, at) != Some(at);
    }

    /// When the person placed pane `sid`, if they did.
    pub(super) fn at(&self, sid: u64) -> Option<i64> {
        self.by_pane.get(&sid).copied()
    }

    pub(super) fn retain(&mut self, live: &[u64]) {
        let before = self.by_pane.len();
        self.by_pane.retain(|sid, _| live.contains(sid));
        self.dirty |= self.by_pane.len() != before;
    }

    fn release(&mut self, sid: u64) {
        self.dirty |= self.by_pane.remove(&sid).is_some();
    }

    pub(super) fn sids(&self) -> impl Iterator<Item = u64> + '_ {
        self.by_pane.keys().copied()
    }

    /// The refusal that lifts the pick of pane `sid`: one newer than
    /// the pick that applies to `model`, the model the pane runs.
    pub(super) fn lifted_by<'a>(&self, sid: u64, model: Option<&str>, refusals: [Option<&'a Refusal>; 2]) -> Option<&'a Refusal> {
        let at = self.at(sid)?;
        refusals.into_iter().flatten().find(|r| r.at > at && r.applies_to(model))
    }

    /// One line per pane, when anything changed since the last call.
    fn changed(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let mut lines: Vec<String> = self.by_pane.iter().map(|(sid, at)| format!("{sid}\t{at}\n")).collect();
        marspot_sort::all(&mut lines);
        Some(lines.concat())
    }

    /// What `changed` wrote; a line that does not read is dropped.
    pub(super) fn decode(text: &str) -> Self {
        let by_pane = text
            .lines()
            .filter_map(|l| {
                let (sid, at) = l.split_once('\t')?;
                Some((sid.parse().ok()?, at.parse().ok()?))
            })
            .collect();
        Picks { by_pane, dirty: false }
    }
}

impl ClaudecodePlugin {
    /// A person placed pane `sid` at `at` (unix seconds): it stays there,
    /// and is judged by the model it runs from now on.
    pub(super) fn picked_by_hand(&mut self, host: &dyn PluginHost, sid: u64, at: i64) {
        self.picks.note(sid, at);
        let unmarked = self.fable_need.forget(sid);
        // a move the refusal path announced before the pick is not made
        if let Some(t) = self.stranded.get_mut(&sid) {
            t.told = None;
        }
        host.log(LogLevel::Info, "quota.picked_by_hand", &format!("sid={sid} at={at} fable_mark_dropped={unmarked}"));
        self.persist_picks(host);
        self.persist_fable_need(host);
    }

    /// The one question every automatic move asks first: does pane
    /// `sid` stay where a person put it?  A refusal newer than the pick,
    /// of the model it runs, ends the pick, and the pane is judged as
    /// any other from then on.
    pub(super) fn left_where_picked(&mut self, host: &dyn PluginHost, sid: u64, meta: &BindMeta, model: Option<&str>, result: &ScanResult) -> bool {
        if self.picks.at(sid).is_none() {
            return false;
        }
        let refusals = [meta.refused_at.as_ref(), result.agent_refused.get(&sid)];
        let Some(r) = self.picks.lifted_by(sid, model, refusals) else { return true };
        let line = format!("sid={sid} on P{}: refused {} at {} after the pick", meta.profile_num, r.model, r.at);
        host.log(LogLevel::Info, "quota.pick_lifted", &line);
        self.picks.release(sid);
        false
    }

    /// The `/model` confirmations the keyboard sent since the last pass,
    /// each a pick of the pane it was typed in.
    pub(super) fn take_model_picks(&mut self, host: &dyn PluginHost) {
        for (sid, at) in super::model_guard::take_confirmed() {
            self.picked_by_hand(host, sid, at);
        }
    }

    pub(super) fn load_picks(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = std::fs::read_to_string(dir.join(FILE)) {
            self.picks = Picks::decode(&text);
        }
    }

    pub(super) fn persist_picks(&mut self, host: &dyn PluginHost) {
        let Some(text) = self.picks.changed() else { return };
        let Ok(dir) = host.state_dir() else { return };
        if let Err(e) = std::fs::write(dir.join(FILE), text) {
            host.log(LogLevel::Warn, "quota.picks_persist_failed", &format!("{e}"));
        }
    }
}
