//! The pane plan's side of the executor: what each pass hands it, and
//! the small helpers of the plan that touch the shell.

use marspot_term::id_hash::IdMap;
use std::path::Path;

use marspot_agent::sched::drive::notices;
use marspot_agent::sched::level2::{FableGuard, Limits};

use super::super::allocation_adapter::Allocation;
use super::super::allocation_exec::{Exec, Order, Person, Scan, Watch};
use super::super::allocation_inputs::Snapshot;
use super::super::allocation_level1::Inputs as ClassInputs;
use super::super::allocation_more::Hold;
use super::PanePlan;

/// The executor, the switches it watches and the waits strict
/// protection would impose, from the last pass, and the limits they
/// were planned under.
pub(super) struct ExecRun {
    pub exec: Exec,
    pub watch: Vec<Watch>,
    pub waits: Vec<u64>,
    limits: Limits,
}

impl ExecRun {
    pub(super) fn new(state_root: &Path) -> ExecRun {
        let exec = Exec::load(state_root, super::super::rooms::unix_now());
        ExecRun { exec, watch: Vec::new(), waits: Vec::new(), limits: Limits::default() }
    }

    /// The limits a pass plans under: a live executor follows a plan
    /// that protects Fable only from step E.
    pub(super) fn limits(&mut self, mut lim: Limits) -> Limits {
        if self.exec.live() && !self.exec.ladder.protects() {
            lim.fable = FableGuard::Price;
        }
        self.limits = lim;
        lim
    }
}

impl PanePlan {
    /// The executor on this scan: the switches for the main thread, and
    /// whether it acts.  A switch it called off pins its pane, and so
    /// does a person placing a pane by hand, for as long as that holds.
    pub(in crate::plugins::claudecode) fn execute(&mut self, a: &mut Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>, setting_live: bool, person: Person) -> (Vec<Order>, bool, Vec<(&'static str, String)>) {
        let mut log = Vec::new();
        let now = snap.now;
        let unforeseen = self.refusals.unforeseen(now);
        let refused = self.refusals.take_new();
        let r = &mut self.run;
        let scan = Scan { watches: &r.watch, lim: &r.limits, unforeseen, refused: &refused, waits: &r.waits, setting_live, person, full: self.full };
        let orders = r.exec.step(a, snap, holds, &scan, &mut log);
        for sid in self.run.exec.cancelled.iter().copied().chain(super::super::allocation_exec::picked_sids()) {
            self.drive.standing.pin(sid, now);
        }
        self.refusals.handed(self.run.exec.handed.now.iter(), now);
        self.drive.hold(&notices::holds(self.run.exec.told_until(), &self.run.watch, self.run.exec.live(), now));
        (orders, self.run.exec.live(), log)
    }
}

pub(super) fn offers_digest(ci: &ClassInputs) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}", ci.offers).hash(&mut h);
    h.finish()
}

pub(super) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}
