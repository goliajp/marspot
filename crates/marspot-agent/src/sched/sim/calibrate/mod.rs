//! Calibration: whether the simulator's quota model and today's rule
//! in it agree with what a collected trace recorded.
//!
//! C1 runs the record's own placement (`Kind::Actual`: each pane where
//! the record has it, every reset as the readings after it show) over
//! the span the readings cover and sets each account's use between
//! breaks against the readings.  C2 runs today's rule over the span it
//! decided alone (from the first reading to the executor's first
//! switch), given the moves it did not make (a pane bound anew where
//! it was not, a person's own move), and sets its moves against the
//! recorded ones, its readings against C1's bars.  Both are
//! provisional until every account has renewed twice inside the data.

pub mod before;
pub mod cascade;
pub mod beside;
pub mod compare;
pub mod cut;
pub mod differ;
pub mod external;
pub mod gaps;
pub mod live;
pub mod onrecord;
pub mod readings;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod onrecord_tests;

use std::collections::BTreeMap;

use compare::{Move, Row};
use cut::Cut;
use readings::{Break, segments};

use super::{Config, Kind, Outcome};
use crate::sched::sim::trace::{acct, get};

/// Renewals per account the verdict needs to stand.
pub const RENEWALS: usize = 2;

pub struct C1 {
    pub rows: Vec<Row>,
    pub mean: [Option<f64>; 2],
    /// Recorded refusals: when, account, the run's nearest run-out (seconds off).
    pub outs: Vec<(i64, u8, Option<i64>)>,
    pub pass: bool,
}

/// Accounts at a moment: id, recorded (week, Fable) used, simulated.
pub type Accounts = Vec<(u8, Option<(f64, f64)>, Option<(f64, f64)>)>;

pub struct C2 {
    pub matched: Vec<(Move, Option<Move>)>,
    pub extra: Vec<Move>,
    /// Every move of the run with its reason, refused panes' too.
    pub why: Vec<(Move, String)>,
    /// At each recorded move the run did not match, the accounts as
    /// recorded and as run: account, (week, Fable) used each.
    pub inputs: Vec<(Move, Accounts)>,
    pub rate: Option<f64>,
    pub readings: C1,
    /// The free run's moves a day per kind against the record's.
    pub per_day: BTreeMap<String, (f64, f64, bool)>,
    /// On record, when the shell's event log was given.
    pub on: Option<onrecord::OnRecord>,
    pub pass: bool,
}

/// What C2 on record reads besides the trace: the shell's event log
/// (`alloc_events`) and its own log, as text.
#[derive(Clone, Copy, Default)]
pub struct Sources<'a> {
    pub events: Option<&'a str>,
    pub log: Option<&'a str>,
}

pub struct Calibration {
    pub span: (i64, i64),
    pub dropped: usize,
    /// Rows the shell's event log kept out of the span's days.
    pub gaps: Vec<gaps::Gap>,
    pub resets: Vec<(i64, u8, Break)>,
    pub renewals: Vec<(u8, usize)>,
    pub c1: C1,
    /// C1 again, with each account's use from outside as a load.
    pub c1_ext: C1,
    /// Per account: the estimate at the end of the data, and the weeks
    /// the run with it was given from outside.
    pub external: Vec<(u8, Option<crate::sched::external::Rate>, f64)>,
    pub c2: Option<(i64, C2)>,
}

impl Calibration {
    /// Every account renewed `RENEWALS` times or more inside the data.
    pub fn standing(&self) -> bool {
        !self.renewals.is_empty() && self.renewals.iter().all(|r| r.1 >= RENEWALS)
    }
}

/// The run of `policy` over `c`; `actual`: with the record's moves.
pub fn run(c: &Cut, policy: Kind, actual: bool) -> Outcome {
    let mut cfg = Config::new(&c.script, policy, "calibrate", 0);
    cfg.warmup = 0;
    cfg.probes = &c.probes;
    cfg.feeds = &c.feeds;
    cfg.rebinds = &c.rebinds;
    cfg.sets = &c.sets;
    cfg.before = Some(&c.before);
    // today's rule's own moves are the run's to make; the others it is given
    cfg.moves = if actual { &c.moves } else { &c.external };
    super::run(&cfg)
}

