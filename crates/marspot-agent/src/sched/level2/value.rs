//! What moving one pane now is worth, by the objective J:
//!
//! `value(p: a → b) = J(before) − J(after) − switch(p)`
//!
//! where `before` runs every pane where it is over the pane horizon,
//! `after` runs the same with `p` switched to `b` at once, both without
//! the switch's own charge, and `switch(p)` is that charge (`J::f`: the
//! rewrite and interruption times `lambda`, and `kappa0`).  J's terms
//! carry the model: each account's Fable-usable room is
//! `min(κ (1 − F), R)`, lapse is what the demand that reaches an account
//! before its renewal leaves there, refusals are priced at the speeds the
//! forecast bands give, and an attended pane's waiting and refusal cost
//! more than an unattended one's.
//!
//! Only the panes on the wrong kind of room are valued
//! (`drive::spread::targets`), each against the accounts it offers;
//! the rest stay as they are.  Nothing here holds a move back: the
//! caller checks the pane, the dwell, the day's cap and the target.

use super::objective::{self, J};
use super::{Input, Sched};
use crate::quota::choose::Mover;
use crate::quota::{Class, Load, Quant};
use crate::sched::drive::spread::{self, Need};

/// A pane moved this way stays at least this long, hours.
pub const DWELL_H: f64 = 24.0;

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
    format!("a={:.5} b={:.5} c={:.5} e={:.5} total={:.5}", j.a, j.b, j.c, j.e, j.total)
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

/// The panes on the wrong kind of room: pane index, why, and the
/// accounts each could go to.
pub fn flagged(input: &Input) -> Vec<(usize, Need, Vec<u8>)> {
    let quants: Vec<Quant> = input.accounts.iter().map(|a| a.q.clone()).collect();
    let mut loads = vec![Load::default(); quants.len()];
    for p in input.panes {
        if let Some(k) = quants.iter().position(|q| q.id == p.on) {
            loads[k].restricted += p.speed[0];
            loads[k].plain += p.speed[1];
        }
    }
    let wanted = spread::fable_wanted(&quants, &loads);
    let mut out = Vec::new();
    for (i, p) in input.panes.iter().enumerate() {
        let Some(k) = quants.iter().position(|q| q.id == p.on) else { continue };
        let class = if p.restricted { Class::Restricted } else { Class::Plain };
        let m = Mover { class, rate: p.speed[0] + p.speed[1], tokens: None, fable: Some(p.speed[0]) };
        if let Some((need, among)) = spread::targets(&quants, &loads, k, m, wanted) {
            let open: Vec<u8> = among.into_iter().filter(|to| p.barred & (1u64 << (*to % 64)) == 0).collect();
            if !open.is_empty() {
                out.push((i, need, open));
            }
        }
    }
    out
}

/// J with pane `i` switched now to account `to`, without the switch's
/// charge, and that charge.
pub fn after(input: &Input, i: usize, to: u8) -> Option<(J, f64)> {
    let j = input.accounts.iter().position(|a| a.q.id == to)?;
    let mut s = vec![Sched::STAY; input.panes.len()];
    s[i] = Sched::one(j, 0);
    let mut after = objective::of_scheds(input, &s);
    let switch = after.f;
    after.total -= after.f;
    after.f = 0.0;
    Some((after, switch))
}

/// Each flagged pane's best move by value, best first; a value at or
/// below zero is kept, so the caller can say why nothing moved.
pub fn best(input: &Input, flagged: &[(usize, Need, Vec<u8>)]) -> Vec<Valued> {
    if flagged.is_empty() {
        return Vec::new();
    }
    let before = objective::of_scheds(input, &vec![Sched::STAY; input.panes.len()]);
    let mut out: Vec<Valued> = flagged
        .iter()
        .filter_map(|(i, need, among)| {
            let p = &input.panes[*i];
            among
                .iter()
                .filter_map(|to| {
                    let (after, switch) = after(input, *i, *to)?;
                    let value = before.total - after.total - switch;
                    Some(Valued { sid: p.sid, from: p.on, to: *to, need: *need, before, after, switch, value })
                })
                .max_by(|a, b| a.value.total_cmp(&b.value).then(b.to.cmp(&a.to)))
        })
        .collect();
    out.sort_by(|a, b| b.value.total_cmp(&a.value).then(a.sid.cmp(&b.sid)));
    out
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
