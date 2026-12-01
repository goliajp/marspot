//! Whether the week a pick was made against has renewed.
//!
//! The first reading measured after the pick, with its end still ahead,
//! is the week the person placed the pane against; a reading carried
//! over from before the pick, or one whose end already passed, says
//! nothing about it.  The week has renewed once that end has passed, or
//! once the feed gives an end later than it by more than `MOVED_S`.
//! A drop in the share used is not taken as a renewal: a Fable reset
//! takes part of the week back without renewing it, and a reading can
//! come in lower by noise.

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
pub(super) fn read(week: Option<Week>, r: Reading, picked_at: i64, now: i64) -> (bool, Week) {
    let fresh = r.at >= picked_at && r.ends.is_some_and(|e| e > now);
    let mut w = week.unwrap_or(Week { ends: 0, peak: None });
    let over = w.ends > 0 && now >= w.ends;
    let moved = w.ends > 0 && r.at >= picked_at && r.ends.is_some_and(|e| e > w.ends + MOVED_S);
    if w.ends == 0 && fresh {
        w.ends = r.ends.unwrap_or(0);
    }
    if r.at < picked_at {
        return (over, w);
    }
    if let Some(u) = r.used
        && w.peak.is_none_or(|(peak, _)| u > peak)
    {
        w.peak = Some((u, r.at));
    }
    (over || moved, w)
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
    fn a_week_renews_when_it_ends_or_moves_on_and_not_when_it_reads_less_used() {
        let picked = 100;
        // carried over from before the pick: says nothing
        let (renewed, w) = read(None, at(50, END, 0.4), picked, 110);
        assert!(!renewed);
        assert_eq!(w.ends, 0);
        // an old week whose end is already behind: not the week placed against
        let (renewed, w) = read(Some(w), at(120, 90, 0.9), picked, 130);
        assert!(!renewed);
        assert_eq!(w.ends, 0);
        let (renewed, w) = read(Some(w), at(140, END, 0.4), picked, 150);
        assert!(!renewed);
        // the same week read again, its end a few seconds off
        let (renewed, w) = read(Some(w), at(200, END + 30, 0.5), picked, 210);
        assert!(!renewed);
        assert!(read(Some(w), at(300, END + 30, 0.5), picked, END).0, "its end passed");
        assert!(read(Some(w), at(300, END + 7 * 86_400, 0.0), picked, 310).0, "a later end");
        assert!(!read(Some(w), at(300, END, 0.1), picked, 310).0, "less used is a Fable reset or noise");
        assert!(!read(Some(w), at(90, END + 7 * 86_400, 0.0), picked, 310).0, "a later end measured before the pick");
        let back = decode(&mut encode(Some(w)).split('\t'));
        assert_eq!(back, Some(w));
        assert_eq!(decode(&mut encode(None).split('\t')), None);
    }
}