/// The windowed agent's refusals the record ties to an account.
fn refusals(rows: &[(i64, &str, &str)], agent: &str, (t0, t1): (i64, i64)) -> Vec<(i64, u8)> {
    rows.iter().filter(|r| r.1 == "refused" && r.0 >= t0 && r.0 <= t1 && get(r.2, "agent") == Some(agent)).filter_map(|r| Some((r.0, acct(r.2)?))).collect()
}

/// C1 on a run of `c`.
pub fn c1(c: &Cut, o: &Outcome, refused: &[(i64, u8)]) -> C1 {
    let (segs, _) = segments(&c.readings);
    let rows = compare::rows(&segs, &o.record, c.origin);
    let mean = compare::mean_error(&rows);
    let outs = compare::outs(refused, &o.record, c.origin);
    let pass = rows.iter().all(|r| r.pass[0] && r.pass[1]) && mean.iter().all(|m| m.is_none_or(|m| m.abs() <= compare::MEAN)) && outs.iter().all(|o| o.2.is_some_and(|d| d.abs() <= compare::OUT_S));
    C1 { rows, mean, outs, pass }
}

/// Today's rule's recorded moves in the span: neither a refused pane's
/// (`why=out`) nor the executor's or a person's.
fn recorded_moves(rows: &[(i64, &str, &str)], agent: &str, (t0, t1): (i64, i64)) -> Vec<Move> {
    rows.iter()
        .filter(|r| r.1 == "move" && r.0 >= t0 && r.0 <= t1 && get(r.2, "agent") == Some(agent) && get(r.2, "by") == Some("rule") && get(r.2, "why").is_some_and(|w| w != "out"))
        .filter_map(|r| Some((r.0, get(r.2, "sid")?.parse().ok()?, acct(r.2)?)))
        .collect()
}

/// The run's moves with their reasons.
fn run_moves(o: &Outcome, origin: i64) -> Vec<(Move, String)> {
    o.log
        .iter()
        .filter(|l| l.1 == "sim.switch")
        .filter_map(|l| Some(((l.0 + origin, get(&l.2, "sid")?.parse().ok()?, get(&l.2, "to")?.parse().ok()?), get(&l.2, "why")?.to_string())))
        .collect()
}

/// The executor's first switch: where today's rule stopped deciding alone.
pub fn executor_from(rows: &[(i64, &str, &str)]) -> Option<i64> {
    rows.iter().filter(|r| r.1 == "move" && get(r.2, "by") == Some("exec")).map(|r| r.0).min()
}

/// C1 and C2 on `text`; C2 ends at `to`, or at the executor's first switch.
pub fn calibrate(text: &str, to: Option<i64>) -> Result<Calibration, String> {
    calibrate_with(text, to, Sources::default())
}

/// As `calibrate`, C2 judged on record from `src`.
pub fn calibrate_with(text: &str, to: Option<i64>, src: Sources<'_>) -> Result<Calibration, String> {
    let all = super::trace::rows(text);
    let mut whole = cut::cut(text, None, None)?;
    let span = (whole.from, whole.to);
    let refused = refusals(&all, &whole.agent, span);
    let o = run(&whole, Kind::Actual, true);
    let c1 = c1(&whole, &o, &refused);
    // local use as the live scheduler has it: the used rows, by the account each names
    let local = external::local(&all, &whole.agent);
    let est = external::estimate(&whole.readings, |id, a, b| local.get(&id).map_or([0.0; 2], |c| external::local_in(c, a, b)));
    let given = external::add(&mut whole.script, &est, whole.origin);
    let c1_ext = self::c1(&whole, &run(&whole, Kind::Actual, true), &refused);
    let resets = whole.breaks.iter().filter(|b| b.2.reset()).map(|b| (b.0, b.1, b.2)).collect();
    let mut ids: Vec<u8> = whole.readings.iter().map(|r| r.acct).collect();
    marspot_sort::all(&mut ids);
    ids.dedup();
    let external = ids.iter().map(|id| (*id, est.last.get(id).copied(), given.get(id).copied().unwrap_or(0.0))).collect();
    let renewals = readings::renewals(&whole.breaks, ids);
    let c2 = match to.or_else(|| executor_from(&all)).filter(|t| *t > whole.from) {
        Some(t1) => Some((t1, c2(text, &all, t1, &est, src)?)),
        None => None,
    };
    Ok(Calibration { span, dropped: whole.dropped, gaps: whole.gaps.clone(), resets, renewals, c1, c1_ext, external, c2 })
}

