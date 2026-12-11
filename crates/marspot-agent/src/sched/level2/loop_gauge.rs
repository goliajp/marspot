//! The closed loop's measure in J's terms.
//!
//! A renewal's lapse is charged per account: the week left at the
//! renewal counts only against demand this account could have served
//! since its last renewal (plain use while it had week, restricted use
//! while it had Fable window too), and the Fable window left only
//! against restricted use short while it had that window.  A unit of
//! short demand is charged to one lapse at most (`loop_match`).  Demand
//! short while no account could serve it lapses nothing that could have
//! been used and is not charged.  Only the counted week's renewals are
//! charged, against demand short in either week.
//!
//! The week's total: rewrites of switches and refusals, the week lapse
//! charged, `beta` times the Fable lapse charged, `eta` times the use
//! attended panes waited for, `gamma` times the credits paid
//! (`Week::total_bare`).  `Week::total` prices every point of the week
//! left at the counted renewals at one, as the plan's money does: the
//! week lapse charged against short demand is replaced by all the week
//! that lapsed, so no point is charged twice.  The Fable window term is
//! kept beside it in both.  The old measure (`Week::money`) is kept
//! beside them.

use super::fable_lapse::fable_lapse;
use super::loop_match::{Lapse, matched};
use super::loop_world::Week;
use super::objective::Params;
use crate::quota::Quant;

const EPS: f64 = 1e-12;

#[derive(Clone)]
pub(super) struct Gauge {
    /// Short demand by step, `[restricted, plain]`.
    short: Vec<[f64; 2]>,
    /// Per account: the step its period began, the step its Fable
    /// window ran out in it.
    start: [usize; 8],
    phi_out: [Option<usize>; 8],
    week: Vec<Lapse>,
    fable: Vec<Lapse>,
}

impl Gauge {
    pub(super) fn new(steps: usize) -> Gauge {
        Gauge { short: Vec::with_capacity(steps), start: [0; 8], phi_out: [None; 8], week: Vec::new(), fable: Vec::new() }
    }

    fn step(&self) -> usize {
        self.short.len()
    }

    /// Before a step is served: which accounts have no Fable window left.
    pub(super) fn watch(&mut self, acc: &[(Quant, i64)]) {
        let s = self.step();
        for (j, (q, _)) in acc.iter().enumerate() {
            if self.phi_out[j].is_none() && q.f.min(q.r) <= EPS {
                self.phi_out[j] = Some(s);
            }
        }
    }

    /// Account `j` renews with `q` left; `counted`: in the counted week.
    pub(super) fn renew(&mut self, j: usize, q: &Quant, counted: bool) {
        let s = self.step();
        if counted {
            let (w, f) = (q.r.max(0.0), fable_lapse(q));
            self.week.push(Lapse { amount: w, span: [(self.start[j], self.phi_out[j].unwrap_or(s)), (self.start[j], s)] });
            self.fable.push(Lapse { amount: f, span: [(self.start[j], s), (0, 0)] });
        }
        self.start[j] = s;
        self.phi_out[j] = None;
    }

    /// A step served: the short demand of the fleet's panes.
    pub(super) fn served(&mut self, short: [f64; 2]) {
        self.short.push(short);
    }

    /// Short demand by step and the Fable lapses logged so far.
    pub(super) fn fable_parts(&self) -> (&[[f64; 2]], &[Lapse]) {
        (&self.short, &self.fable)
    }

    /// The charged lapses and the total, into `w`.
    pub(super) fn finish(&self, w: &mut Week) {
        let p = Params::STEADY;
        w.lapse_w_charged = matched(&self.short, &self.week);
        w.lapse_f_charged = matched(&self.short, &self.fable);
        w.total_bare = w.switch_rw + w.refusal_rw + w.lapse_w_charged + p.beta * w.lapse_f_charged + p.eta * w.unmet_att + p.gamma * w.credits;
        w.total = w.total_bare - w.lapse_w_charged + w.lapse_w;
    }
}
