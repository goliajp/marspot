//! A Claude helper's use, from its session's own records.
//!
//! A helper runs in a pane of its own whose sid is the helper's id, so
//! its use belongs on the trace like a pane's.  The shell's `used` lines
//! of a helper pane miss replies (a pane in a busy project loses its
//! transcript from the shell's view), so a helper's use is taken whole
//! from the records and priced as the collector prices every reply.  A
//! helper's life is split at each `account_changed` line (the scheduler
//! moved it), and each reply goes on the account of the part of its life
//! it falls in.  A helper's session is the one its pane's `bound` line
//! names; an older line names none, and then the helper's session is the
//! one no pane claims whose replies all fall inside the helper's life and
//! whose first comes soon after its start.  `conversation_changed` names
//! the parent's conversation, not the helper's, so it does not say which
//! session is the helper's.

use std::collections::BTreeSet;

use crate::events::{CELL, Cells};
use crate::panes::Replies;

/// A session's first reply comes this soon after its helper started.
const FIRST_WITHIN: i64 = 600;

/// Replies this long after a helper stopped are still its own: the
/// stop is written after the pane's last turn ended.
const AFTER_STOP: i64 = 120;

/// One Claude helper from `helpers/events.log`.
#[derive(Clone, Debug, PartialEq)]
pub struct Helper {
    pub id: String,
    /// The account from each moment on: the one it was started on first,
    /// then one per account change, in time order.
    pub accts: Vec<(i64, String)>,
    pub start: i64,
    pub stop: Option<i64>,
}

impl Helper {
    /// The account it was on at `t`; a reply before its start is the
    /// first account's.
    pub fn acct_at(&self, t: i64) -> &str {
        self.accts.iter().rfind(|(from, _)| *from <= t).unwrap_or(&self.accts[0]).1.as_str()
    }
}

/// The Claude helpers started at or after `from` in one events log.
pub fn helpers(text: &str, from: i64, out: &mut Vec<Helper>) {
    for f in text.lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
        let (Some(t), Some(id), Some(ev)) = (f.first().and_then(|s| s.parse::<i64>().ok()).map(|ms| ms / 1000), f.get(2), f.get(3)) else { continue };
        let kv = |k: &str| f.iter().find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).unwrap_or("");
        if *ev == "started" {
            if t >= from && kv("agent") == "claude" {
                out.push(Helper { id: id.to_string(), accts: vec![(t, kv("account").to_string())], start: t, stop: None });
            }
            continue;
        }
        let Some(h) = out.iter_mut().rfind(|h| h.id == *id && h.stop.is_none()) else { continue };
        match *ev {
            "account_changed" => h.accts.push((t, kv("account").to_string())),
            "stopped" => h.stop = Some(t),
            _ => {}
        }
    }
}

/// What was found: each helper's sessions, and what no one claims.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// (index of the helper, session), by the bound line or by time.
    pub sessions: Vec<(usize, String)>,
    pub by_bound: usize,
    pub by_time: usize,
    /// Sessions with replies that no pane and no helper claims, and
    /// their points: local use whose account this machine does not say.
    pub unclaimed: (usize, f64),
    /// Helpers' points as the log had them, and as the records have them.
    pub log_pts: f64,
    pub records_pts: f64,
}

/// Each helper's sessions.  `bound` is every (sid, session) a pane line
/// named; `points` prices one session's replies.
pub fn find(helpers: &[Helper], bound: &BTreeSet<(String, String)>, replies: &Replies, points: impl Fn(&str) -> f64) -> Found {
    let mut f = Found::default();
    let claimed: BTreeSet<&str> = bound.iter().map(|(_, s)| s.as_str()).collect();
    for (i, h) in helpers.iter().enumerate() {
        for (_, s) in bound.iter().filter(|(sid, _)| *sid == h.id) {
            f.sessions.push((i, s.clone()));
            f.by_bound += 1;
        }
    }
    for (session, rs) in replies {
        if claimed.contains(session.as_str()) || rs.is_empty() {
            continue;
        }
        let (a, b) = (rs[0].0, rs[rs.len() - 1].0);
        let fits = |(_, h): &(usize, &Helper)| !bound.iter().any(|(sid, _)| *sid == h.id) && a >= h.start && a - h.start <= FIRST_WITHIN && h.stop.is_none_or(|s| b <= s + AFTER_STOP);
        match helpers.iter().enumerate().filter(fits).min_by_key(|(_, h)| a - h.start) {
            Some((i, _)) => {
                f.sessions.push((i, session.clone()));
                f.by_time += 1;
            }
            None => {
                f.unclaimed.0 += 1;
                f.unclaimed.1 += points(session);
            }
        }
    }
    f
}

/// Replaces the log's Claude cells of every helper with cells of its
/// sessions' replies, priced by `price` (points, and whether Fable), each
/// on the account the helper was on when the reply came.
pub fn replace(cells: &mut Cells, found: &mut Found, helpers: &[Helper], replies: &Replies, price: impl Fn(&str, &marspot_agent::types::Tokens) -> (f64, bool)) {
    let ids: BTreeSet<&str> = found.sessions.iter().map(|(i, _)| helpers[*i].id.as_str()).collect();
    cells.retain(|(agent, sid, ..), v| {
        let theirs = agent == "claude" && ids.contains(sid.as_str());
        found.log_pts += if theirs { v[0] } else { 0.0 };
        !theirs
    });
    for (i, session) in &found.sessions {
        let h = &helpers[*i];
        for (at, model, t) in replies.get(session).into_iter().flatten() {
            let (pts, fable) = price(model.as_str(), t);
            let acct = h.acct_at(*at).to_string();
            let class = if fable { "fable" } else { "other" };
            found.records_pts += pts;
            cells.entry(("claude".into(), h.id.clone(), acct, class.into(), at - at.rem_euclid(CELL))).or_default()[0] += pts;
        }
    }
}

fn price(model: &str, t: &marspot_agent::types::Tokens) -> (f64, bool) {
    (marspot_agent::prices::weeks(model, t) * 100.0, marspot_agent::prices::restricted(model))
}

/// The helpers of `state`'s events logs, oldest file first, found and
/// put into `cells` in place of their log lines.
pub fn apply(state: &std::path::Path, from: i64, bound: &BTreeSet<(String, String)>, replies: &Replies, cells: &mut Cells) -> Found {
    let log = state.join("helpers/events.log");
    let mut hs = Vec::new();
    for n in (1..=7).rev() {
        helpers(&std::fs::read_to_string(log.with_extension(format!("log.{n}"))).unwrap_or_default(), from, &mut hs);
    }
    helpers(&std::fs::read_to_string(&log).unwrap_or_default(), from, &mut hs);
    let points = |s: &str| replies.get(s).into_iter().flatten().map(|(_, m, t)| price(m.as_str(), t).0).sum();
    let mut found = find(&hs, bound, replies, points);
    replace(cells, &mut found, &hs, replies, price);
    found
}

#[cfg(test)]
#[path = "helper_use_tests.rs"]
mod tests;
