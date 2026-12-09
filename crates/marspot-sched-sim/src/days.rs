//! The line every replay prints for the span it replayed: whether the
//! event log's days in it are whole (`gaps::note`).
//!
//! Read from the event log's day files (a directory of `YYYYMMDD.tsv`,
//! or such files named one by one), a day of the span without its file
//! is `no_file`; read from event log files not named by day, a day
//! without a line is `no_rows`.  Either way the file was deleted or
//! nothing was written that day, which one directory cannot tell, so
//! neither makes the span INCOMPLETE; the span ends with the last day
//! file (or line), so days past the record are not named.
//!
//! Read from a trace built by `collect`, a day counts as the event
//! log's when it has a row the log wrote at the time it stamps
//! (`logged`).  A day without one is `no_rows`, and the span
//! INCOMPLETE, when the trace's other sources show that something
//! happened that day (`active`); otherwise it is `quiet`.  Dropped rows
//! are named in both forms.

use std::collections::BTreeMap;
use std::path::Path;

use marspot_agent::sched::sim::calibrate::gaps::{self, Absent};
use marspot_agent::sched::sim::trace;

use crate::words::{DAY, day_start, get};

/// What the text given to `line` is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// A trace: `at kind k=v…`.
    Trace,
    /// The event log's own lines: `at agent sid kind profile class detail`.
    Events,
}

/// The rows of `text` as a trace has them; an event log line's agent
/// becomes its `agent=`.
fn rows(text: &str, form: Form) -> Vec<(i64, String, String)> {
    match form {
        Form::Trace => trace::rows(text).into_iter().map(|(t, k, kv)| (t, k.to_string(), kv.to_string())).collect(),
        Form::Events => text.lines().filter_map(crate::events::parse).map(|e| (e.at, e.kind.to_string(), format!("agent={} {}", e.agent, e.detail))).collect(),
    }
}

fn day(t: i64) -> i64 {
    t.div_euclid(DAY) * DAY
}

/// Whether a trace row is one line of `agent`'s event log, stamped when
/// the shell wrote it (`events::Fold::event`).  `use` (summed into the
/// cells of the replies' times, with helpers' use from the session
/// records), `renew` (stamped at the renewal passed) and `acct` (a
/// second row of a reading) are not.
fn logged(kind: &str, kv: &str, agent: &str) -> bool {
    get(kv, "agent") == Some(agent)
        && match kind {
            "pane" | "turn" | "move" | "boundary" | "attend" | "switch_cost" | "compacted" | "dropped" | "leave" | "expiry" => true,
            "read" => get(kv, "src").is_none(),
            "refused" => get(kv, "src") == Some("log"),
            _ => false,
        }
}

/// The days a trace's other sources show `agent` active on: use, a
/// refusal or a Codex reading from the session records, a rise of an
/// account's usage in the usage feed.
fn active(rows: &[(i64, &str, &str)], agent: &str) -> Vec<i64> {
    let mut feed: BTreeMap<(&str, &str), f64> = BTreeMap::new();
    let mut out = Vec::new();
    for &(t, kind, kv) in rows.iter().filter(|r| get(r.2, "agent") == Some(agent)) {
        let src = get(kv, "src");
        let hit = match (kind, src) {
            ("use", None) | ("refused", Some("records")) | ("read", Some("codex_records")) => true,
            ("read", Some("feed")) => {
                let Some(used) = get(kv, "used").and_then(|v| v.parse::<f64>().ok()) else { continue };
                let was = feed.insert((get(kv, "acct").unwrap_or(""), get(kv, "window").unwrap_or("")), used);
                was.is_some_and(|w| used > w)
            }
            _ => false,
        };
        if hit {
            out.push(day(t));
        }
    }
    out
}

/// The day starts named by the files of `paths`; none when a path is
/// neither a directory nor a day file, or no day file is found.
fn listed(paths: &[&Path]) -> Option<Vec<i64>> {
    let named = |p: &Path| p.file_name()?.to_str()?.strip_suffix(".tsv").filter(|n| n.len() == 8).and_then(day_start);
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            out.extend(std::fs::read_dir(p).ok()?.filter_map(|e| named(&e.ok()?.path())));
        } else {
            out.push(named(p)?);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn days_of(rows: impl Iterator<Item = i64>) -> Vec<i64> {
    let mut d: Vec<i64> = rows.map(day).collect();
    marspot_sort::all(&mut d);
    d.dedup();
    d
}

/// The line for [t0, t1] of `text`, read from `paths`; an open end
/// (`i64::MIN`, `i64::MAX`) is the first or last row.  `agent`: whose
/// event log; by default the one whose use the trace counts in points.
pub fn line(paths: &[&Path], text: &str, form: Form, agent: Option<&str>, (t0, t1): (i64, i64)) -> String {
    let owned = rows(text, form);
    let rows: Vec<(i64, &str, &str)> = owned.iter().map(|(t, k, kv)| (*t, k.as_str(), kv.as_str())).collect();
    let agent = agent.or_else(|| trace::points_agent(&rows)).unwrap_or("claude");
    let t0 = if t0 == i64::MIN { rows.iter().map(|r| r.0).min() } else { Some(t0) };
    let t1 = if t1 == i64::MAX { rows.iter().map(|r| r.0).max() } else { Some(t1) };
    let (Some(t0), Some(mut t1)) = (t0, t1) else { return format!("days({agent}) UNKNOWN: no rows read") };
    // the event log's own days, and whether its files were listed
    let files = (form == Form::Events).then(|| {
        let listed = listed(paths);
        (listed.clone().unwrap_or_else(|| days_of(rows.iter().map(|r| r.0))), listed.is_some())
    });
    if let Some(last) = files.as_ref().and_then(|f| f.0.iter().max()) {
        t1 = t1.min(last + DAY - 1);
    }
    if t1 < t0 {
        return format!("days({agent}) NONE: nothing replayed, the span {t0}..{t1} ends before it starts (no row of the record at or after its start)");
    }
    let absent = match files {
        Some((present, listed)) => Absent::Unknown { days: gaps::absent(&present, (t0, t1)), listed },
        None => {
            let present = days_of(rows.iter().filter(|r| logged(r.1, r.2, agent)).map(|r| r.0));
            let active = active(&rows, agent);
            let (missing, quiet) = gaps::absent(&present, (t0, t1)).into_iter().partition(|d| active.contains(d));
            Absent::Rows { missing, quiet }
        }
    };
    gaps::note(agent, &gaps::gaps(&rows, agent, (t0, t1)), &absent)
}
