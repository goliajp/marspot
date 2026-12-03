//! Resets in a generated world.  A reset is a grant the fleet claims
//! where it binds: the trace's readings show each (a week or a Fable
//! window given back between two readings that no renewal explains).
//! The generator draws the grants as a Poisson process at the trace's
//! rate per kind and fleet day.  The run claims each on the account where
//! the room given back, times the time left to its renewal, is most
//! (`Reset::acct` 0), spent or not; the recorded ones were on accounts
//! whose week or Fable window was spent, days before their renewals.

use super::super::calibrate::readings::{Break, readings, segments};
use super::super::script::{Reset, ResetKind};
use super::super::trace::{points_agent, rows};
use super::rng::Stream;

const DAY: f64 = 86_400.0;

/// Resets a fleet day in `text`, `[full, window]`, over the days its
/// readings span (a reset shows only between two readings).
pub fn rates(text: &str) -> [f64; 2] {
    let all = rows(text);
    let Some(agent) = points_agent(&all) else { return [0.0; 2] };
    let (rs, _) = readings(&all, agent);
    let (_, breaks) = segments(&rs);
    let n = |b: Break| breaks.iter().filter(|x| x.2 == b).count() as f64;
    let days = match (rs.iter().map(|r| r.row).min(), rs.iter().map(|r| r.row).max()) {
        (Some(a), Some(b)) if b > a => (b - a) as f64 / DAY,
        _ => return [0.0; 2],
    };
    [n(Break::ResetFull) / days, n(Break::ResetWindow) / days]
}

/// The grants over [0, `end`) simulated seconds at `per_day`, drawn from
/// the world's own stream; the run claims each on an account.
pub fn draw(per_day: [f64; 2], world: &str, seed: u64, end: i64) -> Vec<Reset> {
    let mut out = Vec::new();
    for (rate, kind, name) in [(per_day[0], ResetKind::Full, "resets/full"), (per_day[1], ResetKind::Window, "resets/window")] {
        if rate <= 0.0 {
            continue;
        }
        let mut s = Stream::new(world, seed, name);
        let mut t = 0.0;
        loop {
            t += s.exp(DAY / rate);
            if t >= end as f64 {
                break;
            }
            out.push(Reset { acct: 0, kind, at: t as i64 });
        }
    }
    marspot_sort::by_key(&mut out, |r| r.at);
    out
}
