//! Whose child each pane is, as the core knows it, and how many
//! children each top pane has.
//!
//! Every pane with a parent counts, shown in a window or not.  This is
//! the one record of whose child a pane is: the sidebar's tree, the
//! strip's rows, the title's `+N` and the helper panel are all read
//! from it, so none of them can list a child the others do not.

use marspot_term::id_hash::{IdMap, IdSet};
use std::collections::VecDeque;

use marspot_term::session_registry;

use super::Dismissed;

/// Panes nest two deep; a chain that loops ends here.
const WALK_MAX: usize = 16;
/// Panes remembered as ended, until the shell says so of their rows.
const ENDED_CAP: usize = 64;

#[derive(Default)]
pub(crate) struct Family {
    pub(crate) parents: IdMap<u64, u64>,
    /// What each pane's directory is called, as the registry said when
    /// it was counted: a row the shell said nothing of yet is named so.
    pub(crate) names: IdMap<u64, String>,
    /// The strip rows the user cleared.
    pub(crate) dismissed: Dismissed,
    /// Panes that ended here, the last at the back: a helper's row stays
    /// listed, as gone, while the shell has not said so yet.
    pub(crate) ended: VecDeque<u64>,
    /// The parents are those of the panes now.
    pub(crate) counted: bool,
    /// What the panel about to open is of.
    pub(crate) opening: u64,
    /// Shadow panes the panel failed to move to a window, until tried again.
    pub(crate) unmoved: IdSet<u64>,
    /// The panes in no window as last written for the next boot.
    recorded: Option<Vec<u64>>,
    /// Bumped on every change of a parent or a count.
    changes: u64,
}

impl Family {
    /// `sid` is the child of `parent` now, or of none (0).
    pub(crate) fn adopted(&mut self, sid: u64, parent: u64) {
        if parent == 0 {
            self.parents.remove(&sid);
        } else {
            self.parents.insert(sid, parent);
        }
        self.changes += 1;
    }

    /// Pane `sid` is over: it is counted under nobody.
    pub(crate) fn forget(&mut self, sid: u64) {
        self.parents.remove(&sid);
        self.names.remove(&sid);
        self.dismissed.ended(sid);
        if !self.ended.contains(&sid) {
            if self.ended.len() >= ENDED_CAP {
                self.ended.pop_front();
            }
            self.ended.push_back(sid);
        }
        self.changes += 1;
    }

    /// The user cleared the row of `sid` in its run `run`.
    pub(crate) fn dismiss(&mut self, sid: u64, run: u64) {
        self.dismissed.add(sid, run);
        self.changes += 1;
    }

    /// Follow the runs the shell describes now (`run_of`: None when it
    /// describes the pane in no record); `live`: the pane is in a window
    /// or the shadows now, not as last counted, since a restored window
    /// comes after the count; `told`: it said all it had to.  A pane
    /// remembered as ended that the shell, having told all, describes no
    /// more is forgotten.
    pub(crate) fn follow_runs(&mut self, run_of: impl Fn(u64) -> Option<u64>, live: impl Fn(u64) -> bool, told: bool) {
        let mut changed = self.dismissed.follow(&run_of, live, told);
        let before = self.ended.len();
        self.ended.retain(|sid| !told || run_of(*sid).is_some());
        changed |= self.ended.len() != before;
        if changed {
            self.changes += 1;
        }
    }

    /// Whether pane `sid` ended here.
    pub(crate) fn ended(&self, sid: u64) -> bool {
        self.ended.contains(&sid)
    }

    /// Each top pane with panes under it, once, in the order of their
    /// session ids.
    pub(crate) fn roots(&self) -> Vec<u64> {
        let mut roots: Vec<u64> = self.parents.keys().map(|s| self.root(*s)).filter(|r| !self.parents.contains_key(r)).collect();
        roots.sort_unstable();
        roots.dedup();
        roots
    }

    /// How many times the parents or the counts changed.
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// The panes under `root`, at whatever depth, in the order of their
    /// session ids.
    pub(crate) fn children(&self, root: u64) -> Vec<u64> {
        let mut kids: Vec<u64> = self.parents.keys().copied().filter(|s| *s != root && self.root(*s) == root).collect();
        kids.sort_unstable();
        kids
    }

    /// The pane at the top of `sid`'s chain of parents.
    pub(crate) fn root(&self, sid: u64) -> u64 {
        let mut at = sid;
        for _ in 0..WALK_MAX {
            match self.parents.get(&at) {
                Some(p) => at = *p,
                None => break,
            }
        }
        at
    }

