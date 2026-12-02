//! What a person sets for the ladder in the settings file, applied on
//! each scan before anything else: a rollback `sched.gate_rollback`,
//! the cap `sched.ladder_max`, then a reset `sched.gate_reset`.
//!
//! The cap holds a ladder above it at it and lets none climb past it;
//! each change is logged once as `sched.gate.capped max=<step>
//! by=setting`.  A rollback stamp newer than the last one applied rolls
//! the ladder back as a rollback condition does, logged as
//! `sched.exec.rollback reason=manual:<word>`, and every session told of
//! a switch is told to carry on.  The applied stamp is kept in
//! `gate.txt`, so a restart neither applies it again nor forgets it.

use marspot_term::id_hash::IdMap;

use marspot::settings::SchedSettings;
use marspot_agent::sched::level2::ladder::{LADDER_MAX, Step, Word};

use super::super::allocation_adapter::Allocation;
use super::super::allocation_inputs::Snapshot;
use super::super::allocation_more::Hold;
use super::Exec;

/// The ladder's settings as one scan reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::plugins::claudecode) struct Person {
    /// `sched.gate_reset`.
    pub reset: Option<i64>,
    /// `sched.gate_rollback`: the stamp and its word.
    pub rollback: Option<(i64, Word)>,
    /// `sched.ladder_max`, no higher than `LADDER_MAX`.
    pub cap: Step,
}

impl Default for Person {
    fn default() -> Person {
        Person { reset: None, rollback: None, cap: LADDER_MAX }
    }
}

impl Person {
    pub(in crate::plugins::claudecode) fn of(s: &SchedSettings) -> Person {
        let reset = s.overrides.iter().find(|(k, _)| k == "gate_reset").map(|(_, v)| *v as i64);
        let rollback = s.gate_rollback.as_ref().map(|(at, w)| (*at, Word::new(w)));
        Person { reset, rollback, cap: Step::cap_of(s.ladder_max.as_deref()) }
    }
}

impl Exec {
    /// A rollback, the cap and a reset, in that order: a ladder rolled
    /// back from c or above tells its sessions before a cap could hold it
    /// at b, and a reset stamped after a rollback read on the same scan
    /// releases it.
    pub(super) fn take_person(&mut self, a: &mut Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>, p: &Person, log: &mut Vec<(&'static str, String)>) {
        if let Some((stamp, word)) = p.rollback {
            let c = self.ladder.manual(stamp, word, snap.now);
            if c.is_some_and(|c| c.from >= Step::C) {
                self.answer_all(a, holds, snap, "rolled_back", log);
            }
            self.changed(c, log);
        }
        let held = self.ladder.cap(self.top.min(p.cap));
        if p.cap != self.capped {
            self.capped = p.cap;
            log.push(("sched.gate.capped", format!("max={} by=setting held={} {}", self.top.min(p.cap).word(), u8::from(held), self.ladder.words())));
        }
        self.take_reset(p.reset, snap.now, log);
    }

    /// A person's reset stamp newer than the last one applied.
    fn take_reset(&mut self, stamp: Option<i64>, now: i64, log: &mut Vec<(&'static str, String)>) {
        let Some(stamp) = stamp.filter(|s| *s > self.ladder.reset_at) else { return };
        let was = self.ladder.words();
        self.ladder.reset(now, stamp);
        log.push(("sched.gate.reset", format!("stamp={stamp} was {was}")));
    }
}
