//! Who leaves an account running short, who stays, and where each one
//! goes: decided from one scan's facts, touching nothing.
//!
//! Leaving an account that cannot last two hours at the speed it is
//! used: every resting pane on it goes to an account that lasts six
//! hours with it, except the slowest, which stays to use what is left.
//! Waiting for the refusal moves every pane at once: they all leave in
//! the same second, most of them in a turn. Sending every pane away
//! early instead leaves the last of the account to lapse at its renewal
//! with nobody on it.

use marspot_term::id_hash::IdMap;

use super::burn::{Load, Outlook, Speeds, Usage, nearly_out};
use super::closing::{closing, worth};
use crate::quota::Class;
use crate::quota::room::{Room, needs_fable};
use crate::quota::waste::switch_cost;

/// The account a pane leaves for has to last this long with it.
pub const TARGET_H: f64 = 6.0;
/// What a pane is taken to use where nothing is measured: 0.6 points
/// of a week an hour, the week's demand over its dozen panes.
pub const RHO0: f64 = 0.006;
/// A pane told its account is short is told again only once the
/// account has been seen to last this long.
pub const RECOVERED_H: f64 = 4.0;

/// One pane's part in this pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Part {
    pub profile: u8,
    pub short: bool,
    /// The slowest pane on a short account: it does not leave.
    pub stays: bool,
    /// Share of a week per hour.
    pub speed: f64,
    /// How long its account lasts, where a speed is known.
    pub hours: Option<f64>,
    /// Its account's five hours fill before the next reading, and staying
    /// to meet the refusal costs it more than the move (`closing`): it
    /// leaves working or not, and nobody stays.
    pub closing: bool,
}

/// A pane taking part: session, profile, the model it is judged as.
pub type Taking<'a> = (u64, u8, Option<&'a str>);

/// Everything one pass decides by.
pub struct Plan<'a> {
    speeds: &'a Speeds,
    pub parts: IdMap<u64, Part>,
    /// Panes on each account taking part, all and on Fable.
    on: IdMap<u8, (usize, usize)>,
    /// What the panes sent this pass add to each account.
    placed: IdMap<u8, Load>,
    /// The week and Fable speeds of an account with none measured yet (a
    /// new one): its panes' tokens at what a token costs on the accounts
    /// measured, the Fable share from its Fable panes' tokens.
    priced: IdMap<u8, Load>,
    rooms: Vec<(u8, Room)>,
    accounts: Vec<(u8, Usage)>,
    now: i64,
}

/// What a pane of `speed` on `model` adds to an account.
fn load_of(model: Option<&str>, speed: f64) -> Load {
    Load { week: speed, fable: if needs_fable(model) { speed } else { 0.0 } }
}

/// For each account with no week speed measured whose panes used
/// tokens: those tokens at the weeks a token costs summed over the
/// accounts whose speed is measured and whose panes used any, so a new
/// account's panes are priced as the others' are, not at `RHO0`; its
/// Fable panes' tokens at the same price are its Fable speed, as a
/// Fable pane's speed counts against both.  None while no account is
/// measured.
fn priced(plan: &Plan, used: &IdMap<u8, Load>) -> IdMap<u8, Load> {
    let mut used: Vec<(u8, Load)> = used.iter().map(|(p, t)| (*p, *t)).filter(|(_, t)| t.week > 0.0).collect();
    // summed in profile order: a hash order changes the last bits
    used.sort_unstable_by_key(|x| x.0);
    let (mut speed, mut tokens) = (0.0, 0.0);
    for (p, t) in &used {
        if let Some(s) = plan.measured(*p) {
            speed += s;
            tokens += t.week;
        }
    }
    if tokens <= 0.0 {
        return IdMap::default();
    }
    let price = speed / tokens;
    used.iter().filter(|(p, _)| plan.measured(*p).is_none()).map(|(p, t)| (*p, Load { week: price * t.week, fable: price * t.fable })).collect()
}

/// Who leaves and who stays, for every pane taking part. A pane's speed
/// is its account's, shared by the tokens each pane's responses
/// weighed over the last ninety minutes; `ctx`, each pane's context,
/// prices its move off an account whose five hours shut (`closing`),
/// the typical one where it is not known.
#[allow(clippy::too_many_arguments)] // each argument a separate fact of the scan
pub fn plan<'a>(
    speeds: &'a Speeds,
    rooms: &[(u8, Room)],
    feed: &[Usage],
    profiles: &[(u8, Option<String>)],
    panes: &[Taking],
    tokens: &IdMap<u64, f64>,
    ctx: &IdMap<u64, u64>,
    now: i64,
) -> Plan<'a> {
    let accounts: Vec<(u8, Usage)> = profiles
        .iter()
        .filter_map(|(p, mail)| Some((*p, feed.iter().find(|a| Some(&a.email) == mail.as_ref())?.clone())))
        .collect();
    let mut plan = Plan { speeds, parts: IdMap::default(), on: IdMap::default(), placed: IdMap::default(), priced: IdMap::default(), rooms: rooms.to_vec(), accounts, now };
    // each account's panes' tokens, all of them and the Fable panes'
    let mut used: IdMap<u8, Load> = IdMap::default();
    for (sid, p, model) in panes {
        let on = plan.on.entry(*p).or_default();
        on.0 += 1;
        on.1 += usize::from(needs_fable(*model));
        let mine = load_of(*model, tokens.get(sid).copied().unwrap_or(0.0));
        let u = used.entry(*p).or_default();
        *u = Load { week: u.week + mine.week, fable: u.fable + mine.fable };
    }
    plan.priced = priced(&plan, &used);
    let mut slowest: IdMap<u8, (f64, u64)> = IdMap::default();
    for (sid, p, model) in panes {
        let n = plan.on[p].0 as f64;
        let mine = tokens.get(sid).copied().unwrap_or(0.0);
        let share = if used[p].week > 0.0 { mine / used[p].week } else { 1.0 / n };
        let mut part = Part { profile: *p, speed: plan.week_speed(*p).unwrap_or(RHO0 * n) * share, ..Part::default() };
        if let Some(o) = plan.outlook(*p) {
            part.hours = o.hours_left(*model, Load::default(), None);
            let class = if needs_fable(*model) { Class::Restricted } else { Class::Plain };
            let rewrite = switch_cost(class, ctx.get(sid).copied());
            let refused = *o.room == Room::Unknown || o.room.refused_for(*model);
            part.closing = !refused && closing(&o).is_some_and(|s| worth(s.shut_h, part.speed, rewrite));
            part.short = o.short(*model) || part.closing;
        }
        if part.short && !part.closing && slowest.get(p).is_none_or(|s| (mine, *sid) < *s) {
            slowest.insert(*p, (mine, *sid));
        }
        plan.parts.insert(*sid, part);
    }
    for (_, sid) in slowest.values() {
        if let Some(part) = plan.parts.get_mut(sid) {
            part.stays = true;
        }
    }
    plan
}

