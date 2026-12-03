//! The fleet between two events: every speed holds, so each account
//! is drawn down in a straight line; an account that would run out
//! before the next event gets an event of its own at that moment.  At
//! an event the panes an account can no longer answer are refused.
//!
//! A pane whose main model is Fable is refused where the Fable window
//! is spent; any other pane's Fable share falls to other models there
//! and it is refused only where the week is spent.  Once refused a pane
//! stays so until the account it is on has room for its main model: its
//! own again, or the one it is moved to.  Moved to one with no such room
//! it stays refused and is not refused anew.  Until then it is served
//! nothing.  An account with a
//! five-hour window (`five`) gives nothing while it is spent, and a
//! renewal of one is a moment the fleet is run up to.

use super::five;
use super::price::Price;
use super::script::{Quota, Script};
use super::state::{Ev, State};

const EPS: f64 = 1e-12;
/// A context this long is compacted to `COMPACTED` tokens.
const COMPACT_AT: u64 = 800_000;
const COMPACTED: u64 = 40_000;

/// Pane `k`'s speeds now, `[Fable, other]` weeks an hour, before its
/// account is asked: zero while it rests, stalls or is blocked.
pub fn asked(st: &State, s: &Script, k: usize) -> [f64; 2] {
    let p = &st.panes[k];
    match p.turn {
        Some(t) if p.alive => s.panes[k].turns[t].rate,
        _ => [0.0; 2],
    }
}

fn served_now(st: &State, k: usize) -> bool {
    let p = &st.panes[k];
    !p.blocked && st.now >= p.stall_until
}

/// What pane `k` draws from its windowed account `a`: its Fable share
/// falls to other models where the window is spent.
fn split(rate: [f64; 2], fable_main: bool, phi: f64) -> [f64; 2] {
    if !fable_main && phi <= EPS { [0.0, rate[0] + rate[1]] } else { rate }
}

/// What each windowed account is asked for an hour, `[Fable, other]`,
/// with the use stalled or blocked panes go short of over `dt_h` and of
/// it the attended panes'; credited panes take theirs as they go.
fn draws(st: &mut State, s: &Script, dt_h: f64, price: &mut Price) -> (Vec<[f64; 2]>, [f64; 2], f64) {
    let mut draw = vec![[0.0f64; 2]; st.windowed.len()];
    let mut short = [0.0f64; 2];
    let mut short_att = 0.0;
    for i in 0..st.live.len() {
        let k = st.live[i];
        let rate = asked(st, s, k);
        if rate[0] + rate[1] <= 0.0 {
            continue;
        }
        let p = &st.panes[k];
        if p.quota == Quota::Credits {
            let Some(j) = st.credited.iter().position(|a| a.id == p.on) else { continue };
            let (paid, unserved) = st.credited[j].take((rate[0] + rate[1]) * dt_h, st.now);
            price.credits(st.now, paid, unserved);
            continue;
        }
        if st.now < p.stall_until {
            // a refused pane's stall is the refusal's price, not a wait
            continue;
        }
        if !served_now(st, k) {
            short[0] += rate[0] * dt_h;
            short[1] += rate[1] * dt_h;
            if p.attended {
                short_att += (rate[0] + rate[1]) * dt_h;
            }
            continue;
        }
        let Some(j) = st.windowed_ix(p.on) else { continue };
        let d = split(rate, p.fable_main, st.windowed[j].phi());
        draw[j][0] += d[0];
        draw[j][1] += d[1];
    }
    (draw, short, short_att)
}

/// The fleet from `st.now` to `t1`, five-hour renewals on the way taken
/// as they come.
pub fn advance(st: &mut State, s: &Script, t1: i64, price: &mut Price) {
    while let Some(r) = five::due(st, t1) {
        span(st, s, r, price);
        five::renew(st, r);
    }
    span(st, s, t1, price);
    five::renew(st, t1);
}

