//! An account's cycle closing: at its renewals, and at the end of the
//! records for an account whose week is spent; every account's state at
//! the end of the records.

use super::super::fable_lapse::fable_lapse;
use super::{End, SPENT, W, WEEK};
use crate::quota::{EPS, KAPPA_FABLE};

/// One account's cycle, closed at a renewal or at the end of the records.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct Cycle {
    pub at: i64,
    pub id: u8,
    /// Week and Fable window left.
    pub week: f64,
    pub fable: f64,
    /// What other models took of its `Phi` in the cycle, all of it and
    /// beyond level 1's spare.
    pub taken: f64,
    pub taken_reserve: f64,
    /// Fable demand of its panes it left unserved in the cycle.
    pub unmet_f: f64,
    /// The Fable counted lapsed and stranded there; both zero when only
    /// the week renews.
    pub lapsed: f64,
    pub stranded: f64,
}

impl Cycle {
    /// The Fable work holding back the reserve would have saved.  Other
    /// models taking the week leave the window as it was and turn its
    /// lapse into stranded window, so only the stranded part, up to the
    /// reserve taken, is theirs: the lapse is window Fable work could
    /// still have used, and holding the reserve back only adds to it.
    /// Stranded window is work lost only where Fable work waited for it:
    /// with no Fable demand unserved, holding the reserve back moves the
    /// window from stranded to lapsed and saves nothing.
    pub fn for_want_of_reserve(&self) -> f64 {
        self.stranded.min(self.taken_reserve).min(self.unmet_f)
    }
}

impl W {
    pub(super) fn renew(&mut self, now: i64) {
        for a in &mut self.accs {
            let (lapsed, stranded) = if now >= a.renew_f { (fable_lapse(&a.q), a.q.f.max(0.0) - fable_lapse(&a.q)) } else { (0.0, 0.0) };
            if now >= a.renew_f || now >= a.renew {
                self.out.cycles.push(Cycle { at: now, id: a.q.id, week: a.q.r.max(0.0), fable: a.q.f.max(0.0), taken: a.taken, taken_reserve: a.taken_reserve, unmet_f: a.unmet_f, lapsed, stranded });
                (a.taken, a.taken_reserve, a.unmet_f) = (0.0, 0.0, 0.0);
            }
            if now >= a.renew_f {
                self.out.fable_lapsed += lapsed;
                self.out.fable_stranded += stranded;
                self.out.lost_inside += lapsed + stranded;
                a.q.f = KAPPA_FABLE;
                a.renew_f += WEEK;
            }
            if now >= a.renew {
                self.out.week_lapsed += a.q.r.max(0.0);
                a.q.r = 1.0;
                a.renew += WEEK;
            }
            a.q.t = (a.renew - now) as f64 / 3600.0;
            a.q.tf = (a.renew_f - now) as f64 / 3600.0;
            a.q.open = a.q.r > EPS;
        }
    }

    /// The records end at `end`.
    pub(super) fn close(&mut self, end: i64) {
        // the window has not renewed: what Fable could still use of it has
        // not lapsed (the closed loop counts no lapse at its end either), the
        // window beyond the spent week is stranded
        for a in &self.accs {
            if a.q.r < SPENT {
                let stranded = a.q.f.max(0.0) - fable_lapse(&a.q);
                self.out.fable_stranded += stranded;
                self.out.cycles.push(Cycle { at: end, id: a.q.id, week: a.q.r, fable: a.q.f.max(0.0), taken: a.taken, taken_reserve: a.taken_reserve, unmet_f: a.unmet_f, lapsed: 0.0, stranded });
            }
            let beyond = a.q.f.max(0.0) - fable_lapse(&a.q);
            self.out.ends.push(End { id: a.q.id, week: a.q.r, fable: a.q.f.max(0.0), beyond, certain: a.renew >= a.renew_f, taken_reserve: a.taken_reserve, unmet_f: a.unmet_f });
        }
    }
}
