//! Which session each Claude pane ran, found from the tokens alone.
//!
//! A `used` line is, per model, the sum of the replies the shell read
//! from the pane's session since the pane's line before.  A session
//! whose replies in that span sum to the same five token counts is the
//! pane's.  The hours strictly inside a run of such matches are then
//! compared whole: the log's points for the pane against the records'
//! points for the session, so a reply the log missed, or one it counted
//! twice, shows as a difference.

use std::collections::BTreeMap;

use marspot_agent::types::{ModelId, Tokens};

use crate::reconcile::{Compared, Hours, compare, hour_of};

/// A pane's `used` lines: when, model, tokens.
pub type PaneUsed = BTreeMap<String, Vec<(i64, String, Tokens)>>;

/// Replies per session, sorted by time.
pub type Replies = BTreeMap<String, Vec<(i64, ModelId, Tokens)>>;

fn add(a: &mut Tokens, b: &Tokens) {
    a.input += b.input;
    a.cache_5m += b.cache_5m;
    a.cache_1h += b.cache_1h;
    a.cache_read += b.cache_read;
    a.output += b.output;
}

/// The replies of one session on `model` in (lo, hi], summed.
fn sum(replies: &[(i64, ModelId, Tokens)], model: &str, lo: i64, hi: i64) -> Tokens {
    let start = replies.partition_point(|r| r.0 <= lo);
    let mut t = Tokens::default();
    for r in replies[start..].iter().take_while(|r| r.0 <= hi).filter(|r| r.1.as_str() == model) {
        add(&mut t, &r.2);
    }
    t
}

fn total(t: &Tokens) -> u64 {
    t.input + t.cache_5m + t.cache_1h + t.cache_read + t.output
}

/// How the pane lines compare with the sessions' replies.
#[derive(Debug, Default, PartialEq)]
pub struct Lines {
    /// Lines with a line of the same pane before them.
    pub lines: usize,
    pub matched: usize,
    /// Lines no session matches, set against the session the pane's
    /// last matched line had: fewer tokens than its replies in the span,
    /// or more; and how many of the first kind the next span makes up.
    pub fewer: usize,
    pub more: usize,
    pub fewer_made_up: usize,
}

/// Per pane, the times of its lines a session matched, and the session.
pub fn matches(used: &PaneUsed, replies: &Replies) -> (BTreeMap<String, Vec<(i64, String)>>, Lines) {
    let mut n = Lines::default();
    let mut out: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    for (sid, rows) in used {
        let mut prev: Option<i64> = None;
        let mut last_at = i64::MIN;
        for (at, model, t) in rows {
            if *at != last_at {
                prev = (last_at != i64::MIN).then_some(last_at);
                last_at = *at;
            }
            let Some(lo) = prev.filter(|_| *t != Tokens::default()) else { continue };
            n.lines += 1;
            if let Some((s, _)) = replies.iter().find(|(_, r)| sum(r, model, lo, *at) == *t) {
                n.matched += 1;
                out.entry(sid.clone()).or_default().push((*at, s.clone()));
                continue;
            }
            let Some(r) = out.get(sid).and_then(|m| m.last()).and_then(|(_, s)| replies.get(s)) else { continue };
            let (got, want) = (total(t), total(&sum(r, model, lo, *at)));
            if got < want {
                n.fewer += 1;
                let next = rows.iter().find(|x| x.0 > *at && x.1 == *model);
                if next.is_some_and(|x| got + total(&x.2) == want + total(&sum(r, model, *at, x.0))) {
                    n.fewer_made_up += 1;
                }
            } else {
                n.more += 1;
            }
        }
    }
    (out, n)
}

/// The hours strictly inside each run of matches of one session on one
/// pane, compared: the pane's points in the log against the session's
/// in the records.
pub fn compare_runs(found: &BTreeMap<String, Vec<(i64, String)>>, log: &BTreeMap<(String, i64), f64>, records: &BTreeMap<(String, i64), f64>) -> Compared {
    let mut all = Compared::default();
    for (sid, m) in found {
        let mut i = 0;
        while i < m.len() {
            let j = m[i..].iter().position(|x| x.1 != m[i].1).map_or(m.len(), |k| i + k);
            let (first, last, session) = (hour_of(m[i].0) + 3600, hour_of(m[j - 1].0) - 3600, &m[i].1);
            if first <= last {
                let a: Hours = (first..=last).step_by(3600).filter_map(|h| Some((h, *log.get(&(sid.clone(), h))?))).collect();
                let b: Hours = (first..=last).step_by(3600).filter_map(|h| Some((h, *records.get(&(session.clone(), h))?))).collect();
                let c = compare(&a, &b, (first, last));
                all.hours += c.hours;
                all.within += c.within;
                all.a_total += c.a_total;
                all.b_total += c.b_total;
                all.rows.extend(c.rows);
            }
            i = j;
        }
    }
    all
}
