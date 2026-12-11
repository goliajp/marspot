//! The switches the planner proposes in a replay, before the executor's
//! daily limit holds any of them back.

use std::collections::HashMap;

use super::Look;

const DAY_S: i64 = 86_400;

/// One distinct switch the planner proposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct Proposal {
    /// The first look at which the executor would have acted on it.
    pub at: i64,
    pub sid: u64,
    /// It averts a refusal soon at every look the executor would have
    /// acted on it: one read as not exempt at any of them counts.
    pub exempt: bool,
    /// The fleet's daily limit held it at some look and it was never made.
    pub held: bool,
}

/// The distinct switches in `looks`.  A switch is one pane's move from
/// one account to another, handed over by consecutive passes: it stays
/// the same switch while every pass hands it over again, however many
/// looks the executor takes at it, and ends at the first pass that does
/// not hand it over, or when it is made.  It is proposed at the first
/// look at which the executor would act on it; a switch whose window
/// never opened on an unattended pane on `from` is not proposed.
pub(in super::super) fn proposals(looks: &[Look]) -> Vec<Proposal> {
    // per pane: the switch it is in, the last pass that handed it over,
    // its proposal once there is one, whether the limit held it, whether it was made
    let mut cur: HashMap<u64, (u8, u8, usize, Option<usize>, bool, bool)> = HashMap::new();
    let mut out: Vec<Proposal> = Vec::new();
    for l in looks {
        let same = cur.get(&l.sid).is_some_and(|c| c.0 == l.from && c.1 == l.to && l.pass <= c.2 + 1 && !c.5);
        if !same {
            cur.insert(l.sid, (l.from, l.to, l.pass, None, false, false));
        }
        let c = cur.get_mut(&l.sid).expect("just set");
        c.2 = l.pass;
        if l.act && c.3.is_none() {
            c.3 = Some(out.len());
            out.push(Proposal { at: l.at, sid: l.sid, exempt: l.exempt, held: false });
        }
        c.4 |= l.capped;
        c.5 |= l.made;
        if let Some(k) = c.3 {
            out[k].held = c.4 && !c.5;
            out[k].exempt &= !l.act || l.exempt;
        }
    }
    out
}

/// Most of `at` inside any 24 hours, the window the shell's executor
/// and the planner's input count the fleet's day over.
pub(in super::super) fn most_in_a_day(at: impl Iterator<Item = i64>) -> usize {
    let mut v: Vec<i64> = at.collect();
    v.sort_unstable();
    let mut first = 0;
    let mut most = 0;
    for (k, t) in v.iter().enumerate() {
        while t - v[first] >= DAY_S {
            first += 1;
        }
        most = most.max(k + 1 - first);
    }
    most
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    fn look(pass: usize, at: i64, sid: u64, to: u8) -> Look {
        Look { pass, at, sid, from: 1, to, act: true, ..Look::default() }
    }

    #[test]
    fn sched_replay_counts_a_day_as_any_24_hours() {
        assert_eq!(most_in_a_day(std::iter::empty()), 0);
        // a switch 24 hours after another is in the next day
        assert_eq!(most_in_a_day([0, H, 23 * H, 24 * H, 47 * H].into_iter()), 3);
        assert_eq!(most_in_a_day([30 * H, 0, 24 * H - 1, 10 * H].into_iter()), 3);
        // nine in 33 hours with at most five in any 24
        let v = [0, 1, 2, 3, 4, 24 * H, 24 * H + 1, 30 * H, 33 * H];
        assert_eq!(most_in_a_day(v.into_iter()), 5);
    }

    #[test]
    fn sched_replay_a_switch_held_over_many_passes_is_proposed_once() {
        // held by the limit at every look of five passes, two looks a pass
        let mut v = Vec::new();
        for pass in 1..=5 {
            for at in [pass as i64 * 300, pass as i64 * 300 + 60] {
                v.push(Look { capped: true, ..look(pass, at, 7, 2) });
            }
        }
        assert_eq!(proposals(&v), vec![Proposal { at: 300, sid: 7, exempt: false, held: true }]);
        // made at last: proposed once, not held back
        v.push(Look { made: true, ..look(6, 1800, 7, 2) });
        assert_eq!(proposals(&v), vec![Proposal { at: 300, sid: 7, exempt: false, held: false }]);
    }

    #[test]
    fn sched_replay_a_switch_starts_again_after_a_pass_without_it_or_a_new_target() {
        let v = [
            // window not yet open: handed over, not proposed
            Look { act: false, ..look(1, 0, 7, 2) },
            look(2, 300, 7, 2),
            // nobody can act at pass 3 (the user is at the pane): still the same switch
            Look { act: false, ..look(3, 600, 7, 2) },
            look(4, 900, 7, 2),
            // pass 5 does not hand it over: pass 6's is another switch
            look(6, 1500, 7, 2),
            // a new target is another switch
            look(7, 1800, 7, 3),
            // another pane's switch counts apart
            Look { exempt: true, ..look(7, 1800, 8, 3) },
        ];
        let at: Vec<(i64, u64, bool)> = proposals(&v).iter().map(|p| (p.at, p.sid, p.exempt)).collect();
        assert_eq!(at, vec![(300, 7, false), (1500, 7, false), (1800, 7, false), (1800, 8, true)]);
        // read as not exempt at a later look it would have been acted on: counted
        let v = [Look { exempt: true, ..look(1, 0, 7, 2) }, Look { act: false, ..look(2, 300, 7, 2) }, Look { capped: true, ..look(3, 600, 7, 2) }, Look { exempt: true, made: true, ..look(4, 900, 7, 2) }];
        assert_eq!(proposals(&v), vec![Proposal { at: 0, sid: 7, exempt: false, held: false }]);
        let v = [Look { exempt: true, ..look(1, 0, 7, 2) }, Look { act: false, ..look(2, 300, 7, 2) }];
        assert!(proposals(&v)[0].exempt, "a look it would not be acted on does not count");
        // a made switch handed over again is another one
        let v = [Look { made: true, ..look(1, 0, 7, 2) }, look(1, 60, 7, 2)];
        assert_eq!(proposals(&v).len(), 2);
    }
}
