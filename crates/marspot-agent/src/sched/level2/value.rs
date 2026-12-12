//! What moving one pane now is worth, by the objective J:
//!
//! `value(p: a → b) = J(before) − J(after) − switch(p)`
//!
//! where `before` runs every pane where it is over the pane horizon,
//! `after` runs the same with `p` switched to `b` at once, both without
//! the switch's own charge, and `switch(p)` is that charge.  A pane
//! whose account turns it away now and takes it again only after
//! `MUST_LAST_H` gets nothing done staying: `J(before) − J(after)` is
//! then counted as at least what it gets done on `b` and never less
//! than the switch (`stranded_gain`).  Measured
//! (`Costs::Measured`), the charge is only what a switch was seen to
//! cost: the rewrite of the conversation into the new account's cache
//! (`Pane::rewrite`, fitted from the replies around recorded switches),
//! and the turn in flight the restart cuts (the notice's minute at the
//! pane's speed); a refusal is its rewrite and its measured stall; and
//! room is
//! priced by what using it costs the fleet (`shadow`): room that lapses
//! unused costs nothing, room some class will use up costs a point a
//! point, so a pane goes where its class's use costs least.  Every pane
//! is valued against every account that takes its class.
//!
//! `Costs::Charged`, what the executor uses: J's own switch charge
//! (`lambda`, `kappa0`), only the panes on the wrong kind of room
//! (`drive::spread::targets`).  `Switch` and `Class` are the steps
//! between, kept so the steps can be compared.
//!
//! Nothing here holds a move back: the caller checks the pane, the
//! dwell, the day's cap and the target.

use super::objective::{self, J, Params};
use super::shadow::{self, Prices};
use super::{Input, Sched};
use crate::quota::choose::{MUST_LAST_H, Mover};
use crate::quota::{Class, EPS, Load, Quant, lasts_of};
use crate::sched::drive::spread::{self, Need};

/// A pane moved this way stays at least this long, hours.
pub const DWELL_H: f64 = 24.0;

/// How a move is valued.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Costs {
    /// J's switch charge, the wrong-room panes only.
    #[default]
    Charged,
    /// The measured switch, the wrong-room panes only.
    Switch,
    /// And room at its shadow prices, every pane.
    Class,
    /// And the measured refusal.
    Measured,
}

impl Costs {
    pub const ALL: [Costs; 4] = [Costs::Charged, Costs::Switch, Costs::Class, Costs::Measured];

    pub fn word(self) -> &'static str {
        match self {
            Costs::Charged => "charged",
            Costs::Switch => "switch",
            Costs::Class => "class",
            Costs::Measured => "measured",
        }
    }

    fn params(self, input: &Input) -> Params {
        let p = Params::of(input.limits.profile);
        match self {
            Costs::Charged | Costs::Switch => p,
            Costs::Class => Params { class_match: true, ..p },
            Costs::Measured => Params::MEASURED,
        }
    }

    fn every_pane(self) -> bool {
        matches!(self, Costs::Class | Costs::Measured)
    }
}

/// What a switch of pane `i` costs as measured, weeks: its rewrite and
/// the turn in flight the restart after the notice cuts (`lost_work`,
/// `drive::input::in_flight`).  That turn is the notice's minute at the
/// pane's speed: the reply the session wrote in it is thrown away and
/// written again, and no other minute of the pane is lost, so the
/// minute is charged once, there.
pub fn switch_measured(input: &Input, i: usize) -> f64 {
    let p = &input.panes[i];
    p.rewrite + p.lost_work
}

/// One pane's best move and the numbers that chose it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Valued {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub need: Need,
    /// J with everyone staying, and with the pane moved, neither with the
    /// switch's charge.
    pub before: J,
    pub after: J,
    pub switch: f64,
    pub value: f64,
}

fn terms(j: &J) -> String {
    let h = if j.h == 0.0 { String::new() } else { format!(" h={:.5}", j.h) };
    format!("a={:.5} b={:.5} c={:.5} e={:.5}{h} total={:.5}", j.a, j.b, j.c, j.e, j.total)
}

impl Valued {
    /// Every number of the decision, for its log line.
    pub fn line(&self) -> String {
        format!(
            "sid={} P{} → P{} need={} value={:.5} switch={:.5} before[{}] after[{}]",
            self.sid,
            self.from,
            self.to,
            self.need.word(),
            self.value,
            self.switch,
            terms(&self.before),
            terms(&self.after)
        )
    }
}

/// The panes valued as the executor values them: pane index, why, and the accounts each
/// could go to.
pub fn flagged(input: &Input) -> Vec<(usize, Need, Vec<u8>)> {
    flagged_by(input, Costs::default())
}

