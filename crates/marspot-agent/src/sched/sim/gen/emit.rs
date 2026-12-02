//! One generated pane: its pane lines, turns, use, attendance,
//! compactions and helpers, drawn from its group's fit and its own
//! stream.

use std::collections::BTreeMap;

use super::fit::{Group, Usage};
use super::fit_more::hour_of_day;
use super::line::Out;
use super::panes::{HOUR, hour_of};
use super::rng::Stream;
use crate::detmath;
use crate::sched::sim::world::Load;

pub const WEEK: i64 = 7 * 86_400;
const CELL: i64 = 300;
/// Helpers one pane starts at most; their ids are the pane's times this.
const HELPERS_MAX: u64 = 100;

/// What every pane of a run shares.
pub struct Run<'a> {
    pub load: &'a Load,
    pub growth: f64,
    pub start: i64,
    pub end: i64,
    pub out: Vec<(i64, String)>,
}

/// A pane to make: its number, birth, lifetime, whether it was open
/// before the run started (its first rest is then partly over), and the
/// streams its attendance and its class are drawn from, apart from its
/// load's: drawing the class from the load's stream would move every
/// later draw of the pane.
pub struct Spawn {
    pub sid: u64,
    pub born: i64,
    pub life: f64,
    pub initial: bool,
    pub attend: Stream,
    pub class: Stream,
}

impl Spawn {
    /// Pane `what` of `world`'s run for `seed`.
    pub fn new((world, seed, what): (&str, u64, &str), sid: u64, born: i64, life: f64, initial: bool) -> Spawn {
        let attend = Stream::new(world, seed, &format!("attend/{what}"));
        let class = Stream::new(world, seed, &format!("class/{what}"));
        Spawn { sid, born, life, initial, attend, class }
    }
}

