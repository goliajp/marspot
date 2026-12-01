//! Why each planned switch is in the plan: what it changes of J.
//!
//! A switch's change is J of the plan less J of the plan with that switch
//! and the pane's later ones left out, term by term, all three scenarios
//! run on one grid.  The reason named is the term the switch lowers
//! most: a refusal avoided (`c`), lapse avoided (`a`), attended waiting
//! avoided (`b`), or quota kept for the end of the horizon (`e`).  A
//! switch whose J does not fall gains nothing by the objective, whatever
//! the money and stall hours that still decide said.

use std::fmt::Write;

use super::ctx::Ctx;
use super::grid::Grid;
use super::objective::{J, LOW, Params};
use super::sim::Sim;
use super::{Input, Plan, Sched};

/// One planned switch's change of J, weeks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Why {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub order: u8,
    /// J with the switch less J without it.
    pub dj: J,
}

impl Why {
    /// The term the switch lowers most, or `no_gain`.
    pub fn word(&self) -> &'static str {
        let d = &self.dj;
        if d.total >= -1e-9 {
            return "no_gain";
        }
        let terms = [(d.c, "refusal_avoided"), (d.a, "lapse_avoided"), (d.b, "wait_avoided"), (d.e, "value_kept")];
        terms.iter().min_by(|x, y| x.0.total_cmp(&y.0)).filter(|t| t.0 < -1e-9).map_or("switch_cost_only", |t| t.1)
    }

    /// `sched.plan.why`: the switch, its reason and the change of each
    /// term in points (`d` and `g` are nothing yet).
    pub fn line(&self, plan_id: u64) -> String {
        let d = &self.dj;
        let mut s = format!("plan={:08x} sw={}:P{}>P{}#{} why={}", plan_id as u32, self.sid, self.from, self.to, self.order, self.word());
        for (k, v) in [("dJ", d.total), ("dJa", d.a), ("dJb", d.b), ("dJc", d.c), ("dJe", d.e), ("dJf", d.f)] {
            let p = 100.0 * v;
            let _ = write!(s, " {k}={}{:.2}", if p >= 0.005 { "+" } else if p > -0.005 { "" } else { "-" }, p.abs());
        }
        s
    }
}

fn j_of(c: &Ctx, s: &mut Sim, w: &Params, scheds: &[Sched]) -> J {
    let mut runs = [Default::default(); 3];
    for (r, band) in runs.iter_mut().zip([LOW, 0, 1]) {
        s.run(c, scheds, band);
        *r = s.j;
    }
    J::of(w, [&runs[0], &runs[1], &runs[2]])
}

fn minus(a: &J, b: &J) -> J {
    J { total: a.total - b.total, a: a.a - b.a, b: a.b - b.b, c: a.c - b.c, d: a.d - b.d, e: a.e - b.e, f: a.f - b.f, g: a.g - b.g, h: a.h - b.h }
}

/// Each switch of `plan` over `input` with its change of J, in the plan's order.
pub fn reasons(input: &Input, plan: &Plan) -> Vec<Why> {
    if plan.switches.is_empty() || plan.scheds.len() != input.panes.len() {
        return Vec::new();
    }
    let g = Grid::new(input);
    let c = Ctx::new(input, &g);
    let mut sim = Sim::new(&c);
    let w = Params::of(input.limits.profile);
    let with = j_of(&c, &mut sim, &w, &plan.scheds);
    let mut out = Vec::with_capacity(plan.switches.len());
    for s in &plan.switches {
        let Some(p) = input.panes.iter().position(|x| x.sid == s.sid) else { continue };
        let mut without = plan.scheds.clone();
        without[p].n = without[p].n.min(s.order);
        let dj = minus(&with, &j_of(&c, &mut sim, &w, &without));
        out.push(Why { sid: s.sid, from: s.from, to: s.to, order: s.order, dj });
    }
    out
}

#[cfg(test)]
#[path = "why_tests.rs"]
mod tests;
