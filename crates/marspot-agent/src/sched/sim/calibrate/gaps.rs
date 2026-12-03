//! The days of a span the record is not whole on: the shell's event log
//! kept some kind out of a day past that kind's share, and left a
//! `dropped` row counting what it kept out.  The row is stamped at the
//! kind's first drop of the day and the count covers the rest of that
//! day, so a span is short of those rows where it overlaps the time
//! from the stamp to the day's end.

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

/// One line saying whether the span's days are whole, and where not,
/// which kinds each day is short of and by how many rows.
pub fn note(gaps: &[Gap]) -> String {
    if gaps.is_empty() {
        return "days complete: no rows dropped".into();
    }
    let words: Vec<String> = gaps.iter().map(|g| format!("day={} {}:{}", g.day, g.kind, g.lines)).collect();
    format!("days INCOMPLETE: {}", words.join(" "))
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
        assert_eq!(note(&g), format!("days INCOMPLETE: day={D} gate:24 day={D} plan:2"));
        assert_eq!(gaps(&rows, "windowed", (D + 85_000, D + 2 * DAY_S)).len(), 2, "the rest of the day after the stamp");
        assert!(gaps(&rows, "windowed", (D, D + 70_000)).is_empty(), "before the first drop");
        assert!(gaps(&rows, "windowed", (D + DAY_S, D + 2 * DAY_S)).is_empty(), "the next day");
        assert_eq!(note(&[]), "days complete: no rows dropped");
    }
}
