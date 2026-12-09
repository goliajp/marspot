//! The days of a span the record is not whole on: the shell's event log
//! kept some kind out of a day past that kind's share, and left a
//! `dropped` row counting what it kept out.  The row is stamped at the
//! kind's first drop of the day and the count covers the rest of that
//! day, so a span is short of those rows where it overlaps the time
//! from the stamp to the day's end.
//!
//! A day of the span with no file, or no row, of the event log is not
//! by that alone short of anything: the shell writes a reading only
//! when it changes, a leave plan only when it changes, and creates a
//! day's file with its first line, so a day the app was open and
//! nothing happened has no file.  `Absent` names those days: read from
//! a trace, where other sources show whether anything happened that
//! day, a day with activity and no row is short of the record and one
//! without is quiet; read from the event log alone the two cannot be
//! told apart.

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
pub fn gaps(rows: &[(i64, &str, &str)], agent: &str, span: (i64, i64)) -> Vec<Gap> {
    let reached: Vec<i64> = days(span).collect();
    let mut out: Vec<Gap> = rows
        .iter()
        .filter(|r| r.1 == "dropped" && get(r.2, "agent") == Some(agent))
        .filter(|r| r.0 <= span.1 && reached.contains(&(r.0.div_euclid(DAY_S) * DAY_S)))
        .filter_map(|r| Some(Gap { day: r.0.div_euclid(DAY_S) * DAY_S, kind: get(r.2, "kind")?.to_string(), lines: get(r.2, "lines")?.parse().ok()? }))
        .collect();
    out.sort_by(|a, b| (a.day, &a.kind).cmp(&(b.day, &b.kind)));
    out
}

/// The days of a span with no record of the event log.
#[derive(Clone, Debug, PartialEq)]
pub enum Absent {
    /// Read from the event log alone: the days without a file (`listed`:
    /// the day files were listed) or without a row; the file was
    /// deleted, or nothing was written that day.
    Unknown { days: Vec<i64>, listed: bool },
    /// Read from a trace: `missing`, days other sources show activity on
    /// but without a row of the event log; `quiet`, days with neither.
    Rows { missing: Vec<i64>, quiet: Vec<i64> },
}

/// The start of each day [t0, t1] reaches; an end at a midnight after
/// the start reaches only the day before it.
pub fn days((t0, t1): (i64, i64)) -> impl Iterator<Item = i64> {
    let last = if t1 > t0 && t1.rem_euclid(DAY_S) == 0 { t1 - 1 } else { t1 };
    (t0.div_euclid(DAY_S)..=last.div_euclid(DAY_S)).map(|d| d * DAY_S)
}

/// The days of [t0, t1] whose start is not among `present`.
pub fn absent(present: &[i64], span: (i64, i64)) -> Vec<i64> {
    days(span).filter(|d| !present.contains(d)).collect()
}

const NO_FILE: &str = " (no_file: no day file, deleted or nothing was written that day; the directory cannot tell which)";
const NO_LINE: &str = " (no_rows: no line of that day, deleted or nothing was written that day; the rows cannot tell which)";
const FROM_ROWS: &str = " (read from rows alone: no_rows, a day with use, a refusal or a rise of the usage feed but no row of the event log; quiet, a day with none of these, when nothing need be written)";

