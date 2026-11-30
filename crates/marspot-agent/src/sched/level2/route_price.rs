//! Where a newcomer costs least: the table's priced pick, said beside
//! the table's own until it replaces it.
//!
//! On an account a newcomer stays until its life ends, or until the room
//! it draws is spent before the account renews.  Its Fable part draws
//! the window; its other part draws the week beyond the window, then the
//! window, and at each level 1's price of drawing a point now: nothing in
//! a scenario where the account lapses that point unused, the scenario's
//! weight of unserved demand where it serves someone.  Past a renewal
//! inside its stay it is priced as a point at the end of the pane horizon.
//! The room counts as spent when it would be at the newcomer's high band.
//! When it is spent first, the rest of its life costs one switch and what
//! it draws on the cheapest other account with room, or, with none, a
//! refusal and the rest unserved; spent inside the dwell after a move,
//! before any switch may be planned, the switch is a refusal.  Equal
//! costs go to the room where other models leave the window alone, then
//! to the room that lapses first, as level 1 draws its supply, then to
//! the longest stay, then to the most room left.
//!
//! Units: weeks, hours.

use super::{Class, EPS, H2, Input, Newcomer, Room, Routing};
use crate::sched::level1::BETA;

/// What a newcomer's later switch rewrites, weeks: the median switch
/// measured, 0.12 points; a newcomer has no context of its own yet.
pub const LATER_REWRITE: f64 = 0.0012;
/// Two costs closer than this are equal, weeks.
const TIE: f64 = 1e-4;

/// What a newcomer costs on one account.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    pub total: f64,
    /// Its other models' part draws the window within its life there.
    pub takes_window: bool,
    /// Hours it stays before its room is spent, at most its life.
    pub stay: f64,
    /// Room left after its expected use, weeks.
    pub after: f64,
}

impl Room {
    /// Window, and week beyond the window, left after the plan.
    fn parts(&self) -> (f64, f64) {
        let phi = self.window.min(self.week).max(0.0);
        (phi, (self.week - phi).min(self.plain).max(0.0))
    }
}

/// The Fable share of `input`'s panes' use, `[Fable main, other main]`;
/// a class with no use is all its own model.
pub(super) fn fleet_share(input: &Input) -> [f64; 2] {
    [true, false].map(|main| {
        let of = |c: usize| input.panes.iter().filter(|p| p.restricted == main).map(|p| p.speed[c]).sum::<f64>();
        let all = of(0) + of(1);
        if all > EPS { of(0) / all } else { f64::from(u8::from(main)) }
    })
}

impl Routing {
    /// Level 1's weighted prices per account index `[Phi, N]`: of drawing
    /// a point now, and of one at the end of the pane horizon.  Accounts
    /// with none are priced at nothing.
    pub fn priced(mut self, now: &[Option<[f64; 2]>], end: &[Option<[f64; 2]>]) -> Routing {
        for r in &mut self.rooms {
            r.now = now.get(r.j).copied().flatten().unwrap_or([0.0; 2]);
            r.end = end.get(r.j).copied().flatten().unwrap_or([0.0; 2]);
        }
        self
    }

    /// `m`'s Fable and other speed on `r`, weeks an hour, or `None` when
    /// `r` has nothing it can draw.
    fn speeds(&self, r: &Room, m: &Newcomer) -> Option<[f64; 2]> {
        let (phi, n) = r.parts();
        let share = m.share.unwrap_or(self.share[usize::from(m.class == Class::Plain)]).clamp(0.0, 1.0);
        let (f, p) = (m.rate * share, m.rate * (1.0 - share));
        match m.class {
            Class::Restricted if phi <= EPS => None,
            Class::Plain if phi <= EPS => (n > EPS).then_some([0.0, f + p]),
            _ => Some([f, p]),
        }
    }

    /// What `m` costs on `r` per hour from `at` on, while the week beyond
    /// the window lasts: after `r` renews, at its end-of-horizon prices.
    fn rate_on(&self, r: &Room, m: &Newcomer, at: f64) -> Option<f64> {
        let [f, p] = self.speeds(r, m)?;
        let price = if r.renews(m.class) <= at { r.end } else { r.now };
        let n_price = if r.parts().1 > EPS { price[1] } else { price[0] };
        Some(f * price[0] + p * n_price)
    }

