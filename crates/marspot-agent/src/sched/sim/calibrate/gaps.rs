//! The days of a span the record is not whole on: the shell's event log
//! kept some kind out of a day past that kind's share, and left a
//! `dropped` row counting what it kept out.  The row is stamped at the
//! kind's first drop of the day and the count covers the rest of that
//! day, so a span is short of those rows where it overlaps the time
//! from the stamp to the day's end.
//!
//! A day of the span with no file at all (deleted, or the app was not
//! running) is short of everything: `Absent` names those days, as day
//! files missing when the reader listed the files, or as days without a
//! row of the event log when it had only rows, where a missing file and
//! an empty one look alike.

use crate::sched::sim::trace::get;

const DAY_S: i64 = 86_400;

/// Rows of one kind a day's log kept out.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    /// Unix second the day starts.
    pub day: i64,
    pub kind: String,
    pub lines: u64,
}

/// The gaps of `agent`'s record that fall in [t0, t1].
pub fn gaps(rows: &[(i64, &str, &str)], agent: &str, (t0, t1): (i64, i64)) -> Vec<Gap> {
    let mut out: Vec<Gap> = rows
        .iter()
        .filter(|r| r.1 == "dropped" && get(r.2, "agent") == Some(agent))
        .filter(|r| r.0 <= t1 && r.0.div_euclid(DAY_S) * DAY_S + DAY_S > t0)
        .filter_map(|r| Some(Gap { day: r.0.div_euclid(DAY_S) * DAY_S, kind: get(r.2, "kind")?.to_string(), lines: get(r.2, "lines")?.parse().ok()? }))
        .collect();
    out.sort_by(|a, b| (a.day, &a.kind).cmp(&(b.day, &b.kind)));
    out
}

/// The days of a span with no record of the event log.
#[derive(Clone, Debug, PartialEq)]
pub enum Absent {
    /// Day files were listed: the days of the span with none.
    NoFile(Vec<i64>),
    /// Only rows were read: the days of the span without a row of the
    /// event log, whose file was missing or empty.
    NoRows(Vec<i64>),
}

/// The start of each day [t0, t1] reaches.
pub fn days((t0, t1): (i64, i64)) -> impl Iterator<Item = i64> {
    (t0.div_euclid(DAY_S)..=t1.div_euclid(DAY_S)).map(|d| d * DAY_S)
}

/// The days of [t0, t1] whose start is not among `present`.
pub fn absent(present: &[i64], span: (i64, i64)) -> Vec<i64> {
    days(span).filter(|d| !present.contains(d)).collect()
}

/// One line saying whether the span's days are whole, and where not,
/// which kinds each day is short of and by how many rows, and which
/// days have no file (`no_file`) or, read from rows alone, no row of
/// the event log (`no_rows`).
pub fn note(gaps: &[Gap], absent: &Absent) -> String {
    let (none, word, caveat) = match absent {
        Absent::NoFile(d) => (d, "no_file", ""),
        Absent::NoRows(d) => (d, "no_rows", " (read from rows alone: a day without rows had its file missing or empty, which rows cannot tell apart)"),
    };
    if gaps.is_empty() && none.is_empty() {
        let whole = if word == "no_file" { "no day file missing" } else { "every day has rows of the event log" };
        return format!("days complete: no rows dropped, {whole}{caveat}");
    }
    let mut words: Vec<(i64, String)> = gaps.iter().map(|g| (g.day, format!("day={} {}:{}", g.day, g.kind, g.lines))).collect();
    words.extend(none.iter().map(|d| (*d, format!("day={d} {word}"))));
    words.sort_by_key(|w| w.0);
    let words: Vec<String> = words.into_iter().map(|w| w.1).collect();
    format!("days INCOMPLETE: {}{caveat}", words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: i64 = 1_796_169_600;

    /// A drop late on one day reaches a span ending then or after, and
    /// not one ending before it or starting the next day.
    #[test]
    fn sched_gaps_name_the_days_a_span_is_short_of() {
        let rows = [
            (D + 80_000, "dropped", "agent=windowed sid=0 kind=gate lines=0000000024 bytes=000000002124"),
            (D + 80_100, "dropped", "agent=windowed sid=0 kind=plan lines=0000000002 bytes=000000000325"),
            (D + 80_100, "dropped", "agent=other sid=0 kind=used lines=0000000002 bytes=000000000325"),
            (D + 90_000, "turn", "agent=windowed sid=4"),
        ];
        let g = gaps(&rows, "windowed", (D, D + DAY_S));
        assert_eq!(g, [Gap { day: D, kind: "gate".into(), lines: 24 }, Gap { day: D, kind: "plan".into(), lines: 2 }]);
        assert_eq!(note(&g, &Absent::NoFile(vec![])), format!("days INCOMPLETE: day={D} gate:24 day={D} plan:2"));
        assert_eq!(gaps(&rows, "windowed", (D + 85_000, D + 2 * DAY_S)).len(), 2, "the rest of the day after the stamp");
        assert!(gaps(&rows, "windowed", (D, D + 70_000)).is_empty(), "before the first drop");
        assert!(gaps(&rows, "windowed", (D + DAY_S, D + 2 * DAY_S)).is_empty(), "the next day");
        assert_eq!(note(&[], &Absent::NoFile(vec![])), "days complete: no rows dropped, no day file missing");
    }

    /// A day of the span with no file is named apart from a day with
    /// dropped rows, in day order; read from rows alone, the line says
    /// what rows cannot tell.
    #[test]
    fn sched_gaps_name_a_day_without_a_file_apart_from_dropped_rows() {
        let span = (D + 3_600, D + 2 * DAY_S + 60);
        assert_eq!(days(span).collect::<Vec<_>>(), [D, D + DAY_S, D + 2 * DAY_S]);
        let missing = absent(&[D, D + 2 * DAY_S], span);
        assert_eq!(missing, [D + DAY_S]);
        let g = [Gap { day: D + 2 * DAY_S, kind: "gate".into(), lines: 3 }];
        assert_eq!(note(&g, &Absent::NoFile(missing.clone())), format!("days INCOMPLETE: day={} no_file day={} gate:3", D + DAY_S, D + 2 * DAY_S));
        assert_eq!(note(&[], &Absent::NoFile(missing.clone())), format!("days INCOMPLETE: day={} no_file", D + DAY_S));
        let rows = note(&[], &Absent::NoRows(missing));
        assert!(rows.starts_with(&format!("days INCOMPLETE: day={} no_rows (read from rows alone", D + DAY_S)), "{rows}");
        assert!(note(&[], &Absent::NoRows(vec![])).starts_with("days complete: no rows dropped, every day has rows of the event log (read from rows alone"));
        assert_eq!(absent(&[], (D + 10, D + 20)), [D], "a span inside one day reaches that day");
    }
}
