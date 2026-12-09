//! The routing table: where new work goes, by class and expected
//! lifetime, from what the pane plan leaves on each account.
//!
//! Each account's room is its week, restricted window and plain spare
//! (level 1's, which leaves the reserve alone) less what the plan's
//! panes use of them before the account renews or the pane horizon
//! ends, whichever is first.  A newcomer of the restricted class takes
//! from the restricted window and the week; one of the plain class from
//! the plain spare and the week.  A placement takes the newcomer's
//! expected use out of the table at once, so a batch spreads over the
//! entries and no placement plans again.
//!
//! The order, for each class: capacity only that class uses first (the
//! plain class: an account with week beyond its restricted window; the
//! restricted class: every account whose window it can use), then room
//! that lapses at a renewal inside the pane horizon, earliest renewal
//! first, then the account that lasts longest at its planned load.  A
//! long-lived newcomer only goes where the room lasts it the profile's `lasts_h` at
//! its high band, or to the renewal when that comes first.
//!
//! An account whose latest reading leaves nothing at the bottom of the
//! feed's step for a class (`FEED_STEP`: its week, or for the
//! restricted class its window, read at 99% or 100%) may have nothing
//! left at all, so it is no entry for that class while another account
//! has room for it, and a newcomer no entry holds does not go short
//! there while another account takes the class.
//!
//! Under protection a refused pane nobody is at does not move onto an
//! account an attended pane is on: it waits, and the quota stays for the
//! person (the plan's own simulation of refusals does the same).
//!
//! When the fleet is short the plan's panes can take every room; a
//! newcomer no entry holds then goes to today's rule's account first,
//! else where it costs least, marked short (see `short`).
//!
//! The other agents have a line each with what their best account has
//! left; a request that leaves the agent open goes where the most is
//! left for its use.
//! Beside that order, `price` works out where a newcomer costs least;
//! that pick is only said, next to the table's, until it replaces it.

use super::objective::Params;
use super::{H2, Input, Plan};
use crate::quota::{Class, EPS, FEED_STEP};

/// A newcomer under this many hours is short-lived.
pub const SHORT_H: f64 = 0.5;
/// Accounts in a table at most: one for every id an account can have.
pub const ACCOUNTS_CAP: usize = 1 << u8::BITS;
/// Other agents' lines at most.
pub const OTHERS_CAP: usize = 4;
/// Unattended panes a table knows at most.
pub const UNATTENDED_CAP: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    id: u8,
    /// Its index in the plan's accounts.
    j: usize,
    /// Week, restricted window and plain spare left after the plan, weeks.
    week: f64,
    window: f64,
    plain: f64,
    /// The account's own: only the other models can use part of its week.
    plain_only: bool,
    /// An attended pane is on it.
    attended: bool,
    /// Hours until the week and the restricted window renew.
    t: f64,
    tf: f64,
    /// The plan's load on it at the level, weeks an hour.
    load: f64,
    /// What each class could use before the plan: restricted, plain.
    cap: [f64; 2],
    /// The reading leaves nothing at the bottom of the feed's step, for
    /// each class: restricted, plain.
    last: [bool; 2],
    /// Level 1's prices `[Phi, N]` of a point now and at the horizon's end.
    now: [f64; 2],
    end: [f64; 2],
}

impl Room {
    fn left(&self, class: Class) -> f64 {
        match class {
            Class::Restricted => self.window.min(self.week),
            Class::Plain => self.plain.min(self.week),
        }
        .max(0.0)
    }

    fn renews(&self, class: Class) -> f64 {
        match class {
            Class::Restricted => self.tf.min(self.t),
            Class::Plain => self.t,
        }
    }

    /// The account may have nothing left for `class` (see the module).
    fn at_last(&self, class: Class) -> bool {
        self.last[usize::from(class == Class::Plain)]
    }

    /// Hours the room lasts at the plan's load.
    fn lasts(&self, class: Class) -> f64 {
        if self.load <= EPS { f64::INFINITY } else { self.left(class) / self.load }
    }
}

/// What a placement reads of the newcomer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Newcomer {
    pub class: Class,
    /// Its level and high band, weeks an hour, in its class.
    pub rate: f64,
    pub high: f64,
    /// Its expected life, hours: a helper's measured remaining life, or
    /// `H2` for a pane.
    pub life_h: f64,
    /// Its Fable share for the priced pick; `None` for its class's.
    pub share: Option<f64>,
}