    /// What `m` costs on `r`, the other accounts `ok` allows being where
    /// the rest of its life goes when its room there is spent.
    pub(super) fn cost(&self, r: &Room, m: &Newcomer, ok: &impl Fn(u8) -> bool) -> Option<Cost> {
        let [f, p] = self.speeds(r, m)?;
        let (phi, n) = r.parts();
        let life = m.life_h.clamp(0.0, H2);
        // hours until the week beyond the window is spent, then the window
        let t1 = if p > 0.0 { n / p } else { f64::INFINITY };
        let spent = if f > 0.0 && f * t1 >= phi { phi / f } else if f + p > 0.0 { t1 + (phi - f * t1) / (f + p) } else { f64::INFINITY };
        // the room is taken as spent when it would be at the high band
        let spent = if m.high > m.rate && m.high > 0.0 { spent * m.rate / m.high } else { spent };
        let renews = r.renews(m.class).max(0.0);
        let stay = if spent < renews { life.min(spent) } else { life };
        let before = stay.min(renews);
        let mut total = f * r.now[0] * before + p * (r.now[1] * before.min(t1) + r.now[0] * (before - t1).max(0.0));
        total += (stay - before) * (f * r.end[0] + p * r.end[1]);
        let rest = life - stay;
        if rest > 1e-9 {
            let w = &self.params;
            let elsewhere = self.rooms.iter().filter(|o| o.id != r.id && ok(o.id) && !self.kept_off(o, m.class)).filter_map(|o| self.rate_on(o, m, stay)).min_by(f64::total_cmp);
            // no switch is planned inside the dwell after a move: spent
            // sooner, the newcomer is refused there
            let refusal = w.lambda * LATER_REWRITE + w.tau_ref_h * m.rate + w.kappa0;
            total += match elsewhere {
                Some(h) if stay >= self.dwell_h => w.lambda * (LATER_REWRITE + w.tau_resume_h * m.rate) + w.kappa0 + rest * h,
                Some(h) => refusal + rest * h,
                None => refusal + rest * (f * (1.0 + BETA) + p),
            };
        }
        Some(Cost { total, takes_window: p > 0.0 && t1 < stay.min(renews), stay, after: r.room(m.class) - m.usage(r.renews(m.class)) })
    }

    /// Where `m` costs least among the accounts with something it can
    /// draw, `except` (the account a moving pane leaves) aside; protection
    /// keeps a newcomer off what it keeps it off in the table.
    pub fn priced_pick(&self, m: &Newcomer, except: Option<u8>) -> Option<u8> {
        self.ranked(m, |id| Some(id) != except).first().copied()
    }

    /// The accounts `ok` allows with something `m` can draw, protection
    /// aside, cheapest first.
    fn ranked(&self, m: &Newcomer, ok: impl Fn(u8) -> bool) -> Vec<u8> {
        let mut v: Vec<(i64, Cost, &Room)> = self
            .rooms
            .iter()
            .filter(|r| ok(r.id) && r.left(m.class) + if m.class == Class::Plain { r.parts().0 } else { 0.0 } > EPS && !self.kept_off(r, m.class))
            .filter_map(|r| self.cost(r, m, &ok).map(|c| ((c.total / TIE).round() as i64, c, r)))
            .collect();
        // equal costs: the room where other models leave the window alone
        // (a window point does all a week point does, so it is never worth
        // less), then the one that lapses first, as level 1 draws it, then
        // the longest stay, then the most room left
        marspot_sort::by(&mut v, |a, b| {
            a.0.cmp(&b.0)
                .then(a.1.takes_window.cmp(&b.1.takes_window))
                .then(a.2.renews(m.class).total_cmp(&b.2.renews(m.class)))
                .then(b.1.stay.total_cmp(&a.1.stay))
                .then(b.1.after.total_cmp(&a.1.after))
                .then(a.2.id.cmp(&b.2.id))
        });
        v.iter().map(|x| x.2.id).collect()
    }

    /// Each candidate account's cost for `m`, in `ranked`'s order, points.
    pub fn costs(&self, m: &Newcomer) -> Vec<(u8, f64)> {
        let ok = |_: u8| true;
        self.ranked(m, ok).into_iter().filter_map(|id| self.rooms.iter().find(|r| r.id == id).and_then(|r| self.cost(r, m, &ok)).map(|c| (id, 100.0 * c.total))).collect()
    }
}

#[cfg(test)]
#[path = "route_price_tests.rs"]
mod tests;
