//! Live placements the table made on an account at its last percent for
//! the newcomer's class while another account had room for it
//! (`Placed::last`): kept from the pick until the caller acts on it, then
//! handed to the ladder, which rolls the table back for any one.  A pick
//! the caller drops placed nothing and is not handed on.

/// Picks waiting for the caller at most, and placements for the ladder.
const CAP: usize = 16;
/// A pick and the caller's use of it come in one call chain: a use this
/// long after the pick still matches it, seconds.
const MATCH_S: i64 = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Lasts {
    picked: Vec<(i64, u8)>,
    used: Vec<i64>,
}

impl Lasts {
    /// The live table picked `to` at `now`, at its last percent.
    pub(super) fn picked(&mut self, to: u8, now: i64) {
        self.picked.retain(|(at, _)| now - at <= MATCH_S);
        if self.picked.len() >= CAP {
            self.picked.remove(0);
        }
        self.picked.push((now, to));
    }

    /// The caller placed live work on `to` at `now`: a pick at the last
    /// percent it matches becomes a placement for the ladder.
    pub(super) fn used(&mut self, to: u8, now: i64) {
        let Some(i) = self.picked.iter().position(|(at, t)| *t == to && (0..=MATCH_S).contains(&(now - at))) else { return };
        self.picked.remove(i);
        if self.used.len() >= CAP {
            self.used.remove(0);
        }
        self.used.push(now);
    }

    /// The placements since the last call, oldest first: when each was made.
    pub(super) fn take(&mut self) -> Vec<i64> {
        std::mem::take(&mut self.used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sched_route_last_pick_counts_only_once_the_caller_uses_it() {
        let mut l = Lasts::default();
        l.picked(3, 100);
        assert!(l.take().is_empty(), "a pick the caller may still drop is not counted");
        l.used(4, 101);
        assert!(l.take().is_empty(), "another account is not the pick");
        l.used(3, 101);
        assert_eq!(l.take(), vec![101]);
        l.used(3, 102);
        assert!(l.take().is_empty(), "a pick is used once");
        l.picked(5, 200);
        l.used(5, 200 + MATCH_S + 1);
        assert!(l.take().is_empty(), "a use long after the pick is another placement");
        for k in 0..40 {
            l.picked(6, 300 + k);
            l.used(6, 300 + k);
        }
        assert_eq!(l.take().len(), CAP, "bounded");
    }
}
