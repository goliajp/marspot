//! A pane's row: what goes on the resume line, written to and read
//! from `last_bound.tsv`.

use marspot::pidtree::ProcId;

use super::{Bound, LastSession, ROWS_CAP};
use crate::plugins::pty_op;

fn word_ok(w: &str) -> bool {
    !w.is_empty() && w.len() <= 64 && !w.starts_with('-') && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// The row a bound pane makes; None when a field could not go on a
/// command line, since every field ends up on one.
pub(crate) fn row_of(b: &Bound, shell: ProcId) -> Option<LastSession> {
    let ok = word_ok(&b.session) && !b.session.contains('/') && !b.home.is_empty() && pty_op::shell_safe(&b.home);
    ok.then(|| LastSession {
        sid: b.sid,
        session: b.session.clone(),
        home: b.home.clone(),
        cwd: b.cwd.clone().filter(|d| pty_op::quotable(d)),
        model: b.model.clone().filter(|m| word_ok(m)),
        shell,
    })
}

pub(crate) fn encode(rows: &[LastSession]) -> String {
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    rows.iter()
        .map(|r| format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\n", r.sid, r.session, r.shell.pid, r.shell.start_us, r.home, opt(&r.cwd), opt(&r.model)))
        .collect()
}

pub(crate) fn decode(text: &str) -> Vec<LastSession> {
    let mut rows: Vec<LastSession> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let (7, Ok(sid), Ok(pid), Ok(start_us)) = (f.len(), f[0].parse(), f.get(2).map_or(Ok(0), |p| p.parse()), f.get(3).map_or(Ok(0), |s| s.parse())) else {
            continue;
        };
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        let b = Bound { sid, session: f[1].into(), home: f[4].into(), cwd: some(f[5]), model: some(f[6]) };
        if let Some(row) = row_of(&b, ProcId { pid, start_us }) {
            rows.retain(|r| r.sid != row.sid && r.session != row.session);
            rows.push(row);
        }
    }
    let over = rows.len().saturating_sub(ROWS_CAP);
    rows.drain(..over);
    rows
}

/// Put `new` in place of its pane's row; true when anything changed.
/// Another pane's row for the same session goes: it moved here.
pub(super) fn upsert(rows: &mut Vec<LastSession>, new: LastSession) -> bool {
    let before = rows.len();
    rows.retain(|r| r.sid == new.sid || r.session != new.session);
    let moved = rows.len() != before;
    match rows.iter().position(|r| r.sid == new.sid) {
        Some(i) if rows[i] == new => moved,
        Some(i) => {
            rows[i] = new;
            true
        }
        None => {
            if rows.len() >= ROWS_CAP {
                rows.remove(0);
            }
            rows.push(new);
            true
        }
    }
}
