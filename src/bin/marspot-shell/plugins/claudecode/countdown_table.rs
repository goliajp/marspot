//! The retry table as the shell keeps it on disk, beside the picks.

use marspot_agent::switch::rules::Row;

use super::{Counts, Retry, RETRY_CAP};

impl Counts {
    /// The retry table, one row per line:
    /// `sid row from to n cancelled_at due|- pid`.
    pub(in crate::plugins) fn encode(&self) -> String {
        let mut rows: Vec<_> = self.retry.iter().collect();
        rows.sort_by_key(|((sid, row), _)| (*sid, row.id()));
        let mut out = String::new();
        for ((sid, row), r) in rows {
            let due = r.due.map_or("-".to_string(), |d| d.to_string());
            out.push_str(&format!("{sid}\t{}\t{}\t{}\t{}\t{}\t{due}\t{}\n", row.id(), r.from, r.to, r.n, r.cancelled_at, r.pid));
        }
        out
    }

    /// What [`Self::encode`] wrote; a line that does not read is skipped.
    pub(in crate::plugins) fn decode(text: &str) -> Self {
        let mut c = Counts::default();
        for line in text.lines().take(RETRY_CAP) {
            let f: Vec<&str> = line.split('\t').collect();
            let Some(row) = f.get(1).and_then(|id| Row::ALL.into_iter().find(|r| r.id() == *id)) else { continue };
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok());
            let (Some(sid), Some(from), Some(to), Some(n), Some(at), Some(pid)) = (f[0].parse::<u64>().ok(), num(2), num(3), num(4), num(5), num(7)) else { continue };
            let due = f.get(6).and_then(|v| v.parse::<i64>().ok());
            let r = Retry { from: from as u8, to: to as u8, n: n as u8, cancelled_at: at, due, pid: pid as i32, judged: false, last_asked: at };
            c.retry.insert((sid, row), r);
        }
        c
    }
}
