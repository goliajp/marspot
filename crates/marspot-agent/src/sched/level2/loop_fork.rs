//! Forks of the closed loop: a copy of a run from before one of its
//! steps, with some resting switches held off until their targets renew.

use super::loop_run::Loop;
use super::loop_world::STEP;

/// A switch a fork holds off until `renew`, its target's next renewal,
/// has run: pane `k`'s move from `from` onto `to`, or with `k` None
/// every pane's move onto `to` from any source.  A move a refusal forces
/// can still land on `to`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hold {
    pub k: Option<usize>,
    pub from: u8,
    pub to: u8,
    pub renew: i64,
}

/// The fork from `snap` with `holds` on, stepped past the last of their
/// renewals, and how many switches it made from `snap` on.  A pane takes
/// one hold at most.
pub(super) fn held(snap: &Loop, holds: &[Hold]) -> (Loop, usize) {
    let mut f = snap.clone();
    let mut taken = vec![false; f.panes.len()];
    for h in holds {
        let ks: Vec<usize> = h.k.map_or_else(|| (0..f.panes.len()).collect(), |k| vec![k]);
        for k in ks {
            assert!(!taken[k], "pane {k} held twice in one fork");
            taken[k] = true;
            f.panes[k].held = (h.renew + STEP, if h.k.is_some() { h.from } else { 0 }, h.to);
        }
    }
    let end = holds.iter().map(|h| h.renew).max().unwrap_or(snap.now);
    let n0 = f.moved.len();
    while f.now <= end {
        f.step();
    }
    let n = f.moved.len() - n0;
    (f, n)
}

/// When account `id` renews next.
pub(super) fn renew_of(l: &Loop, id: u8) -> i64 {
    l.acc.iter().find(|a| a.0.id == id).expect("account").1
}