impl Run<'_> {
    fn push(&mut self, o: Out) {
        self.out.push(o.done());
    }

    fn line(&self, at: i64, kind: &str, g: &Group, sid: u64) -> Out {
        Out::new(at, kind).kv("agent", &g.agent).kv("sid", sid)
    }

    pub fn pane(&mut self, g: &Group, s: &mut Stream, sp: &mut Spawn) {
        let death = (sp.born + sp.life as i64).min(self.end);
        let (fable, phi) = match (&g.usage, self.load.phi) {
            (Usage::Points { .. }, Some(phi)) => (Some(phi >= 0.5), phi),
            (Usage::Points { phi, fable_panes, .. }, None) => {
                // no pane's class known: every pane used nothing, so its φ is moot
                let fable = fable_panes.map(|f| sp.class.uniform() < f);
                let k = usize::from(fable != Some(true));
                (fable, phi[k].draw(s).or_else(|| phi[1 - k].draw(s)).unwrap_or(0.0))
            }
            (Usage::Tokens { .. }, _) => (Some(false), 0.0),
        };
        let line = self.line(sp.born, "pane", g, sp.sid).kv("proj", &g.proj);
        self.push(match fable {
            Some(f) => line.kv("class", if f { "fable" } else { "plain" }),
            None => line,
        });
        let turns = turns(g, s, sp.born, death, sp.initial);
        for (a, b) in &turns {
            self.push(self.line(*a, "turn", g, sp.sid).kv("state", "busy"));
            if *b < death {
                self.push(self.line(*b, "turn", g, sp.sid).kv("state", "rest"));
            }
        }
        self.usage(g, s, sp.sid, (fable, phi), &turns);
        self.attend(g, &mut sp.attend, sp.sid, sp.born, death);
        if matches!(g.usage, Usage::Points { .. }) {
            self.context(g, s, sp.sid, &turns);
        }
        self.helpers(g, s, sp.sid, &turns);
        if death < self.end {
            self.push(self.line(death, "pane", g, sp.sid).kv("end", 1));
        }
    }

    fn usage(&mut self, g: &Group, s: &mut Stream, sid: u64, (fable, phi): (Option<bool>, f64), turns: &[(i64, i64)]) {
        let mut cells: BTreeMap<i64, f64> = BTreeMap::new();
        for (a, b) in turns {
            let mut t = *a;
            while t < *b {
                let next = (t - t.rem_euclid(CELL) + CELL).min(*b);
                *cells.entry(t - t.rem_euclid(CELL)).or_default() += (next - t) as f64;
                t = next;
            }
        }
        let mut hours: BTreeMap<i64, f64> = BTreeMap::new();
        for (c, secs) in &cells {
            *hours.entry(hour_of(*c)).or_default() += secs;
        }
        for (h, busy) in hours {
            let weeks = ((h - self.start) / WEEK) as f64;
            let grow = detmath::exp(weeks * detmath::ln(1.0 + self.growth)) * self.load.use_scale;
            let hour = draw_hour(&g.usage, s, fable).map(|x| x.map(|v| v * grow));
            let Some(hour) = hour else { continue };
            for (c, secs) in cells.range(h..h + HOUR) {
                let share = secs / busy;
                self.use_cell(g, sid, *c, hour.map(|v| v * share), phi);
            }
        }
    }

    fn use_cell(&mut self, g: &Group, sid: u64, cell: i64, v: [f64; 3], phi: f64) {
        if !matches!(g.usage, Usage::Points { .. }) {
            let o = self.line(cell, "use", g, sid).kv("model", "-");
            self.push(o.kv("in", v[0].round()).kv("cached", v[1].round()).kv("out", v[2].round()));
            return;
        }
        let fable = v[0] * phi * self.load.fable_scale;
        for (class, pts) in [("fable", fable), ("other", v[0] * (1.0 - phi))] {
            if pts >= 0.000_05 {
                self.push(self.line(cell, "use", g, sid).kv("class", class).kv("pts", format!("{pts:.4}")));
            }
        }
    }

    fn attend(&mut self, g: &Group, s: &mut Stream, sid: u64, born: i64, death: i64) {
        let mut h = hour_of(born);
        while h <= death && h + HOUR <= self.end {
            if s.uniform() < g.attend[hour_of_day(h)] {
                self.push(self.line(h + HOUR, "attend", g, sid).kv("hour", h).kv("keys", 1));
            }
            h += HOUR;
        }
    }

    fn context(&mut self, g: &Group, s: &mut Stream, sid: u64, turns: &[(i64, i64)]) {
        let (Some(slope), Some(mut limit)) = (g.ctx_growth.draw(s), g.compact_before.draw(s)) else { return };
        let mut ctx = 0.0;
        for (a, b) in turns {
            ctx += slope * (b - a) as f64 / HOUR as f64;
            if ctx >= limit && *b < self.end {
                let after = g.compact_after.draw(s).unwrap_or(0.0);
                let o = self.line(*b, "compacted", g, sid).kv("before", ctx.round()).kv("after", after.round());
                self.push(o.kv("trigger", "auto"));
                ctx = after;
                limit = g.compact_before.draw(s).unwrap_or(limit);
            }
        }
    }

    fn helpers(&mut self, g: &Group, s: &mut Stream, sid: u64, turns: &[(i64, i64)]) {
        let mut k = 0;
        for (a, b) in turns {
            let mut t = *a;
            while t < *b && k < HELPERS_MAX {
                let piece = (b - t).min(CELL);
                if s.chance(g.helper_rate, piece as f64) {
                    let id = sid * HELPERS_MAX + k;
                    k += 1;
                    let (agent, model) = g.helper_models.get(s.below(g.helper_models.len())).cloned().unwrap_or_else(|| (g.agent.clone(), "-".into()));
                    let o = Out::new(t, "helper").kv("id", id).kv("state", "started").kv("parent", sid);
                    self.push(o.kv("agent", agent).kv("model", model));
                    let stop = t + g.helper_lives.draw(s).unwrap_or((b - t) as f64) as i64;
                    if stop < self.end {
                        self.push(Out::new(stop, "helper").kv("id", id).kv("state", "stopped"));
                    }
                }
                t += piece;
            }
        }
    }
}

/// One busy hour's use: points by the pane's class (the other class's
/// when that one has nothing, or the class is unknown), or a recorded
/// hour of tokens.
fn draw_hour(u: &Usage, s: &mut Stream, fable: Option<bool>) -> Option<[f64; 3]> {
    match u {
        Usage::Points { rate, .. } => {
            let main = usize::from(fable != Some(true));
            let r = if rate[main].is_empty() { &rate[1 - main] } else { &rate[main] };
            r.draw(s).map(|p| [p, 0.0, 0.0])
        }
        Usage::Tokens { hours } => (!hours.is_empty()).then(|| hours[s.below(hours.len())]),
    }
}

/// Turns of a pane open in [born, death): rest, then busy, again and
/// again.  A pane open before the run starts is part way into a rest.
fn turns(g: &Group, s: &mut Stream, born: i64, death: i64, initial: bool) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut t = born;
    let mut first = true;
    while t < death {
        let (Some(rest), Some(busy)) = (g.rests.draw(s), g.turns.draw(s)) else { break };
        let rest = if first && initial { rest * s.uniform() } else { rest };
        first = false;
        t += (rest as i64).max(1);
        if t >= death {
            break;
        }
        let end = (t + (busy as i64).max(1)).min(death);
        out.push((t, end));
        t = end;
    }
    out
}
