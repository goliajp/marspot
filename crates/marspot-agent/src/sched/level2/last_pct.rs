//! An account read at its last percent for the pane's class
//! (`waste::at_last`: the feed rounds down, so 99% may leave nothing) is
//! no target while another account passing the other filters is not,
//! as in today's rule and the routing table.  A return at a renewal is
//! not held back by it: the account is full again then.

use super::grid::Grid;
use super::{Input, Pane};
use crate::quota::{Class, waste};

impl Grid {
    /// Every filter but how long the target lasts.
    pub fn admits(&self, input: &Input, p: usize, j: usize) -> bool {
        if !self.admits_read(input, p, j) {
            return false;
        }
        let last = |k: usize| waste::at_last(&input.accounts[k].q, class_of(&input.panes[p]), Some(input.window_full));
        !last(j) || !(0..input.accounts.len()).any(|k| k != j && !last(k) && self.admits_read(input, p, k))
    }
}

fn class_of(p: &Pane) -> Class {
    if p.restricted { Class::Restricted } else { Class::Plain }
}
