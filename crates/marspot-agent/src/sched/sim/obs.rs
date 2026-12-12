//! What the policies are handed at a pass, built from the run's state
//! the way the shell builds it from a scan: the accounts as last read,
//! each pane's measured speeds as of that reading, where it sits.
//!
//! Between two readings what a policy reads moves only with the clock,
//! so a pass between events decides what the pass at the last event
//! decided, unless a moment the policy named in `due` has come.

use super::acct::KAPPA;
use super::script::Quota;
use super::state::State;
use crate::quota::speed::Slope;
use crate::quota::{Class, Quant};

/// The window the Fable readings' slope is taken over, seconds.
const SLOPE_F_S: i64 = 6 * 3600;
use crate::sched::drive::classes::{Classes, Inputs};
use crate::sched::drive::clock;
use crate::sched::drive::input::{self, Built, Row, Scan};
use crate::sched::drive::burn::Trends;
use crate::sched::drive::today;
use crate::sched::forecast::{self, Facts, Forecast};
use crate::sched::level1::Level1;
use crate::sched::level2::standing::Standing;
use crate::sched::level2::{Input, Limits};

/// The usage feed as the policies see it.
#[derive(Clone, Debug, Default)]
pub struct Feed {
    /// The last reading as the shell's feed gives it, and when it was taken.
    pub quants: Vec<Quant>,
    pub at: i64,
    /// The same reading as the planner is given it (`Windowed::read_exact`).
    pub exact: Vec<Quant>,
    /// The Fable window's worth the feed's Fable readings are read at;
    /// `None`: the model's.
    pub kappa: Option<f64>,
    /// The five-hour windows read: account, share used, end, full window.
    pub fives: Vec<(u8, f64, i64, f64)>,
}

/// The shell's limits: a feed older than this is stale, an account
/// reading older than this is marked stale.
pub const STALE_FEED_S: i64 = 15 * 60;
const STALE_ACCOUNT_S: i64 = 30 * 60;

impl Feed {
    pub fn kappa(&self) -> f64 {
        self.kappa.unwrap_or(KAPPA)
    }

    pub fn stale(&self, now: i64) -> bool {
        now - self.at > STALE_FEED_S
    }

    pub fn accounts_stale(&self, now: i64) -> bool {
        now - self.at > STALE_ACCOUNT_S
    }

    /// The accounts as the planner reads them at `now`: the clocks of an
    /// old reading run on.  Whether the shell's planner reads them as today's
    /// rule does (`quants_now`) is not settled.
    pub fn quants(&self, now: i64) -> Vec<Quant> {
        let age = now - self.at;
        if !self.accounts_stale(now) {
            return self.exact.clone();
        }
        let h = age as f64 / 3600.0;
        self.exact.iter().map(|q| Quant { t: q.t - h, tf: q.tf - h, stale: true, ..q.clone() }).collect()
    }

    /// The accounts as today's rule reads them at `now`: their clocks run
    /// on from the reading, as the shell counts each renewal from its scan.
    pub fn quants_now(&self, now: i64) -> Vec<Quant> {
        let h = (now - self.at) as f64 / 3600.0;
        let stale = self.accounts_stale(now);
        let five = |q: &Quant| q.five.map(|w| crate::quota::FiveHour { renews_h: w.renews_h - h, ..w });
        self.quants.iter().map(|q| Quant { t: q.t - h, tf: q.tf - h, stale: q.stale || stale, window_unread: false, five: five(q), ..q.clone() }).collect()
    }
}

/// The windowed panes a policy plans, by index into the state.
pub fn window_panes(st: &State) -> impl Iterator<Item = usize> + '_ {
    st.live.iter().copied().filter(|k| st.panes[*k].quota == Quota::Window && st.panes[*k].sid < super::script::OUTSIDE_SID && !st.panes[*k].hidden)
}

/// Today's rule's scene; `rest`: resting panes count as resting (not
/// when the planner only asks where a refused pane goes); `slope_f`: the
/// Fable use the readings show, weeks an hour.
pub fn scene(st: &State, feed: &Feed, now: i64, rest: bool, slope_f: f64) -> today::Scene {
    let panes: Vec<today::Pane> = window_panes(st)
        .map(|k| {
            let p = &st.panes[k];
            let (f, n, known) = p.speed;
            let reported = if p.fable_main { Class::Restricted } else { Class::Plain };
            today::Pane {
                sid: p.sid,
                profile: p.on,
                class: today::class_of(reported, f),
                f,
                n,
                known,
                tokens: Some(p.ctx),
                out: p.blocked,
                helper: p.helper,
                resting: rest && p.resting,
                marked: false,
                bound_at: p.bound_at,
                left: p.left,
                rest_moves: p.rest_moves.clone(),
                // a scene judging no resting pane judges no busy one either
                busy_since: p.busy_since.filter(|_| rest),
                lapse_until: p.lapse_until,
            }
        })
        .collect();
    let rates: Vec<(f64, f64)> = panes.iter().map(|x| (x.f, x.n)).collect();
    today::Scene::new(now, feed.quants_now(now), today::demand(&rates, slope_f), panes, feed.stale(now), 0)
}

