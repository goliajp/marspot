//! Whether the week a pick was made against has renewed.
//!
//! The first reading after the pick is the week the person placed the
//! pane against.  It has renewed once the end the feed gave for it has
//! passed, once the feed gives an end later than that by more than
//! `MOVED_S` (renewed, or reset early), or once a measurement reads
//! less used than an earlier one: what is used of a week only grows
//! until it renews.

/// An end that moves by less is the same week read again.
const MOVED_S: i64 = 3600;

/// An account's week as the feed gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::plugins::claudecode) struct Reading {
    /// Unix seconds the week ends; None when the feed gives none.
    pub ends: Option<i64>,
    /// Share of the week used; None when not measured.
    pub used: Option<f64>,
    /// Unix seconds it was measured.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Week {
    /// The end first given after the pick, 0 until one is given.
    ends: i64,
    /// The highest share measured since the pick, and when.
    peak: Option<(f64, i64)>,
}

/// `week` read again by `r` at `now`: whether it renewed, and the week
/// as known now.
pub(super) fn read(week: Option<Week>, r: Reading, now: i64) -> (bool, Week) {
    let Some(mut w) = week else {
        return (false, Week { ends: r.ends.unwrap_or(0), peak: r.used.map(|u| (u, r.at)) });
    };
    let over = w.ends > 0 && now >= w.ends;
    let moved = w.ends > 0 && r.ends.is_some_and(|e| e > w.ends + MOVED_S);
    let lower = match (w.peak, r.used) {
        (Some((peak, peak_at)), Some(u)) => r.at > peak_at && u < peak,
        _ => false,
    };
    if w.ends == 0 {
        w.ends = r.ends.unwrap_or(0);
    }
    if let Some(u) = r.used
        && w.peak.is_none_or(|(peak, _)| u > peak)
    {
        w.peak = Some((u, r.at));
    }
    (over || moved || lower, w)
}

/// `ends  peak  peak_at`, `-` for what is not known.
pub(super) fn encode(week: Option<Week>) -> String {
    match week {
        None => "-\t-\t-".into(),
        Some(Week { ends, peak: None }) => format!("{ends}\t-\t-"),
        Some(Week { ends, peak: Some((u, t)) }) => format!("{ends}\t{u}\t{t}"),
    }
}

pub(super) fn decode<'a>(f: &mut impl Iterator<Item = &'a str>) -> Option<Week> {
    let ends = f.next()?.parse().ok()?;
    let peak = match (f.next().and_then(|u| u.parse().ok()), f.next().and_then(|t| t.parse().ok())) {
        (Some(u), Some(t)) => Some((u, t)),
        _ => None,
    };
    Some(Week { ends, peak })
}

#[cfg(test)]
mod tests {
    use super::*;

    const END: i64 = 2_000_000_000;

    fn at(t: i64, ends: i64, used: f64) -> Reading {
        Reading { ends: Some(ends), used: Some(used), at: t }
    }

    #[test]
    fn a_week_renews_when_it_ends_moves_on_or_reads_less_used() {
        let (renewed, w) = read(None, at(100, END, 0.4), 110);
        assert!(!renewed);
        // the same week read again, its end a few seconds off
        let (renewed, w) = read(Some(w), at(200, END + 30, 0.5), 210);
        assert!(!renewed);
        assert!(read(Some(w), at(300, END + 30, 0.5), END).0, "its end passed");
        assert!(read(Some(w), at(300, END + 7 * 86_400, 0.0), 310).0, "a later end");
        assert!(read(Some(w), at(300, END, 0.1), 310).0, "reset early, end kept");
        assert!(!read(Some(w), at(150, END, 0.1), 310).0, "measured before the peak");
        let back = decode(&mut encode(Some(w)).split('\t'));
        assert_eq!(back, Some(w));
        assert_eq!(decode(&mut encode(None).split('\t')), None);
    }
}
