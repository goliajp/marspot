//! A run's accounts set against the readings (C1), and its moves
//! against the recorded moves (C2).
//!
//! C1, per account and segment (one break to the next): the share of
//! the week used from its first reading to its last, recorded against
//! simulated, and the same for the Fable window.  Each passes within
//! `max(3 points, 10% of the recorded use)`; over every segment the
//! signed mean error (simulated less recorded, over recorded) is within
//! 5%; an account the record has refusing a pane runs out in the run
//! within 15 minutes of it.  C2: each move today's rule made in the
//! record (not a refused pane's, not a person's) is matched by a move
//! of the run of the same pane to the same account within one reading
//! interval.

use super::readings::{Reading, Segment};
use crate::sched::sim::acct::KAPPA;
use crate::sched::sim::engine::{Record, Sample};

pub const ABS_PTS: f64 = 3.0;
pub const REL: f64 = 0.10;
pub const MEAN: f64 = 0.05;
pub const OUT_S: i64 = 15 * 60;
pub const MATCH: f64 = 0.90;

/// One segment's use, points: recorded and simulated, week and Fable.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub acct: u8,
    pub from: i64,
    pub to: i64,
    pub rec: [f64; 2],
    pub sim: [f64; 2],
    pub pass: [bool; 2],
}

pub fn within(rec: f64, sim: f64) -> bool {
    (sim - rec).abs() <= ABS_PTS.max(REL * rec.abs())
}

/// The sample of account `id` at moment `t` (simulated seconds).
fn at(rec: &Record, t: i64, id: u8) -> Option<Sample> {
    let i = rec.probes.partition_point(|p| p.0 < t);
    rec.probes.get(i).filter(|p| p.0 == t)?.1.iter().find(|s| s.id == id).copied()
}

/// C1's rows: each segment with two readings or more.
pub fn rows(segs: &[Segment], rec: &Record, origin: i64) -> Vec<Row> {
    segs.iter()
        .filter(|s| s.n >= 2)
        .filter_map(|s| {
            let (a, b) = (at(rec, (s.first.at - origin).max(0), s.acct)?, at(rec, (s.last.at - origin).max(0), s.acct)?);
            let rec_use = [100.0 * (s.last.week - s.first.week), 100.0 * (s.last.fable - s.first.fable)];
            let sim_use = [100.0 * (b.served[0] - a.served[0]), 100.0 * (b.served[1] - a.served[1]) / KAPPA];
            let pass = [within(rec_use[0], sim_use[0]), within(rec_use[1], sim_use[1])];
            Some(Row { acct: s.acct, from: s.first.at, to: s.last.at, rec: rec_use, sim: sim_use, pass })
        })
        .collect()
}

/// The signed mean error of `rows`, week and Fable: simulated less
/// recorded, over recorded; `None` where nothing was recorded.
pub fn mean_error(rows: &[Row]) -> [Option<f64>; 2] {
    [0, 1].map(|c| {
        let rec: f64 = rows.iter().map(|r| r.rec[c]).sum();
        let sim: f64 = rows.iter().map(|r| r.sim[c]).sum();
        (rec > 0.0).then(|| (sim - rec) / rec)
    })
}

/// Each recorded refusal (unix second, account) with how far the run
/// was from having that account out (its week or its window): 0 when
/// it was out then, else the nearest moment it ran out, seconds off
/// (`None`: never in the run).
pub fn outs(refusals: &[(i64, u8)], rec: &Record, origin: i64) -> Vec<(i64, u8, Option<i64>)> {
    refusals
        .iter()
        .map(|&(t, id)| {
            let mine: Vec<_> = rec.outs.iter().filter(|o| o.0 == id).collect();
            let out_then = [false, true].iter().any(|w| mine.iter().filter(|o| o.2 == *w && o.1 + origin <= t).last().is_some_and(|o| o.3));
            let near = mine.iter().filter(|o| o.3).map(|o| o.1 + origin - t).min_by_key(|d| d.abs());
            (t, id, if out_then { Some(0) } else { near })
        })
        .collect()
}

/// A recorded move or a run's: when (unix), pane, to.
pub type Move = (i64, u64, u8);

/// The recorded moves each matched by a move of the run, and the run's
/// moves no recorded one matched.
pub fn matched(rec: &[Move], sim: &[Move], slack_s: i64) -> (Vec<(Move, Option<Move>)>, Vec<Move>) {
    let mut used = vec![false; sim.len()];
    let mut out = Vec::new();
    for r in rec {
        let hit = sim.iter().enumerate().filter(|(i, s)| !used[*i] && s.1 == r.1 && s.2 == r.2 && (s.0 - r.0).abs() <= slack_s).min_by_key(|(_, s)| (s.0 - r.0).abs()).map(|(i, s)| (i, *s));
        if let Some((i, _)) = hit {
            used[i] = true;
        }
        out.push((*r, hit.map(|x| x.1)));
    }
    let extra = sim.iter().zip(&used).filter(|(_, u)| !**u).map(|(s, _)| *s).collect();
    (out, extra)
}

/// The accounts as recorded and as run at unix second `t`: account,
/// recorded (week, Fable) used, simulated.
pub fn inputs_at(t: i64, readings: &[Reading], rec: &Record, origin: i64) -> Vec<(u8, Option<(f64, f64)>, Option<(f64, f64)>)> {
    let i = rec.probes.partition_point(|p| p.0 + origin <= t);
    let sim = i.checked_sub(1).and_then(|i| rec.probes.get(i));
    let mut ids: Vec<u8> = readings.iter().map(|r| r.acct).collect();
    marspot_sort::all(&mut ids);
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let r = readings.iter().filter(|r| r.acct == id && r.at <= t).last().map(|r| (r.week, r.fable));
            let s = sim.and_then(|p| p.1.iter().find(|s| s.id == id)).map(|s| (1.0 - s.w, 1.0 - s.v / KAPPA));
            (id, r, s)
        })
        .collect()
}
