//! The synthetic worlds: one row each, the generator shared.
//!
//! Demand is drawn hour by hour from the recorded fleet hours (11-24 to
//! 11-26) and split over the panes by their shares; each pane works in
//! turns whose count per busy hour is its measured rest rate, with rests
//! of about a minute; someone is at the desk half the hours, attending
//! one pane picked by share.  Accounts start part spent and renew a week
//! apart on clocks of their own.  These are the closed loop's
//! assumptions carried over until worlds are fitted from collected
//! traces.

use super::acct::{CHI, KAPPA};
use super::rng::Stream;
use super::script::{Quota, WindowInit, CreditInit, PaneScript, Script, Turn, WEEK_S};

const FIXTURE: &str = include_str!("../../../tests/fixtures/forecast_facts_20261126.tsv");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    /// The Fable window and other models; Fable is not its main model.
    Mixed,
    /// Fable only.
    Fable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct World {
    pub name: &'static str,
    pub kinds: [Kind; 8],
    /// The recorded hours times these, `[Fable, other]`.
    pub scale: [f64; 2],
    pub attended: bool,
    pub credits: bool,
}

use Kind::{Fable, Mixed, Plain};

const MIXED_TWO: [Kind; 8] = [Mixed, Mixed, Plain, Plain, Plain, Plain, Plain, Plain];
const FABLE_TWO: [Kind; 8] = [Fable, Fable, Mixed, Mixed, Plain, Plain, Plain, Plain];
/// Turns per busy hour and share of the fleet's use, the eight largest
/// panes of 2026-11-24 to 11-26.
const RESTS: [f64; 8] = [19.7, 14.3, 11.2, 9.3, 6.6, 3.9, 2.4, 1.9];
const SHARE: [f64; 8] = [0.2, 0.17, 0.15, 0.13, 0.11, 0.1, 0.08, 0.06];
const CREDITED_SHARE: [f64; 2] = [0.16, 0.12];
const REST_S: f64 = 60.0;
const AT_DESK: f64 = 0.5;

pub const WORLDS: [World; 5] = [
    World { name: "base", kinds: MIXED_TWO, scale: [1.0, 1.0], attended: true, credits: true },
    World { name: "short", kinds: MIXED_TWO, scale: [1.5, 1.5], attended: true, credits: true },
    World { name: "slack", kinds: MIXED_TWO, scale: [0.5, 0.5], attended: true, credits: true },
    World { name: "pure", kinds: FABLE_TWO, scale: [2.0, 1.0], attended: true, credits: true },
    World { name: "old", kinds: MIXED_TWO, scale: [1.0, 1.0], attended: false, credits: false },
];

pub fn named(name: &str) -> Option<&'static World> {
    WORLDS.iter().find(|w| w.name == name)
}

/// The recorded fleet hours, `[Fable, other]` weeks an hour.
pub fn hours() -> Vec<[f64; 2]> {
    FIXTURE
        .lines()
        .filter_map(|l| l.strip_prefix("h\t"))
        .filter_map(|l| {
            let f: Vec<f64> = l.split('\t').filter_map(|x| x.parse().ok()).collect();
            (f.len() == 3).then(|| [f[1], f[2]])
        })
        .collect()
}

