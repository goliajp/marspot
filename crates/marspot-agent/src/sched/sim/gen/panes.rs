//! Each pane of a trace, put back together from its lines: when it was
//! first and last seen, its project, its turns, its use per hour, and
//! the hours someone was at it.

use std::collections::{BTreeMap, BTreeSet};

use super::line::Rec;

pub const HOUR: i64 = 3600;
/// Panes first seen this soon after the trace starts were already open.
pub const SNAPSHOT: i64 = 600;
/// A pane last seen this close to the trace's end may still be open.
pub const OPEN_AT_END: i64 = 3600;

#[derive(Clone, Debug, Default)]
pub struct Pane {
    pub agent: String,
    pub sid: String,
    pub proj: Option<String>,
    /// The class its first `pane` line names, Fable or not: the one a
    /// run reads it as (none when no line names one).
    pub fable: Option<bool>,
    pub first: i64,
    pub last: i64,
    pub end: Option<i64>,
    /// Turns, (busy from, rest from); only those whose start was seen.
    pub turns: Vec<(i64, i64)>,
    /// Rests between two seen turns, seconds.
    pub rests: Vec<f64>,
    /// Busy seconds per hour start, every turn counted.
    pub busy: BTreeMap<i64, f64>,
    /// Use per hour start: `[fable, other, 0]` points for an agent
    /// metered in points, `[in, cached, out]` tokens otherwise.
    pub used: BTreeMap<i64, [f64; 3]>,
    /// A use line of this pane carried points.
    pub points: bool,
    /// Hour starts someone was there: by `attend`, and by `boundary`.
    pub attend: Vec<i64>,
    pub user: Vec<i64>,
    /// `compacted` lines: when, before, after.
    pub compacted: Vec<(i64, f64, f64)>,
    /// Busy or not, since when, and whether that start was seen.
    state: Option<(bool, i64, bool)>,
}

pub fn hour_of(at: i64) -> i64 {
    at - at.rem_euclid(HOUR)
}

/// Adds the seconds of [a, b) to the hours they fall in.
pub fn spread(map: &mut BTreeMap<i64, f64>, a: i64, b: i64) {
    let mut t = a;
    while t < b {
        let next = (hour_of(t) + HOUR).min(b);
        *map.entry(hour_of(t)).or_default() += (next - t) as f64;
        t = next;
    }
}

impl Pane {
    fn turn(&mut self, at: i64, busy: bool) {
        match self.state {
            Some((was, _, _)) if was == busy => return,
            Some((true, from, known)) => {
                spread(&mut self.busy, from, at);
                // a pane's first line only says its state; it did not start then
                if known {
                    self.turns.push((from, at));
                }
            }
            Some((false, from, true)) if self.turns.last().is_some_and(|t| t.1 == from) => self.rests.push((at - from) as f64),
            _ => {}
        }
        self.state = Some((busy, at, self.state.is_some()));
    }

    /// The pane's end: its last line when that is an end line or is not
    /// near the trace's end; none while it may still be open.  An end
    /// line with lines after it was an unbinding, not the end.
    pub fn ended(&self, trace_end: i64) -> Option<i64> {
        (self.end == Some(self.last) || self.last < trace_end - OPEN_AT_END).then_some(self.last)
    }
}

/// Every pane of `recs`, keyed by agent and pane number.
pub fn panes(recs: &[Rec<'_>]) -> BTreeMap<(String, String), Pane> {
    let mut out: BTreeMap<(String, String), Pane> = BTreeMap::new();
    for r in recs {
        let (Some(agent), Some(sid)) = (r.get("agent"), r.get("sid")) else { continue };
        if sid == "0" || !matches!(r.kind, "pane" | "turn" | "use" | "boundary" | "attend" | "compacted") {
            continue;
        }
        let p = out.entry((agent.to_string(), sid.to_string())).or_insert_with(|| Pane { agent: agent.into(), sid: sid.into(), first: r.at, ..Pane::default() });
        p.last = r.at;
        match r.kind {
            "pane" if r.get("end") == Some("1") => p.end = Some(r.at),
            // the collector writes `proj=` with no value when the pane's cwd is unknown
            "pane" => {
                p.proj = r.get("proj").filter(|v| !v.is_empty()).map(str::to_string).or(p.proj.take());
                if p.fable.is_none() {
                    p.fable = r.get("class").map(|c| c == "fable");
                }
            }
            "turn" => p.turn(r.at, r.get("state") == Some("busy")),
            "use" => use_line(p, r),
            "boundary" if r.get("user") == Some("1") => p.user.push(hour_of(r.at)),
            "attend" if r.num("keys").unwrap_or(0.0) > 0.0 || r.num("focus_s").unwrap_or(0.0) > 0.0 => p.attend.push(r.int("hour").unwrap_or(hour_of(r.at))),
            "compacted" => p.compacted.push((r.at, r.num("before").unwrap_or(0.0), r.num("after").unwrap_or(0.0))),
            _ => {}
        }
    }
    out
}

fn use_line(p: &mut Pane, r: &Rec<'_>) {
    let add = if r.get("pts").is_some() {
        p.points = true;
        let pts = r.num("pts").unwrap_or(0.0);
        if r.get("class") == Some("fable") { [pts, 0.0, 0.0] } else { [0.0, pts, 0.0] }
    } else {
        [r.num("in").unwrap_or(0.0), r.num("cached").unwrap_or(0.0), r.num("out").unwrap_or(0.0)]
    };
    let cell = p.used.entry(hour_of(r.at)).or_default();
    for (c, a) in cell.iter_mut().zip(add) {
        *c += a;
    }
}

/// A pane's use per busy hour.  Use in an hour without a turn goes to
/// the pane's busy hour before it (after it when there is none before),
/// so the hours keep all the use; a pane never seen busy keeps its use
/// hours as they are.
pub fn busy_hours(p: &Pane) -> Vec<[f64; 3]> {
    if p.busy.is_empty() {
        return p.used.values().copied().collect();
    }
    let mut hours: BTreeMap<i64, [f64; 3]> = p.busy.keys().map(|h| (*h, [0.0; 3])).collect();
    for (h, u) in &p.used {
        let key = hours.range(..=*h).next_back().or_else(|| hours.range(*h..).next()).map(|(k, _)| *k);
        if let Some(cell) = key.and_then(|k| hours.get_mut(&k)) {
            for (c, a) in cell.iter_mut().zip(u) {
                *c += a;
            }
        }
    }
    hours.into_values().collect()
}

/// Busy seconds of `p` in [a, b).
pub fn busy_between(p: &Pane, a: i64, b: i64) -> f64 {
    p.turns.iter().map(|(x, y)| ((*y).min(b) - (*x).max(a)).max(0) as f64).sum()
}

/// The turn and rest lengths of every pane of `recs`, seconds.
pub fn turn_rest(recs: &[Rec<'_>]) -> (Vec<f64>, Vec<f64>) {
    let all = panes(recs);
    let metered: BTreeSet<&str> = all.values().filter(|p| p.points).map(|p| p.agent.as_str()).collect();
    let (mut turns, mut rests) = (Vec::new(), Vec::new());
    for p in all.values().filter(|p| metered.contains(p.agent.as_str())) {
        turns.extend(p.turns.iter().map(|(a, b)| (b - a) as f64));
        rests.extend(p.rests.iter().copied());
    }
    (turns, rests)
}