impl Newcomer {
    pub fn short(&self) -> bool {
        self.life_h < SHORT_H
    }

    /// What it is expected to use on an account that renews in `renews`.
    fn usage(&self, renews: f64) -> f64 {
        self.rate * self.life_h.min(renews.max(0.0)).min(H2)
    }

    /// What the room must hold for it.
    fn needs(&self, renews: f64, lasts_h: f64) -> f64 {
        if self.short() { self.usage(renews) } else { self.usage(renews).max(self.high * lasts_h.min(renews.max(0.0))) }
    }
}

/// The table one pass leaves for the placements until the next.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routing {
    rooms: Vec<Room>,
    /// Other agents: name, what their best account has left, weeks.
    pub others: Vec<(&'static str, f64)>,
    /// How long a long-lived newcomer's target must last it, hours.
    lasts_h: f64,
    /// The profile protects what only Fable can use, and Fable is short:
    /// another model's newcomer goes only where it has room of its own.
    protect: bool,
    /// The profile keeps an attended pane's account from a refused pane
    /// nobody is at, and the panes the plan knows nobody is at.
    keep_attended: bool,
    unattended: Vec<u64>,
    /// The Fable share of the plan's panes' use, `[Fable main, other main]`.
    share: [f64; 2],
    params: Params,
    /// No switch is planned this long after a move, hours.
    dwell_h: f64,
}

/// Where a placement went, and its entry's room before and after, weeks
/// (below zero on a short placement).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub to: u8,
    pub before: f64,
    pub after: f64,
    /// The account had week beyond its Fable-usable quota.
    pub plain_only: bool,
    /// No entry held it: it went where it costs least (see `short`).
    pub short: bool,
    /// A plain newcomer on an account whose week is all Fable-usable,
    /// because under protection only such accounts were left.
    pub fable_only: bool,
}

/// Where a refused pane goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RefusedTo {
    To(Placed),
    /// No entry holds it.
    Nowhere,
}

impl Routing {
    /// The table of `plan` over `input`.
    pub fn of(input: &Input, plan: &Plan) -> Routing {
        let n = input.accounts.len().min(ACCOUNTS_CAP);
        let mut use_ = vec![[0.0f64; 2]; n];
        let mut load = vec![0.0f64; n];
        let ends: Vec<[f64; 2]> = input.accounts[..n].iter().map(|a| [a.q.tf.min(a.q.t).clamp(0.0, H2), a.q.t.clamp(0.0, H2)]).collect();
        for (k, p) in input.panes.iter().enumerate() {
            let mut on = input.accounts[..n].iter().position(|a| a.q.id == p.on);
            let mut from: f64 = 0.0;
            let hops = plan.scheds.get(k).map_or(&[][..], |s| s.hops());
            for i in 0..=hops.len() {
                let to = hops.get(i).map_or(H2, |h| plan.cuts.get(h.at as usize).copied().unwrap_or(H2));
                if let Some(j) = on {
                    for c in 0..2 {
                        use_[j][c] += p.speed[c] * (to.min(ends[j][c]) - from.min(ends[j][c])).max(0.0);
                    }
                    if from <= 0.0 {
                        load[j] += p.speed[0] + p.speed[1];
                    }
                }
                if let Some(h) = hops.get(i) {
                    on = Some(h.to as usize).filter(|j| *j < n);
                    from = to;
                }
            }
        }
        let rooms = input.accounts[..n]
            .iter()
            .enumerate()
            .filter(|(_, a)| a.q.open && !a.q.stale && a.q.r > EPS)
            .map(|(j, a)| {
                let all = use_[j][0] + use_[j][1];
                let week_last = a.q.r <= FEED_STEP + EPS;
                Room {
                    id: a.q.id,
                    j,
                    week: a.q.r - all,
                    window: a.q.phi() - use_[j][0],
                    plain: a.spare - use_[j][1],
                    plain_only: a.q.n() > EPS,
                    attended: input.panes.iter().any(|p| p.attended && p.on == a.q.id),
                    t: a.q.t,
                    tf: a.q.tf,
                    load: load[j],
                    cap: [a.q.phi(), a.spare.min(a.q.r).max(0.0)],
                    last: [week_last || a.q.f <= input.window_full * FEED_STEP + EPS, week_last],
                    now: [0.0; 2],
                    end: [0.0; 2],
                }
            })
            .collect();
        let protect = input.limits.fable != super::FableGuard::Price && input.pi > 0.0;
        let keep_attended = input.limits.fable != super::FableGuard::Price;
        let unattended = input.panes.iter().filter(|p| !p.attended).map(|p| p.sid).take(UNATTENDED_CAP).collect();
        let share = price::fleet_share(input);
        Routing { rooms, others: Vec::new(), lasts_h: input.limits.lasts_h, protect, keep_attended, unattended, share, params: Params::of(input.limits.profile), dwell_h: input.limits.dwell_h }
    }

