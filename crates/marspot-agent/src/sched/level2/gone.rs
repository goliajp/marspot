//! When a committed switch's gain next crosses a bar `Standing::end`
//! holds it to, with nothing but the clock moving.
//!
//! A re-time works the gain of every switch whose window is open out
//! again on the pass's inputs, and cancels one whose gain is gone.
//! Between two passes on inputs only the clock moved, the hours to a
//! renewal, to a pane's earliest switch and to its going back fall at
//! the clock's speed; while the grid's order holds (`order_change`) a
//! gain moves along a straight line with them.  So the gain is worked
//! out at the pass, half way to `until` and at `until`: on a straight
//! line, the first moment one of the bars is crossed is solved for; off
//! one, the half-way moment is the answer, and the pass then asks again
//! over the half left.  A moment may come early, never late.

use super::grid::Grid;
use super::search::{NOISE, evaluate_on};
use super::standing::Standing;
use super::{Account, Input, MIN_GAIN_EFF, Pane};

/// Two gains this close lie on the same line, weeks or stall hours.
const LINE_EPS: f64 = 1e-9;

/// A committed switch saving `g` weeks and `eff` stall hours, and
/// averting a refusal soon or not, has lost its gain.
pub(super) fn gone(g: f64, eff: f64, averts: bool) -> bool {
    !still_gains(g, eff) && !(averts && g >= -NOISE && eff > 0.0)
}

/// A switch saving `g` weeks and `eff` stall hours is worth keeping.
pub(super) fn still_gains(g: f64, eff: f64) -> bool {
    g > 0.0 || (g >= -NOISE && eff >= MIN_GAIN_EFF)
}

/// Account `id` has renewed since the reading `input` gives of it.
pub(super) fn renewed(input: &Input, id: u8) -> bool {
    input.accounts.iter().any(|a| a.q.id == id && a.renewed)
}

/// The inputs as at `dh` hours after they were read, only the clock moved.
pub fn moved(accounts: &[Account], panes: &[Pane], dh: f64) -> (Vec<Account>, Vec<Pane>) {
    let mut accounts = accounts.to_vec();
    for a in &mut accounts {
        a.renewed |= a.q.t > 0.0 && a.q.t - dh <= 0.0;
        a.q.t = (a.q.t - dh).max(0.0);
        a.q.tf = (a.q.tf - dh).max(0.0);
    }
    let mut panes = panes.to_vec();
    for p in &mut panes {
        p.earliest_h = (p.earliest_h - dh).max(0.0);
        p.left = p.left.map(|(id, h)| (id, (h - dh).max(0.0)));
    }
    (accounts, panes)
}

/// The gains of the committed first switches, `(gain, gain_eff, averts)`,
/// as a re-time at `now + dh` hours works them out on `input` moved by
/// the clock; `None` when the standing plan does not hold there.
fn gains_at(standing: &Standing, input: &Input, now: i64, ds: i64, sids: &[u64]) -> Option<Vec<(f64, f64, bool)>> {
    let t = now + ds;
    let (accounts, panes) = moved(input.accounts, input.panes, ds as f64 / 3600.0);
    let at = Input { accounts: &accounts, panes: &panes, ..input.clone() };
    let g = Grid::new(&at);
    let kept: Vec<(u64, u8, f64, f64)> = standing.switches.iter().filter(|s| s.open_at > t).map(|s| (s.sid, s.order, s.gain, s.gain_eff)).collect();
    let plan = evaluate_on(&at, &g, &standing.schedules(&at, &g, t)?, &kept);
    sids.iter().map(|sid| plan.switches.iter().find(|x| x.sid == *sid && x.order == 0).map(|x| (x.gain, x.gain_eff, x.exempt))).collect()
}

/// The first second after `now`, up to `until`, at which a committed
/// first switch's gain or stall hours may cross a bar of
/// `Standing::end`; `None` when none can before `until`.
pub fn crossing(standing: &Standing, input: &Input, now: i64, until: i64) -> Option<i64> {
    // a switch onto a renewed account is not ended for its gain until a
    // reading comes (`Standing::end`), so no bar of its gain is a crossing
    let sids: Vec<u64> = standing
        .switches
        .iter()
        .filter(|s| s.order == 0 && s.open_at <= now && s.dead_at > now && !renewed(input, s.to))
        .map(|s| s.sid)
        .collect();
    let span = until - now;
    if sids.is_empty() || span < 2 {
        return None;
    }
    let half = span / 2;
    // a window the pass placed at its own moment opened after the pass
    // ended what it had to: the next pass ends it if it has to.  That
    // pass, unless a search is due, works out the same plan as here
    // (`pass::timed`, same kept switches) and `Standing::end` cancels
    // with the same `gone` the switches left here, so each pass asked
    // for a second later ends a switch.  A search in between (no kept
    // switches) may keep one; the pass after it is a re-time again, as
    // searches come no oftener than `trigger::EVERY_S` but on a refusal
    // or a closed account, so passes a second apart end within the
    // committed switches' count
    let Some(a) = gains_at(standing, input, now, 0, &sids).filter(|a| !a.iter().any(|x| gone(x.0, x.1, x.2))) else {
        return Some(now + 1);
    };
    let (Some(b), Some(c)) = (gains_at(standing, input, now, half, &sids), gains_at(standing, input, now, span, &sids)) else {
        return Some(now + half);
    };
    let mut first: Option<f64> = None;
    for k in 0..sids.len() {
        for (v0, v1, v2, bars) in [(a[k].0, b[k].0, c[k].0, [0.0, -NOISE]), (a[k].1, b[k].1, c[k].1, [MIN_GAIN_EFF, 0.0])] {
            let slope = (v2 - v0) / span as f64;
            if (v1 - (v0 + slope * half as f64)).abs() > LINE_EPS {
                return Some(now + half);
            }
            for bar in bars {
                // the side of the bar `v0` is on changes where the line meets it
                let s = (bar - v0) / slope;
                if slope != 0.0 && s > 0.0 && first.is_none_or(|f| s < f) {
                    first = Some(s);
                }
            }
        }
    }
    // the line is met within float noise of `s`: a second or two early
    first.filter(|s| *s <= span as f64).map(|s| now + (s.floor() as i64 - 2).max(1))
}