fn c2(text: &str, all: &[(i64, &str, &str)], t1: i64, est: &external::Estimates, src: Sources<'_>) -> Result<C2, String> {
    let mut c = cut::cut(text, None, Some(t1))?;
    // the accounts carry their use from outside as in C1 judged with it
    external::add(&mut c.script, est, c.origin);
    let o = run(&c, Kind::Today, false);
    let span = (c.from, c.to);
    let readings = c1(&c, &o, &refusals(all, &c.agent, span));
    let rec = recorded_moves(all, &c.agent, span);
    let why = run_moves(&o, c.origin);
    let resting: Vec<Move> = why.iter().filter(|m| m.1 != "out").map(|m| m.0).collect();
    let (matched, extra) = compare::matched(&rec, &resting, Config::new(&c.script, Kind::Today, "", 0).read_s);
    let hits = matched.iter().filter(|m| m.1.is_some()).count();
    let inputs = matched.iter().filter(|m| m.1.is_none()).map(|m| (m.0, compare::inputs_at(m.0.0, &c.readings, &o.record, c.origin))).collect();
    let rate = (!matched.is_empty()).then(|| hits as f64 / matched.len() as f64);
    let every = onrecord::recorded(all, &c.agent, span);
    let run: Vec<(i64, String)> = why.iter().map(|m| (m.0.0, m.1.clone())).collect();
    let per_day = onrecord::per_day(&every, &run, (span.1 - span.0) as f64 / 86_400.0);
    let on = match src.events {
        Some(ev) => Some(on_record(text, ev, src.log.unwrap_or(""), (&c.agent, t1), &every)?),
        None => None,
    };
    let pass = on.as_ref().is_some_and(|o| o.pass().iter().all(|p| *p)) && per_day.values().all(|d| d.2);
    Ok(C2 { matched, extra, why, inputs, rate, readings, per_day, on, pass })
}

/// C2 on record: the run beside the record, judged.
fn on_record(text: &str, events: &str, log: &str, (agent, t1): (&str, i64), rec: &[onrecord::Move]) -> Result<onrecord::OnRecord, String> {
    let b = beside::beside(text, events, t1)?;
    let log = onrecord::shell_log(log);
    let wanted: Vec<(i64, u64, u8)> = live::decisions(events, agent, (i64::MIN, i64::MAX)).iter().map(|d| (d.0, d.1, d.2)).collect();
    let gates = live::gates(events, agent);
    // the shell decided the same: it logged the decision, or its main thread held that move
    let decided = |c: &beside::Carry| {
        let near = |t: i64| (t - c.0).abs() <= onrecord::EXEC_S;
        let target = format!("sid={} ", c.1);
        let to = format!("→ P{} ", c.2);
        let gate = format!("to=P{} ", c.2);
        wanted.iter().any(|w| w.1 == c.1 && w.2 == c.2 && near(w.0)) || log.iter().any(|l| near(l.0) && l.1.contains(&target) && l.1.contains(&to)) || onrecord::standing(&gates, c).iter().any(|g| g.2.starts_with(&gate))
    };
    Ok(onrecord::judge(b, rec, decided, (&log, &gates)))
}