/// The panes `costs` values and the accounts each could go to.
pub fn flagged_by(input: &Input, costs: Costs) -> Vec<(usize, Need, Vec<u8>)> {
    let quants: Vec<Quant> = input.accounts.iter().map(|a| a.q.clone()).collect();
    let open = |p: &super::Pane, to: u8| !p.barred.has(to);
    if costs.every_pane() {
        return input
            .panes
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let class = if p.restricted { Class::Restricted } else { Class::Plain };
                let among: Vec<u8> = quants.iter().filter(|q| q.id != p.on && q.accepts(class) && !q.stale && (!p.restricted || q.phi() > EPS) && open(p, q.id)).map(|q| q.id).collect();
                let need = if p.restricted { Need::Fable } else { Need::Plain };
                (!among.is_empty()).then_some((i, need, among))
            })
            .collect();
    }
    let loads = loads_of(input, &quants);
    let wanted = spread::fable_wanted(&quants, &loads);
    let mut out = Vec::new();
    for (i, p) in input.panes.iter().enumerate() {
        let Some(k) = quants.iter().position(|q| q.id == p.on) else { continue };
        let class = if p.restricted { Class::Restricted } else { Class::Plain };
        let m = Mover { class, rate: p.speed[0] + p.speed[1], tokens: None, fable: Some(p.speed[0]) };
        if let Some((need, among)) = spread::targets(&quants, &loads, k, m, wanted) {
            let among: Vec<u8> = among.into_iter().filter(|to| open(p, *to)).collect();
            if !among.is_empty() {
                out.push((i, need, among));
            }
        }
    }
    out
}

/// Each of `quants`' load from the panes on it.
fn loads_of(input: &Input, quants: &[Quant]) -> Vec<Load> {
    let mut loads = vec![Load::default(); quants.len()];
    for p in input.panes {
        if let Some(k) = quants.iter().position(|q| q.id == p.on) {
            loads[k].restricted += p.speed[0];
            loads[k].plain += p.speed[1];
        }
    }
    loads
}

/// What pane `i` gets done on `to` while its own account turns it away
/// and takes it again only after `MUST_LAST_H` or later: its speed for
/// as long as `to` carries it with the panes there, up to that renewal
/// and `DWELL_H`, weeks.  Staying gets nothing done, so moving is worth
/// at least this and never less than the switch.  `None` while its
/// account takes it, or takes it again within `MUST_LAST_H`.
fn stranded_gain(input: &Input, quants: &[Quant], loads: &[Load], i: usize, to: u8) -> Option<f64> {
    let p = &input.panes[i];
    let class = if p.restricted { Class::Restricted } else { Class::Plain };
    let here = quants.iter().find(|q| q.id == p.on).filter(|q| !q.accepts(class))?;
    let shut = Some(here.back_in_h(class, Some(input.window_full))).filter(|h| *h > MUST_LAST_H)?;
    let k = quants.iter().position(|q| q.id == to)?;
    let m = Mover { class, rate: p.speed[0] + p.speed[1], tokens: None, fable: Some(p.speed[0]) };
    Some(m.rate * lasts_of(&quants[k], &loads[k], m).min(shut).clamp(0.0, DWELL_H))
}

/// What the valuation reads besides the input.
struct Pricing {
    w: Params,
    prices: Option<Prices>,
}

impl Pricing {
    fn of(input: &Input, costs: Costs) -> Pricing {
        let w = costs.params(input);
        let prices = w.class_match.then(|| shadow::prices(input));
        Pricing { w, prices }
    }

    fn j(&self, input: &Input, s: &[Sched]) -> J {
        match &self.prices {
            Some(p) => objective::of_scheds_priced(input, s, &self.w, p),
            None => {
                let r = objective::runs(input, s);
                J::of(&self.w, [&r[0], &r[1], &r[2]])
            }
        }
    }
}

/// J with pane `i` switched now to account `to`, without the switch's
/// charge, and the charge J gives it.
fn after(input: &Input, pr: &Pricing, i: usize, to: u8) -> Option<(J, f64)> {
    let j = input.accounts.iter().position(|a| a.q.id == to)?;
    let mut s = vec![Sched::STAY; input.panes.len()];
    s[i] = Sched::one(j, 0);
    let mut after = pr.j(input, &s);
    let switch = after.f;
    after.total -= after.f;
    after.f = 0.0;
    Some((after, switch))
}

/// Each flagged pane's best move by value as the executor values it,
/// best first.
pub fn best(input: &Input, flagged: &[(usize, Need, Vec<u8>)]) -> Vec<Valued> {
    best_by(input, flagged, Costs::default())
}

/// Each flagged pane's best move by value under `costs`, best first; a
/// value at or below zero is kept, so the caller can say why nothing
/// moved.
pub fn best_by(input: &Input, flagged: &[(usize, Need, Vec<u8>)], costs: Costs) -> Vec<Valued> {
    if flagged.is_empty() {
        return Vec::new();
    }
    let pr = Pricing::of(input, costs);
    let before = pr.j(input, &vec![Sched::STAY; input.panes.len()]);
    let quants: Vec<Quant> = input.accounts.iter().map(|a| a.q.clone()).collect();
    let loads = loads_of(input, &quants);
    let mut out: Vec<Valued> = flagged
        .iter()
        .filter_map(|(i, need, among)| {
            let p = &input.panes[*i];
            among
                .iter()
                .filter_map(|to| {
                    let (after, charged) = after(input, &pr, *i, *to)?;
                    let switch = if costs == Costs::Charged { charged } else { switch_measured(input, *i) };
                    let gain = stranded_gain(input, &quants, &loads, *i, *to).map_or(before.total - after.total, |g| (before.total - after.total).max(g).max(switch));
                    let value = gain - switch;
                    Some(Valued { sid: p.sid, from: p.on, to: *to, need: *need, before, after, switch, value })
                })
                .max_by(|a, b| a.value.total_cmp(&b.value).then(b.to.cmp(&a.to)))
        })
        .collect();
    marspot_sort::by(&mut out, |a, b| b.value.total_cmp(&a.value).then(a.sid.cmp(&b.sid)));
    out
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