    /// The accounts in the order a newcomer of `class` tries them.
    pub fn order(&self, class: Class) -> Vec<u8> {
        let mut v: Vec<&Room> = self.rooms.iter().filter(|r| r.left(class) > EPS && !self.kept_off(r, class)).collect();
        if v.iter().any(|r| !r.at_last(class)) {
            v.retain(|r| !r.at_last(class));
        }
        let lapses = |r: &Room| r.renews(class) < H2;
        let tier = |r: &Room| match class {
            Class::Plain => u8::from(!r.plain_only),
            Class::Restricted => 0,
        };
        marspot_sort::by(&mut v, |a, b| {
            (tier(a), !lapses(a))
                .cmp(&(tier(b), !lapses(b)))
                .then_with(|| if lapses(a) { a.renews(class).total_cmp(&b.renews(class)) } else { b.lasts(class).total_cmp(&a.lasts(class)) })
                .then_with(|| b.left(class).total_cmp(&a.left(class)))
                .then(a.id.cmp(&b.id))
        });
        v.iter().map(|r| r.id).collect()
    }

    /// Where `m` goes, `None` only when no account has anything for it;
    /// the room it takes is taken out of the table.  A pane that moves
    /// names the account it leaves in `except`.
    pub fn place(&mut self, m: &Newcomer, except: Option<u8>) -> Option<Placed> {
        self.place_or(m, except, None)
    }

    /// As `place`; when no entry holds `m`, `today` (today's rule's
    /// account) is where it goes short if `m` may go there at all, and it
    /// goes nowhere when the table does not hold `today`.
    pub fn place_or(&mut self, m: &Newcomer, except: Option<u8>, today: Option<u8>) -> Option<Placed> {
        self.place_where(m, except, |_| true, Some(today))
    }

    /// `short`: whether `m` may go short when no entry holds it, and
    /// today's rule's account to try first then.
    pub(super) fn place_where(&mut self, m: &Newcomer, except: Option<u8>, ok: impl Fn(u8) -> bool, short: Option<Option<u8>>) -> Option<Placed> {
        let ok = |id: u8| Some(id) != except && ok(id);
        let held = self.order(m.class).into_iter().filter(|id| ok(*id)).find(|id| self.rooms.iter().any(|r| r.id == *id && r.left(m.class) >= m.needs(r.renews(m.class), self.lasts_h) - EPS));
        let (to, short) = match held {
            Some(to) => (to, false),
            None => (self.least_bad(m, ok, short?)?, true),
        };
        let fable_only = self.rooms.iter().any(|r| r.id == to && self.kept_off(r, m.class));
        self.take(to, m).map(|p| Placed { short, fable_only, ..p })
    }

    /// `m` placed on `to` (where a placement or someone else put it):
    /// its expected use comes out of that entry.
    pub fn take(&mut self, to: u8, m: &Newcomer) -> Option<Placed> {
        let r = self.rooms.iter_mut().find(|r| r.id == to)?;
        let before = r.room(m.class);
        let u = m.usage(r.renews(m.class));
        r.week -= u;
        match m.class {
            Class::Restricted => r.window -= u,
            Class::Plain => r.plain -= u,
        }
        r.load += m.rate;
        Some(Placed { to, before, after: r.room(m.class), plain_only: r.plain_only, short: false, fable_only: false })
    }
}

#[path = "route_agents.rs"]
mod agents;
#[path = "route_price.rs"]
mod price;
#[path = "route_short.rs"]
mod short;

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