    /// `hidden` sorted, when it is not what was last written for the
    /// next boot; it is taken as written.
    pub(crate) fn take_record(&mut self, hidden: &[u64]) -> Option<Vec<u64>> {
        let mut now = hidden.to_vec();
        now.sort_unstable();
        (self.recorded.as_ref() != Some(&now)).then(|| {
            self.recorded = Some(now.clone());
            now
        })
    }

    pub(crate) fn counted(&self) -> bool {
        self.counted
    }

    /// How many panes are under `root`: as many as [`Self::children`]
    /// lists, counted without a list.
    pub(crate) fn count(&self, root: u64) -> u32 {
        self.count_where(root, |_| true)
    }

    /// How many panes under `root` `keep` keeps, counted without a list.
    pub(crate) fn count_where(&self, root: u64, keep: impl Fn(u64) -> bool) -> u32 {
        self.parents.keys().filter(|s| **s != root && self.root(**s) == root && keep(**s)).count() as u32
    }

    /// Take the panes now: `hidden` in no window, `shown` in one.  A
    /// pane not adopted yet is looked up in the registry, as one a core
    /// finds at boot is, and so is the name of one not named yet.
    pub(crate) fn recount(&mut self, hidden: &[u64], shown: &[u64]) {
        self.dismissed.load_once();
        let all: Vec<u64> = hidden.iter().chain(shown).copied().collect();
        self.parents.retain(|sid, _| all.contains(sid));
        self.names.retain(|sid, _| all.contains(sid));
        // a pane here now has not ended, whatever had its id before: a
        // row cleared of that one is not of this one
        for sid in self.ended.iter().filter(|s| all.contains(s)) {
            self.dismissed.reused(*sid);
        }
        self.ended.retain(|sid| !all.contains(sid));
        self.unmoved.retain(|sid| hidden.contains(sid));
        let base = |p: &str| std::path::Path::new(p).file_name().and_then(|n| n.to_str()).map(str::to_string);
        for sid in &all {
            let unadopted = !self.parents.contains_key(sid);
            if !unadopted && self.names.contains_key(sid) {
                continue;
            }
            let Ok(e) = session_registry::read_session_entry(*sid) else { continue };
            if unadopted && e.shadow_of != 0 {
                self.parents.insert(*sid, e.shadow_of);
            }
            self.names.entry(*sid).or_insert_with(|| base(&e.cwd).unwrap_or_default());
        }
        self.counted = true;
        self.changes += 1;
    }
}

#[cfg(test)]
#[test]
fn helper_family_counts_every_child_shown_or_not() {
    // nothing below reads the registry: every pane is adopted or a top one
    let _sb = marspot_term::test_env::sandbox_state_dir();
    let mut fam = Family::default();
    fam.adopted(5, 1);
    fam.adopted(6, 1);
    // 5 in no window, 6 shown in one, 7 a top pane in no window
    fam.recount(&[5, 7], &[1, 6]);
    assert_eq!((fam.count(1), fam.count(7), fam.count(5)), (2, 0, 0), "the shown child counts, nobody counts itself");
    assert_eq!(fam.children(1), [5, 6], "the same children the count counts");
    fam.adopted(6, 0);
    fam.recount(&[5, 7], &[1, 6]);
    assert_eq!(fam.count(1), 1, "a top pane now");
    fam.recount(&[7], &[1, 6]);
    assert_eq!(fam.count(1), 0, "a child that went is forgotten");
    assert_eq!(fam.children(1), Vec::<u64>::new());
    assert!(!fam.parents.contains_key(&5));
}

#[cfg(test)]
#[test]
fn helper_family_a_reused_id_inherits_no_cleared_row() {
    let _sb = marspot_term::test_env::sandbox_state_dir();
    let mut fam = Family::default();
    fam.adopted(5, 1);
    fam.recount(&[5], &[1]);
    fam.dismiss(5, 77);
    fam.forget(5);
    fam.recount(&[], &[1]);
    assert!(fam.dismissed.holds(5, 77), "the shell may still list the ended pane's row");
    fam.adopted(5, 1);
    fam.recount(&[5], &[1]);
    assert!(!fam.dismissed.holds(5, 77) && !fam.dismissed.holds(5, 0), "a new pane given the id shows");
}