fn span(st: &mut State, s: &Script, t1: i64, price: &mut Price) {
    let dt_h = (t1 - st.now) as f64 / 3600.0;
    if dt_h <= 0.0 {
        return;
    }
    let (draw, mut short, mut short_att) = draws(st, s, dt_h, price);
    // what each account gives, in proportion when it gives out inside the
    // interval (only ever its last second, which the run-out event rounds up)
    let mut give = vec![1.0f64; st.windowed.len()];
    for (j, a) in st.windowed.iter().enumerate() {
        let (f, n) = (draw[j][0] * dt_h, draw[j][1] * dt_h);
        let mut g: f64 = 1.0;
        if f > EPS {
            g = g.min(a.phi() / f);
        }
        if f + n > EPS {
            g = g.min(a.w / (f + n));
        }
        g = g.min(five::give(st, j, f + n));
        give[j] = g.clamp(0.0, 1.0);
        short[0] += f * (1.0 - give[j]);
        short[1] += n * (1.0 - give[j]);
    }
    for i in 0..st.live.len() {
        let k = st.live[i];
        let rate = asked(st, s, k);
        let p = &st.panes[k];
        if p.quota != Quota::Window || rate[0] + rate[1] <= 0.0 || !served_now(st, k) {
            continue;
        }
        let Some(j) = st.windowed_ix(p.on) else { continue };
        let d = split(rate, p.fable_main, st.windowed[j].phi()).map(|x| x * dt_h * give[j]);
        let p = &mut st.panes[k];
        p.unwritten[0] += d[0];
        p.unwritten[1] += d[1];
        if d[0] + d[1] > EPS {
            p.last_reply = Some(t1);
            let grown = p.ctx + ((d[0] + d[1]) * p.ctx_per_week) as u64;
            p.ctx = if grown >= COMPACT_AT { COMPACTED } else { grown };
        }
        if p.attended && give[j] < 1.0 {
            short_att += (rate[0] + rate[1]) * dt_h * (1.0 - give[j]);
        }
    }
    take(st, &draw, &give, dt_h, price);
    price.short(st.now, t1, short, short_att);
    st.now = t1;
}

/// Each windowed account gives its share of what it was asked for
/// `dt_h`; what they served and the pane hours open are counted.
fn take(st: &mut State, draw: &[[f64; 2]], give: &[f64], dt_h: f64, price: &mut Price) {
    let mut served = 0.0;
    for (j, a) in st.windowed.iter_mut().enumerate() {
        let (w, v) = (a.w, a.v);
        a.take(draw[j][0] * dt_h * give[j], draw[j][1] * dt_h * give[j]);
        served += w - a.w;
        st.served[j][0] += w - a.w;
        st.served[j][1] += v - a.v;
        if let Some(Some(f)) = st.five.get_mut(j) {
            f.left = (f.left - (w - a.w)).max(0.0);
        }
    }
    let open = st.live.iter().filter(|k| st.panes[**k].quota == Quota::Window).count();
    price.load(st.now, served, open as f64 * dt_h);
}

/// Whether windowed account `j` can answer pane `k` now.
fn answers(st: &State, s: &Script, k: usize, j: usize) -> bool {
    let a = &st.windowed[j];
    let rate = s.panes[k].turns.get(st.panes[k].turn.unwrap_or(usize::MAX)).map_or([0.0, 1.0], |t| t.rate);
    let room = if st.panes[k].fable_main && (rate[0] > 0.0 || st.panes[k].blocked) { a.phi() > EPS } else { a.w > EPS };
    room && !five::spent(st, j)
}

/// Panes in a turn that their account can no longer answer are refused
/// (stalled `tau_s`, recorded for the next pass, priced); blocked panes
/// their account answers again go on.
pub fn refusals(st: &mut State, s: &Script, tau_s: i64, price: &mut Price) {
    let now = st.now;
    for i in 0..st.live.len() {
        let k = st.live[i];
        let p = &st.panes[k];
        if p.quota != Quota::Window || !p.alive {
            continue;
        }
        let Some(j) = st.windowed_ix(p.on) else { continue };
        let ok = answers(st, s, k, j);
        let busy = p.turn.is_some();
        let p = &mut st.panes[k];
        if p.blocked && ok {
            p.blocked = false;
        } else if !p.blocked && !ok && busy {
            p.blocked = true;
            p.stall_until = now + tau_s;
            p.refused_at = Some(now);
            st.refused.push((p.sid, now));
            st.q.push(now + tau_s, Ev::Stall(k));
            let rate = asked(st, s, k);
            price.refusal(now, &st.panes[k], rate);
        }
    }
}

/// Each windowed account's run-out at the speeds now, as an event; while
/// the speeds hold, the moment worked out when they began stands, so
/// rounding up at each event does not push it on.
pub fn schedule_out(st: &mut State, s: &Script) {
    let mut draw = vec![[0.0f64; 2]; st.windowed.len()];
    for &k in &st.live {
        let p = &st.panes[k];
        if p.quota != Quota::Window || !served_now(st, k) {
            continue;
        }
        let Some(j) = st.windowed_ix(p.on) else { continue };
        let d = split(asked(st, s, k), p.fable_main, st.windowed[j].phi());
        draw[j][0] += d[0];
        draw[j][1] += d[1];
    }
    for (j, d) in draw.iter().enumerate() {
        let out = st.windowed[j].runs_out_in(d[0], d[1]);
        let out = match (out, five::out_in(st, j, d[0] + d[1])) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let at = out.map(|secs| st.now + (secs.ceil() as i64).max(1));
        if st.out_at[j].is_some_and(|(was, t)| was == *d && t > st.now) {
            continue;
        }
        st.out_gen[j] += 1;
        st.out_at[j] = at.map(|t| (*d, t));
        if let Some(at) = at {
            st.q.push(at, Ev::Out(j, st.out_gen[j]));
        }
    }
}