/// What the planner reads besides the state, kept as the shell keeps
/// it: the facts the forecast is built from, the forecast built at the
/// first reading of each hour, the class plan worked out again only
/// when the readings, the forecast or the demand changed.
#[derive(Default)]
pub struct Seen {
    pub feed: Feed,
    pub facts: Facts,
    pub forecast: Option<Forecast>,
    pub classes: Classes,
    /// The unix second simulated second 0 is.
    pub origin: i64,
    /// The readings' speeds, as the shell keeps them.
    pub trends: Trends,
    /// Each account's Fable readings over six hours, as today's rule
    /// reads the fleet's Fable use from them.
    pub slopes: std::collections::BTreeMap<u8, Slope>,
    /// What the class plan was last asked on: the reading's and the
    /// forecast's moments, the speeds.
    read: Option<(i64, i64, [u64; 2])>,
}

impl Seen {
    /// The feed was read: its rows go into the speeds.
    pub fn note_trends(&mut self) {
        let rows = super::desk::usages(&self.feed, self.origin);
        self.trends.note(&rows, self.origin + self.feed.at);
        for q in &self.feed.quants {
            self.slopes.entry(q.id).or_default().note(self.origin + self.feed.at, 1.0 - q.f / self.feed.kappa(), SLOPE_F_S);
        }
    }

    /// The fleet's Fable use the readings show, weeks an hour.
    pub fn slope_f(&self) -> f64 {
        self.slopes.values().filter_map(Slope::rate).map(|r| r.max(0.0) * self.feed.kappa()).sum()
    }

    /// A pane's use since the last reading, written at reading `t`.
    pub fn used(&mut self, t: i64, sid: u64, class: Class, weeks: f64) {
        self.facts.used(self.origin + t, sid, class, weeks);
    }

    pub fn seen(&mut self, t: i64, sid: u64) {
        self.facts.seen(self.origin + t, sid);
    }

    /// At the first reading of an hour the forecast is built again from
    /// the facts and the fleet's hours so far, `[restricted, plain]`.
    pub fn hour(&mut self, t: i64, hours: &[[f64; 2]], live: &[u64]) {
        let now = self.origin + t;
        self.facts.prune(now);
        let done = (t.div_euclid(3600).max(0) as usize).min(hours.len());
        self.facts.set_hours(hours[..done].iter().enumerate().map(|(h, x)| (self.origin + h as i64 * 3600, Some(*x))));
        self.forecast = Some(forecast::build(&self.facts, now, live));
    }

    /// The class plan at `now` on the accounts as read and the speeds
    /// `scan` per class.
    fn classes(&mut self, now: i64, scan: [f64; 2]) -> Option<&(Inputs, Level1)> {
        // the plan's key reads only these: the same ones give the same key
        let read = (self.feed.at, self.forecast.as_ref().map_or(i64::MIN, |f| f.at), scan.map(f64::to_bits));
        if self.read == Some(read) {
            return self.classes.last();
        }
        self.read = Some(read);
        let q = self.feed.quants(now);
        let i = Inputs::new(q, Vec::new(), scan, self.forecast.as_ref(), 0.0);
        let mut h = Fnv64::default();
        h.eat(&self.feed.at.to_le_bytes());
        h.eat(&self.forecast.as_ref().map_or(i64::MIN, |f| f.at).to_le_bytes());
        i.demand.iter().for_each(|d| h.eat(&d.to_bits().to_le_bytes()));
        self.classes.step(h.0, i);
        self.classes.last()
    }
}

#[derive(Clone, Copy)]
struct Fnv64(u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Fnv64(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv64 {
    fn eat(&mut self, b: &[u8]) {
        b.iter().for_each(|x| self.0 = (self.0 ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3));
    }
}

/// What the planner reads at `now`: the shell's level-2 inputs
/// (`drive::input`) from the windowed panes as the last reading
/// measured them.
pub fn built(st: &State, seen: &mut Seen, now: i64, lim: &Limits, standing: &Standing, rewrite: impl Fn(usize) -> f64) -> Option<Built> {
    let ks: Vec<usize> = window_panes(st).collect();
    let scan = [ks.iter().map(|k| st.panes[*k].speed.0).sum(), ks.iter().map(|k| st.panes[*k].speed.1).sum()];
    let stale_feed = seen.feed.stale(now);
    seen.classes(now, scan)?;
    let (ci, l1) = seen.classes.last()?;
    let forecast = seen.forecast.as_ref();
    let rows: Vec<Row> = ks
        .iter()
        .map(|&k| {
            let p = &st.panes[k];
            let (f, n, _) = p.speed;
            let reported = if p.fable_main { Class::Restricted } else { Class::Plain };
            Row { sid: p.sid, on: p.on, class: today::class_of(reported, f), rate: f + n, restricted: f, bound_at: p.bound_at, left: p.left, moved: input::moved(p.rest_moves.iter().chain(&p.planned), now), rewrite: rewrite(k), attended: p.attended }
        })
        .collect();
    // what the shell counts: every switch of the fleet in the last day
    let day = st.day_moves.iter().filter(|at| clock::within(now, **at, clock::DAY_S)).count();
    let scan = Scan { now, forecast, accounts: &ci.accounts, level1: l1, standing, limits: lim, moved_today: day, stale_feed };
    Some(input::build(&scan, &rows))
}

/// The pass's input over `b`.
pub fn input(b: &Built, lim: Limits) -> Input<'_> {
    Input { accounts: &b.accounts, panes: &b.panes, young: b.young, window_full: KAPPA, pi: b.pi, fleet_left: b.fleet_left, notices_left: lim.notices_per_hour, stale_feed: b.stale_feed, limits: lim }
}
