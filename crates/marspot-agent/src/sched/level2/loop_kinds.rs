//! The closed loop's worlds: which panes need the restricted window
//! and how much of their use is the plain class, how the recorded fleet
//! hours are scaled, whether someone attends a pane, whether credits
//! accounts with credits run beside the fleet.
//!
//! `OLD` is the loop as its digests were recorded.  `BASE` adds an
//! attended pane and the credits accounts.  `PURE` makes the two largest
//! panes Fable-only (their plain share dropped), two more mixed, and
//! doubles the restricted hours, so the Fable window is the scarce one.
//! `SLACK` is `PURE` with half the plain hours: accounts come to a
//! renewal with more week left than Fable can use, so the week lapsing
//! and the Fable window lapsing come apart.

use super::oracle_tests::Rng;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Plain,
    /// The restricted window and the plain class.
    Mixed,
    /// The restricted window only.
    Fable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct World {
    pub name: &'static str,
    pub kinds: [Kind; 8],
    /// The recorded hours times these, `[restricted, plain]`.
    pub scale: [f64; 2],
    pub attended: bool,
    pub credits: bool,
}

use Kind::{Fable, Mixed, Plain};

const MIXED_TWO: [Kind; 8] = [Mixed, Mixed, Plain, Plain, Plain, Plain, Plain, Plain];
const FABLE_TWO: [Kind; 8] = [Fable, Fable, Mixed, Mixed, Plain, Plain, Plain, Plain];

impl World {
    pub const OLD: World = World { name: "old", kinds: MIXED_TWO, scale: [1.0, 1.0], attended: false, credits: false };
    pub const BASE: World = World { name: "base", attended: true, credits: true, ..World::OLD };
    pub const PURE: World = World { name: "pure", kinds: FABLE_TWO, scale: [2.0, 1.0], ..World::BASE };
    pub const SLACK: World = World { name: "slack", scale: [2.0, 0.5], ..World::PURE };
}

/// Someone at the desk in an hour, and which pane they attend.  A desk
/// hour is drawn with even odds; the pane attended is drawn by its share
/// of the fleet's use.  From a stream of its own, so the demand and the
/// rests draw what they drew before, and both policies meet the same
/// hours.  Both are assumptions: the shell's attended state (focus, a
/// key in the last ten minutes) is not recorded.
#[derive(Clone)]
pub(super) struct Desk(Rng);

const AT_DESK: f64 = 0.5;

impl Desk {
    pub(super) fn new(seed: u64) -> Desk {
        Desk(Rng(seed ^ 0xA77E_2D3D_0000_C0DE))
    }

    /// The pane attended this hour, if any, by `share`.
    pub(super) fn hour(&mut self, share: &[f64]) -> Option<usize> {
        let (at, mut pick) = (self.0.next(), self.0.next() * share.iter().sum::<f64>());
        if at >= AT_DESK {
            return None;
        }
        for (k, s) in share.iter().enumerate() {
            if pick < *s {
                return Some(k);
            }
            pick -= s;
        }
        Some(share.len() - 1)
    }
}
