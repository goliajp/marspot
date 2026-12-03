//! A run priced in J's terms, settled week by week.
//!
//! (a) the week and the Fable window lapsing at renewals, each charged
//! only against short demand its own account could have served (one
//! largest flow over the whole run and both kinds of lapse, so a unit of
//! short demand is charged once, `matching`), the Fable lapse times β;
//! (b) η times the use attended panes waited for, not counting a
//! refused pane's stall, which (c) prices; (c) each refusal at
//! `λ·c_sw + τ_ref·d + ρ_att·att + κ0`; (d) γ times the credits paid, as weeks; (f) each switch
//! at `λ·(c_sw + b) + κ0`, `b` the stall to resume and the turn cut off.
//! `c_sw` is the rewrite of the pane's context while its cache lives
//! (an hour after its last reply), at the fitted shares.  The weeks
//! before `warmup` are run and not counted.

use super::acct::{CHI, Left};
use super::matching::{Lapse, matched_each};
use super::script::WEEK_S;
use super::state::Pane;
use crate::quota::Class;
use crate::sched::level2::objective::Params;
use crate::sched::switch_cost::{BUCKETS, Shares, weeks};

const BIN_S: i64 = 300;
const CACHE_S: i64 = 3600;

/// One week's terms, weeks unless counted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Terms {
    pub lapse_w: f64,
    pub lapse_f: f64,
    pub lapse_w_charged: f64,
    pub lapse_f_charged: f64,
    pub unmet: f64,
    pub unmet_att: f64,
    pub refusals: u32,
    pub refusal_cost: f64,
    pub switches: u32,
    pub switch_cost: f64,
    pub credits: f64,
    pub credits_lapsed: f64,
    pub credited_unmet: f64,
    pub total: f64,
    /// Not terms of J, and not in the digest: the weeks the windowed
    /// accounts served, and the hours windowed panes were open.
    pub used: f64,
    pub pane_h: f64,
    /// Not in the digest either: the Fable window left at renewals past
    /// what the week had left, weeks (Fable room other work stranded).
    pub stranded: f64,
    /// Not in the digest: the refusals and switches at their measured
    /// costs alone (`Params::MEASURED`), whatever profile the run is
    /// priced by.
    pub measured: f64,
}

impl Terms {
    /// The total with refusals and switches at their measured costs.
    pub fn total_measured(&self) -> f64 {
        self.total - self.refusal_cost - self.switch_cost + self.measured
    }
}

/// One refusal or switch and what `J` was charged for it, weeks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Charge {
    pub at: i64,
    pub sid: u64,
    pub switch: bool,
    /// The account it was on then.
    pub on: u8,
    pub fable_main: bool,
    pub helper: bool,
    pub attended: bool,
    /// The context's rewrite before `lambda`; none once its cache is dead.
    pub rewrite: f64,
    /// Its speed then, weeks an hour.
    pub rate: f64,
    pub cost: f64,
}

fn refusal_cost(q: &Params, rewrite: f64, rate: f64, attended: bool) -> f64 {
    q.lambda * rewrite + q.tau_ref_h * rate + if attended { q.rho_att } else { 0.0 } + q.kappa0
}

fn switch_cost(q: &Params, rewrite: f64, rate: f64, cut: f64) -> f64 {
    q.lambda * (rewrite + rate * q.tau_resume_h + cut) + q.kappa0
}

pub struct Price {
    pub params: Params,
    pub shares: Option<[Shares; 4]>,
    pub weeks: Vec<Terms>,
    /// Every refusal and switch, in order.
    pub charges: Vec<Charge>,
    short: Vec<[f64; 2]>,
    lapses: Vec<(usize, bool, Lapse)>,
    /// Per windowed account: the bin its period began, the bin its window ran out.
    start: Vec<usize>,
    phi_out: Vec<Option<usize>>,
}

fn week(t: i64) -> usize {
    (t.max(0) / WEEK_S) as usize
}

impl Price {
    pub fn new(params: Params, shares: Option<[Shares; 4]>, accounts: usize, end: i64) -> Price {
        Price { params, shares, weeks: vec![Terms::default(); week(end - 1) + 1], charges: Vec::new(), short: vec![[0.0; 2]; (end / BIN_S + 1) as usize], lapses: Vec::new(), start: vec![0; accounts], phi_out: vec![None; accounts] }
    }

    fn at(&mut self, t: i64) -> &mut Terms {
        let k = week(t).min(self.weeks.len() - 1);
        &mut self.weeks[k]
    }

    /// What the windowed accounts served from `now` on, and the pane
    /// hours open.
    pub fn load(&mut self, now: i64, served: f64, pane_h: f64) {
        let w = self.at(now);
        w.used += served;
        w.pane_h += pane_h;
    }

    /// The demand short in each five minutes, `[Fable, other]`.
    pub fn short_bins(&self) -> &[[f64; 2]] {
        &self.short
    }