/// `w` for `weeks` weeks under `seed`.
pub fn generate(w: &World, seed: u64, weeks: usize) -> Script {
    let end = weeks as i64 * WEEK_S;
    let hours = hours();
    let mut demand = Stream::new(w.name, seed, "demand");
    let mut desk = Stream::new(w.name, seed, "desk");
    let n_h = (end / 3600) as usize;
    let fleet: Vec<[f64; 2]> = (0..n_h).map(|_| hours[demand.below(hours.len())]).map(|h| [h[0] * w.scale[0], h[1] * w.scale[1]]).collect();
    let at_desk: Vec<Option<usize>> = (0..n_h).map(|_| desk_hour(&mut desk, w.attended)).collect();
    let restricted: f64 = (0..8).filter(|k| w.kinds[*k] != Plain).map(|k| SHARE[k]).sum();
    let mut ctx = Stream::new(w.name, seed, "ctx");
    let mut panes: Vec<PaneScript> = (0..8)
        .map(|k| {
            let rate = |h: usize| {
                let f = if w.kinds[k] == Plain { 0.0 } else { fleet[h][0] * SHARE[k] / restricted };
                let n = if w.kinds[k] == Fable { 0.0 } else { fleet[h][1] * SHARE[k] };
                [f, n]
            };
            let mut turns = Stream::new(w.name, seed, &format!("turns{k}"));
            let tl = timeline(&mut turns, RESTS[k], end, |h| (rate(h), at_desk[h] == Some(k)));
            PaneScript { sid: k as u64 + 1, quota: Quota::Window, on: k as u8 + 1, fable_main: w.kinds[k] == Fable, born: 0, end, ctx: (30_000.0 + 570_000.0 * ctx.unit()) as u64, ctx_per_week: 1e7, turns: tl }
        })
        .collect();
    let mut acc = Stream::new(w.name, seed, "accounts");
    let windowed = (0..8u8)
        .map(|k| {
            let w0 = 0.3 + 0.7 * acc.unit();
            let first = (5 + 21 * i64::from(k)) * 3600;
            WindowInit { id: k + 1, w: w0, v: KAPPA * (0.2 + 0.8 * acc.unit()), renew: (0..=weeks as i64).map(|i| first + i * WEEK_S).collect() }
        })
        .collect();
    let mut credited = Vec::new();
    if w.credits {
        let balance = 0.15 * 100.0 * CHI;
        credited = [40, 110].iter().enumerate().map(|(j, h)| CreditInit { id: j as u8 + 1, w: 0.3 + 0.7 * acc.unit(), renew: h * 3600, lots: vec![(balance, end + WEEK_S)] }).collect();
        for (j, share) in CREDITED_SHARE.iter().enumerate() {
            let turns = (0..n_h).map(|h| Turn { at: h as i64 * 3600, until: (h as i64 + 1) * 3600, rate: [0.0, fleet[h][1] * share], attended: false, rest: false }).collect();
            panes.push(PaneScript { sid: 100 + j as u64, quota: Quota::Credits, on: j as u8 + 1, fable_main: false, born: 0, end, ctx: 100_000, ctx_per_week: 0.0, turns });
        }
    }
    Script { end, windowed, credited, panes, resets: Vec::new(), samples: Vec::new(), hours }
}

fn desk_hour(rng: &mut Stream, on: bool) -> Option<usize> {
    let (at, mut pick) = (rng.unit(), rng.unit() * SHARE.iter().sum::<f64>());
    if !on || at >= AT_DESK {
        return None;
    }
    for (k, s) in SHARE.iter().enumerate() {
        if pick < *s {
            return Some(k);
        }
        pick -= s;
    }
    Some(SHARE.len() - 1)
}

/// Turns of mean length `3600 / rests` seconds with rests of about a
/// minute between, cut at each hour into turns of that hour's speed.
fn timeline(rng: &mut Stream, rests: f64, end: i64, hour: impl Fn(usize) -> ([f64; 2], bool)) -> Vec<Turn> {
    let mut out = Vec::new();
    let mut t = (rng.exp(REST_S) as i64).max(1);
    while t < end {
        let stop = (t + (rng.exp(3600.0 / rests) as i64).max(1)).min(end);
        let mut a = t;
        while a < stop {
            let h = (a / 3600) as usize;
            let b = ((h as i64 + 1) * 3600).min(stop);
            let (rate, attended) = hour(h);
            out.push(Turn { at: a, until: b, rate, attended, rest: false });
            a = b;
        }
        t = stop + (rng.exp(REST_S) as i64).max(1);
    }
    out
}
