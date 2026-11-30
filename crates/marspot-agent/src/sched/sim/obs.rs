//! What the policies are handed at a pass, built from the run's state
//! the way the shell builds it from a scan: the accounts as last read,
//! each pane's measured speeds as of that reading, where it sits.
//!
//! Between two readings what a policy reads moves only with the clock,
//! so a pass between events decides what the pass at the last event
//! decided, unless a moment the policy named in `due` has come.

use super::acct::KAPPA;
use super::script::{Quota, WEEK_S};
use super::state::State;
use crate::quota::{Class, Quant};
use crate::sched::drive::today;
use crate::sched::level1::{self, World};
use crate::sched::level2::{Account, Input, Limits, Pane, planned_speed};

/// The usage feed as the policies see it.
#[derive(Clone, Debug, Default)]
pub struct Feed {
    /// The last reading, and when it was taken.
    pub quants: Vec<Quant>,
    pub at: i64,
}

/// The shell's limits: a feed older than this is stale, an account
/// reading older than this is marked stale.
pub const STALE_FEED_S: i64 = 15 * 60;
const STALE_ACCOUNT_S: i64 = 30 * 60;
/// The pane band the shell uses without a forecast: `[restricted, plain]`.
const BAND_LO: [f64; 2] = [0.3, 0.6];
const BAND_HI: [f64; 2] = [2.5, 1.5];

impl Feed {
    pub fn stale(&self, now: i64) -> bool {
        now - self.at > STALE_FEED_S
    }

    /// The accounts as read at `now`: the clocks of an old reading run on.
    pub fn quants(&self, now: i64) -> Vec<Quant> {
        let age = now - self.at;
        if age <= STALE_ACCOUNT_S {
            return self.quants.clone();
        }
        let h = age as f64 / 3600.0;
        self.quants.iter().map(|q| Quant { t: q.t - h, tf: q.tf - h, stale: true, ..q.clone() }).collect()
    }
}

/// The windowed panes a policy plans, by index into the state.
pub fn window_panes(st: &State) -> impl Iterator<Item = usize> + '_ {
    (0..st.panes.len()).filter(|k| st.panes[*k].alive && st.panes[*k].quota == Quota::Window)
}

/// Today's rule's scene; `rest`: resting panes count as resting (not
/// when the planner only asks where a refused pane goes).
pub fn scene(st: &State, feed: &Feed, now: i64, rest: bool) -> today::Scene {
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
                helper: false,
                resting: rest && p.resting,
                marked: false,
                bound_at: p.bound_at,
                left: p.left,
                rest_moves: p.rest_moves.clone(),
            }
        })
        .collect();
    let rates: Vec<(f64, f64)> = panes.iter().map(|x| (x.f, x.n)).collect();
    today::Scene::new(now, feed.quants(now), today::demand(&rates, 0.0), panes, feed.stale(now), 0)
}

/// What the planner reads at `now`, built and handed to `f` with the
/// speeds asked of each account for the calibration.
pub struct Built {
    pub accounts: Vec<Account>,
    pub panes: Vec<Pane>,
    pub pi: f64,
    pub fleet_left: usize,
    pub stale_feed: bool,
}

pub fn built(st: &State, feed: &Feed, now: i64, lim: &Limits, buckets: &[f64], rewrite: impl Fn(usize) -> f64) -> Built {
    let q = feed.quants(now);
    let ks: Vec<usize> = window_panes(st).collect();
    let sp: Vec<[f64; 2]> = ks.iter().map(|k| st.panes[*k].speed).map(|(f, n, _)| [0, 1].map(|c| planned_speed([f, n][c], [f, n][c], BAND_LO[c], BAND_HI[c]))).collect();
    let demand = [sp.iter().map(|x| x[0]).sum(), sp.iter().map(|x| x[1]).sum()];
    let a_hi = buckets.iter().copied().fold(0.0, f64::max);
    let l1 = level1::plan(&World { accounts: &q, window_full: KAPPA, demand, prudent: a_hi.max(demand[0]), buckets, offers: &[], closures: &[], last_pi: None });
    let accounts = q.iter().enumerate().map(|(j, x)| Account { q: x.clone(), spare: l1.spare[j], price: l1.price[j].unwrap_or([0.0; 2]) }).collect();
    let panes = ks
        .iter()
        .zip(&sp)
        .map(|(&k, s)| {
            let p = &st.panes[k];
            let since = p.planned.last().map_or(f64::INFINITY, |t| (now - t) as f64 / 3600.0);
            let restricted = p.fable_main || p.speed.0 > crate::quota::rest::RESTRICTED_USER;
            Pane {
                sid: p.sid,
                on: p.on,
                restricted,
                speed: *s,
                high: [s[0] * BAND_HI[0], s[1] * BAND_HI[1]],
                low: [s[0] * BAND_LO[0], s[1] * BAND_LO[1]],
                rewrite: rewrite(k),
                lost_work: 0.0,
                clean_per_h: 0.0,
                long_background: false,
                earliest_h: (lim.dwell_h - since).max(0.0),
                left: p.left.map(|(id, at)| (id, lim.dwell_h - (now - at) as f64 / 3600.0)),
                barred: 0,
                switches_left: lim.switches_left(p.planned.iter().filter(|t| now - **t < WEEK_S).count(), p.planned.iter().filter(|t| now - **t < 86_400).count()),
                disturb_left: 4,
                attended: p.attended,
            }
        })
        .collect();
    let day = ks.iter().flat_map(|k| st.panes[*k].planned.iter()).filter(|at| now - **at < 86_400).count();
    Built { accounts, panes, pi: lim.pi(l1.pi), fleet_left: lim.fleet_per_day.saturating_sub(day), stale_feed: feed.stale(now) }
}

impl Built {
    pub fn input(&self, lim: Limits) -> Input<'_> {
        Input { accounts: &self.accounts, panes: &self.panes, young: [0.0; 2], window_full: KAPPA, pi: self.pi, fleet_left: self.fleet_left, notices_left: lim.notices_per_hour, stale_feed: self.stale_feed, limits: lim }
    }
}