    /// The rewrite of switching `p` at `now`, weeks.
    pub fn rewrite(&self, p: &Pane, now: i64) -> f64 {
        let live = p.last_reply.is_some_and(|t| now - t < CACHE_S);
        if !live {
            return 0.0;
        }
        let class = if p.fable_main { Class::Restricted } else { Class::Plain };
        let sh = self.shares.map(|by| by[BUCKETS.iter().position(|b| p.ctx < *b).unwrap_or(3)]);
        weeks(sh, class, p.ctx)
    }

    /// What was charged from week `first` on.
    pub fn charges_from(&mut self, first: usize) -> Vec<Charge> {
        self.charges.drain(..).filter(|c| week(c.at) >= first).collect()
    }

    fn charge(&mut self, now: i64, p: &Pane, rate: [f64; 2], switch: bool, cost: f64) {
        let rewrite = self.rewrite(p, now);
        self.charges.push(Charge { at: now, sid: p.sid, switch, on: p.on, fable_main: p.fable_main, helper: p.helper, attended: p.attended, rewrite, rate: rate[0] + rate[1], cost });
    }

    pub fn refusal(&mut self, now: i64, p: &Pane, rate: [f64; 2]) {
        let [c, m] = [self.params, Params::MEASURED].map(|q| refusal_cost(&q, self.rewrite(p, now), rate[0] + rate[1], p.attended));
        self.charge(now, p, rate, false, c);
        let t = self.at(now);
        t.refusals += 1;
        t.refusal_cost += c;
        t.measured += m;
    }

    /// A switch of `p` at `now`; `cut`: the use of a turn it cut off, weeks.
    pub fn switch(&mut self, now: i64, p: &Pane, rate: [f64; 2], cut: f64) {
        let [c, m] = [self.params, Params::MEASURED].map(|q| switch_cost(&q, self.rewrite(p, now), rate[0] + rate[1], cut));
        self.charge(now, p, rate, true, c);
        let t = self.at(now);
        t.switches += 1;
        t.switch_cost += c;
        t.measured += m;
    }

    pub fn credits(&mut self, now: i64, paid: f64, unserved: f64) {
        let t = self.at(now);
        t.credits += paid / 100.0 / CHI;
        t.credited_unmet += unserved;
    }

    pub fn credits_lapsed(&mut self, now: i64, lost: f64) {
        self.at(now).credits_lapsed += lost / 100.0 / CHI;
    }

    /// Demand short from `t0` to `t1`, `[Fable, other]`, and of it what
    /// attended panes waited for.
    pub fn short(&mut self, t0: i64, t1: i64, short: [f64; 2], att: f64) {
        if short[0] + short[1] <= 0.0 {
            return;
        }
        let tm = self.at(t0);
        tm.unmet += short[0] + short[1];
        tm.unmet_att += att;
        let span = (t1 - t0) as f64;
        let mut t = t0;
        while t < t1 {
            let b = (t / BIN_S) as usize;
            let next = ((b as i64 + 1) * BIN_S).min(t1);
            let share = (next - t) as f64 / span;
            if let Some(x) = self.short.get_mut(b) {
                x[0] += short[0] * share;
                x[1] += short[1] * share;
            }
            t = next;
        }
    }

    /// The windowed account `j`'s Fable window ran out at `now`.
    pub fn window_out(&mut self, j: usize, now: i64) {
        if self.phi_out[j].is_none() {
            self.phi_out[j] = Some((now / BIN_S) as usize);
        }
    }

    /// The windowed account `j` renewed at `now` with `left` behind.
    pub fn renew(&mut self, j: usize, now: i64, left: Left) {
        let s = (now / BIN_S) as usize;
        let k = week(now);
        let (w, f) = (left.w.max(0.0), left.v.max(0.0));
        self.at(now).lapse_w += w;
        self.at(now).lapse_f += f;
        self.at(now).stranded += left.stranded;
        self.lapses.push((k, false, Lapse { amount: w, span: [(self.start[j], self.phi_out[j].unwrap_or(s)), (self.start[j], s)] }));
        self.lapses.push((k, true, Lapse { amount: f, span: [(self.start[j], s), (0, 0)] }));
        self.start[j] = s;
        self.phi_out[j] = None;
    }

    /// The charged lapses by week, and each week's total.
    pub fn finish(&mut self) {
        let last = self.weeks.len() - 1;
        let l: Vec<Lapse> = self.lapses.iter().map(|x| x.2).collect();
        for (x, got) in self.lapses.iter().zip(matched_each(&self.short, &l)) {
            let t = &mut self.weeks[x.0.min(last)];
            if x.1 { t.lapse_f_charged += got } else { t.lapse_w_charged += got }
        }
        let q = self.params;
        for t in &mut self.weeks {
            t.total = t.lapse_w_charged + q.beta * t.lapse_f_charged + q.eta * t.unmet_att + t.refusal_cost + q.gamma * t.credits + t.switch_cost;
        }
    }
}