/// One line saying whether `agent`'s days of the span are whole: which
/// kinds each day is short of and by how many rows, and which days have
/// no file (`no_file`) or no row of the event log (`no_rows`), or are
/// `quiet`.  Only dropped rows and `Absent::Rows` days with activity
/// make the span INCOMPLETE.
pub fn note(agent: &str, gaps: &[Gap], absent: &Absent) -> String {
    let (short, unsure, word, unsure_word, caveat): (&[i64], &[i64], _, _, _) = match absent {
        Absent::Unknown { days, listed: true } => (&[], days, "no_file", "no_file", NO_FILE),
        Absent::Unknown { days, listed: false } => (&[], days, "no_rows", "no_rows", NO_LINE),
        Absent::Rows { missing, quiet } => (missing, quiet, "no_rows", "quiet", FROM_ROWS),
    };
    let mut words: Vec<(i64, String)> = gaps.iter().map(|g| (g.day, format!("day={} {}:{}", g.day, g.kind, g.lines))).collect();
    words.extend(short.iter().map(|d| (*d, format!("day={d} {word}"))));
    words.extend(unsure.iter().map(|d| (*d, format!("day={d} {unsure_word}"))));
    words.sort_by_key(|w| w.0);
    let named = words.into_iter().map(|w| w.1).collect::<Vec<_>>().join(" ");
    let caveat = if short.is_empty() && unsure.is_empty() { "" } else { caveat };
    if !gaps.is_empty() || !short.is_empty() {
        return format!("days({agent}) INCOMPLETE: {named}{caveat}");
    }
    if unsure.is_empty() {
        let has = if word == "no_file" { "its file" } else { "rows of the event log" };
        return format!("days({agent}) complete: no rows dropped, every day of the span has {has}");
    }
    format!("days({agent}) complete: no rows dropped; {named}{caveat}")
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
        let none = Absent::Unknown { days: vec![], listed: true };
        assert_eq!(note("windowed", &g, &none), format!("days(windowed) INCOMPLETE: day={D} gate:24 day={D} plan:2"));
        assert_eq!(gaps(&rows, "windowed", (D + 85_000, D + 2 * DAY_S)).len(), 2, "the rest of the day after the stamp");
        assert!(gaps(&rows, "windowed", (D, D + 70_000)).is_empty(), "before the first drop");
        assert!(gaps(&rows, "windowed", (D + DAY_S, D + 2 * DAY_S)).is_empty(), "the next day");
        assert_eq!(note("windowed", &[], &none), "days(windowed) complete: no rows dropped, every day of the span has its file");
    }

    /// A span ending at a midnight does not reach the day that starts
    /// then, nor a drop stamped at that midnight.
    #[test]
    fn sched_gaps_a_span_ending_at_midnight_ends_with_the_day_before() {
        assert_eq!(days((D, D + DAY_S)).collect::<Vec<_>>(), [D]);
        assert_eq!(days((D + 3_600, D + 2 * DAY_S)).collect::<Vec<_>>(), [D, D + DAY_S]);
        assert_eq!(days((D, D)).collect::<Vec<_>>(), [D], "a span of one instant at midnight");
        assert_eq!(days((D, D + DAY_S + 1)).collect::<Vec<_>>(), [D, D + DAY_S]);
        assert_eq!(absent(&[D], (D, D + DAY_S)), Vec::<i64>::new());
        let rows = [(D + DAY_S, "dropped", "agent=claude sid=0 kind=gate lines=0000000001 bytes=000000000100")];
        assert!(gaps(&rows, "claude", (D, D + DAY_S)).is_empty());
    }

    /// Read from the event log alone, a day without a file is named but
    /// does not make the span INCOMPLETE; read from a trace, a day with
    /// activity and no row does, a quiet day does not.
    #[test]
    fn sched_gaps_a_day_without_a_record_is_short_only_when_something_happened() {
        let span = (D + 3_600, D + 2 * DAY_S + 60);
        assert_eq!(absent(&[D, D + 2 * DAY_S], span), [D + DAY_S]);
        let g = [Gap { day: D + 2 * DAY_S, kind: "gate".into(), lines: 3 }];
        let file = Absent::Unknown { days: vec![D + DAY_S], listed: true };
        assert_eq!(note("claude", &g, &file), format!("days(claude) INCOMPLETE: day={} no_file day={} gate:3{NO_FILE}", D + DAY_S, D + 2 * DAY_S));
        assert_eq!(note("claude", &[], &file), format!("days(claude) complete: no rows dropped; day={} no_file{NO_FILE}", D + DAY_S));
        let line = Absent::Unknown { days: vec![D + DAY_S], listed: false };
        assert!(note("claude", &[], &line).starts_with(&format!("days(claude) complete: no rows dropped; day={} no_rows (no_rows: no line", D + DAY_S)));
        let rows = Absent::Rows { missing: vec![D + 2 * DAY_S], quiet: vec![D + DAY_S] };
        assert_eq!(note("claude", &[], &rows), format!("days(claude) INCOMPLETE: day={} quiet day={} no_rows{FROM_ROWS}", D + DAY_S, D + 2 * DAY_S));
        let quiet = Absent::Rows { missing: vec![], quiet: vec![D + DAY_S] };
        assert_eq!(note("claude", &[], &quiet), format!("days(claude) complete: no rows dropped; day={} quiet{FROM_ROWS}", D + DAY_S));
        let whole = Absent::Rows { missing: vec![], quiet: vec![] };
        assert_eq!(note("codex", &[], &whole), "days(codex) complete: no rows dropped, every day of the span has rows of the event log");
        assert_eq!(absent(&[], (D + 10, D + 20)), [D], "a span inside one day reaches that day");
    }
}