impl Plan<'_> {
    pub fn part(&self, sid: u64) -> Part {
        self.parts.get(&sid).copied().unwrap_or_default()
    }

    /// A pane's speed; one that takes no part, such as a refused one,
    /// is taken to use the default.
    pub fn speed_of(&self, sid: u64) -> f64 {
        self.parts.get(&sid).map_or(RHO0, |p| p.speed)
    }

    pub fn rooms(&self) -> &[(u8, Room)] {
        &self.rooms
    }

    fn outlook(&self, profile: u8) -> Option<Outlook<'_>> {
        let room = self.rooms.iter().find(|(p, _)| *p == profile).map(|(_, r)| r)?;
        let account = self.accounts.iter().find(|(p, _)| *p == profile).map(|(_, a)| a)?;
        Some(Outlook { speeds: self.speeds, account, room, now: self.now })
    }

    /// The week speed measured of `profile`'s account.
    fn measured(&self, profile: u8) -> Option<f64> {
        let account = self.accounts.iter().find(|(p, _)| *p == profile).map(|(_, a)| a)?;
        self.speeds.per_hour(&account.email, "7d")
    }

    /// Its measured week speed, else what its panes' tokens cost on the
    /// accounts measured.
    fn week_speed(&self, profile: u8) -> Option<f64> {
        self.measured(profile).or_else(|| self.priced.get(&profile).map(|l| l.week))
    }

    /// How long `profile` lasts for a pane on `model` using `speed` more.
    pub fn lasts(&self, profile: u8, model: Option<&str>, speed: f64) -> f64 {
        let Some(o) = self.outlook(profile) else { return 0.0 };
        let placed = self.placed.get(&profile).copied().unwrap_or_default();
        let mine = load_of(model, speed);
        let added = Load { week: placed.week + mine.week, fable: placed.fable + mine.fable };
        let (n, fable) = self.on.get(&profile).copied().unwrap_or_default();
        let unknown = self.priced.get(&profile).copied().unwrap_or(Load { week: RHO0 * n as f64, fable: RHO0 * fable as f64 });
        o.hours_left(model, added, Some(unknown)).unwrap_or(0.0)
    }

    /// The accounts a pane on `current` may be sent to: its own, and
    /// those lasting `TARGET_H` with it.
    pub fn lasting(&self, current: u8, model: Option<&str>, speed: f64) -> Vec<(u8, Room)> {
        self.rooms
            .iter()
            .filter(|(p, _)| *p == current || self.lasts(*p, model, speed) >= TARGET_H)
            .cloned()
            .collect()
    }

    /// Where a pane on `current` goes: the account `rank` puts first
    /// among the others lasting `TARGET_H` with it that have room for it.
    pub fn target(&self, current: u8, model: Option<&str>, speed: f64, rank: impl Fn(&[u8]) -> Option<u8>) -> Option<(u8, f64)> {
        let lasting: Vec<u8> = self
            .lasting(current, model, speed)
            .iter()
            .filter(|(p, r)| *p != current && !r.refused_for(model) && r.known_for(model) && !nearly_out(r, model))
            .map(|(p, _)| *p)
            .collect();
        let to = rank(&lasting).filter(|to| lasting.contains(to))?;
        Some((to, self.lasts(to, model, speed)))
    }

    /// What this plan says of each account it read, by profile, before
    /// any pane was sent anywhere (`leave_record`).
    pub fn record(&self) -> Vec<super::leave_record::Account> {
        let mut out: Vec<super::leave_record::Account> = self
            .accounts
            .iter()
            .filter_map(|(p, a)| {
                let room = self.rooms.iter().find(|(q, _)| q == p).map(|(_, r)| r)?;
                let mut panes: Vec<(u64, f64)> = self.parts.iter().filter(|(_, x)| x.profile == *p).map(|(s, x)| (*s, x.speed)).collect();
                panes.sort_unstable_by_key(|x| x.0);
                Some(super::leave_record::of(*p, self.speeds, a, room, self.now, panes))
            })
            .collect();
        out.sort_unstable_by_key(|a| a.profile);
        out
    }

    /// A pane of `speed` on `model` was sent to `profile` this pass.
    pub fn place(&mut self, profile: u8, model: Option<&str>, speed: f64) {
        let mine = load_of(model, speed);
        let p = self.placed.entry(profile).or_default();
        p.week += mine.week;
        p.fable += mine.fable;
    }
}
