//! The line every replay prints for the span it replayed: whether the
//! event log's days in it are whole (`gaps::note`).
//!
//! Read from the event log's day files (a directory of `YYYYMMDD.tsv`,
//! or such files named one by one), a day of the span without its file
//! is `no_file`.  Read from a trace built by `collect`, or from event
//! log files not named by day, only the rows are there: the trace keeps
//! the `dropped` rows, so a day short of rows is named as from the
//! files, but a day without its file shows only as a day without a row
//! of the event log (`no_rows`), and the line says that a missing file
//! and an empty one cannot be told apart.  A trace's rows from the
//! usage feed, the resets and the helpers' log are not the event log's
//! and do not count as a day's rows.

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

/// Whether a row came from `agent`'s event log.
fn logged(form: Form, kind: &str, kv: &str, agent: &str) -> bool {
    get(kv, "agent") == Some(agent) && (form == Form::Events || (!matches!(kind, "reset" | "lot" | "helper") && get(kv, "src").is_none_or(|s| s == "log")))
}

/// The day starts named by the files of `paths`, or none when a path is
/// neither a directory nor a day file.
fn listed(paths: &[&Path]) -> Option<Vec<i64>> {
    let day = |p: &Path| p.file_name()?.to_str()?.strip_suffix(".tsv").filter(|n| n.len() == 8).and_then(day_start);
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            out.extend(std::fs::read_dir(p).ok()?.filter_map(|e| day(&e.ok()?.path())));
        } else {
            out.push(day(p)?);
        }
    }
    Some(out)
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
    let (Some(t0), Some(t1)) = (t0, t1) else { return "days UNKNOWN: no rows read".into() };
    let absent = match listed(paths).filter(|_| form == Form::Events) {
        Some(present) => Absent::NoFile(gaps::absent(&present, (t0, t1))),
        None => {
            let mut present: Vec<i64> = rows.iter().filter(|r| logged(form, r.1, r.2, agent)).map(|r| r.0.div_euclid(DAY) * DAY).collect();
            marspot_sort::all(&mut present);
            present.dedup();
            Absent::NoRows(gaps::absent(&present, (t0, t1)))
        }
    };
    gaps::note(&gaps::gaps(&rows, agent, (t0, t1)), &absent)
}
