//! When a limit claude shows on screen resets: "resets Dec 14 at 6am
//! (Asia/Tokyo)" in its limit line, or "continue automatically at Dec 14
//! at 6am" in its limit panel.  Claude words the time on this machine's
//! clock, so it is read as local time; a line naming another zone is not
//! judged at all.

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// How far ahead an hour-only reset can be: the five-hour window, and an
/// hour for the rounding of the time claude words.
pub(super) const HOUR_ONLY_AHEAD: i64 = 6 * 3_600;
/// How far ahead a dated reset can be: the weekly window, and an hour.
const DATED_AHEAD: i64 = 7 * 86_400 + 3_600;

/// Where the reset begins in a limit line or the panel's wait option.
fn after_resets(line: &str) -> Option<&str> {
    let start = ["resets ", "automatically at "].iter().find_map(|k| line.find(k).map(|i| i + k.len()))?;
    Some(&line[start..])
}

/// The reset a limit line or the panel's wait option names: what follows
/// "resets " or "automatically at ", without the zone in brackets.
pub(super) fn reset_text(line: &str) -> Option<&str> {
    let rest = after_resets(line)?;
    Some(rest[..rest.find(" (").unwrap_or(rest.len())].trim())
}

/// The zone in brackets after the reset: `Asia/Tokyo`.
pub(super) fn reset_zone(line: &str) -> Option<&str> {
    let rest = after_resets(line)?;
    let open = rest.find(" (")? + 2;
    let close = rest[open..].find(')')? + open;
    Some(rest[open..close].trim()).filter(|z| !z.is_empty())
}

/// This machine's zone name: `TZ`, else where `/etc/localtime` points
/// under `zoneinfo/`.
pub(in crate::plugins) fn local_zone() -> Option<String> {
    if let Some(tz) = std::env::var("TZ").ok().map(|t| t.trim_start_matches(':').to_string()).filter(|t| !t.is_empty()) {
        return Some(tz);
    }
    let link = std::fs::read_link("/etc/localtime").ok()?;
    let link = link.to_str()?;
    Some(link[link.find("zoneinfo/")? + "zoneinfo/".len()..].to_string())
}

/// When a reset is, against the time it is read at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reset {
    /// Passed, or further ahead than its window can reach: a panel left
    /// up from an older limit.
    Past,
    /// Still ahead, at this instant.
    At(i64),
}

/// When `text` ("Dec 14 at 6am", "Dec 14, 6am", "6:30pm") resets, read
/// at `now`.  The time the panel was drawn is not known after a restart,
/// so the reset is judged by how far ahead it is: an hour-only reset is
/// the five-hour window's, at its next occurrence when that is within
/// [`HOUR_ONLY_AHEAD`], else the one already past; a day without a year
/// is taken in the year nearest `now`, and is past when not after `now`
/// or more than a week ahead.
pub(super) fn reset_at(text: &str, now: i64) -> Option<Reset> {
    let (day, time) = match words(text).as_slice() {
        [t] => (None, *t),
        [m, d, at, t] if at.eq_ignore_ascii_case("at") => (Some((month(m)?, d.parse::<i32>().ok()?)), *t),
        [m, d, t] => (Some((month(m)?, d.parse::<i32>().ok()?)), *t),
        _ => return None,
    };
    let (hour, minute) = clock(time)?;
    let (year, mon, mday) = local_date(now);
    let at = |y: i32, m: i32, d: i32| local(y, m, d, hour, minute);
    let (t, reach) = match day {
        Some((m, d)) => ((-1..=1).map(|dy| at(year + dy, m, d)).min_by_key(|t| (t - now).abs())?, DATED_AHEAD),
        None => ((0..=2).map(|dd| at(year, mon, mday + dd)).find(|t| *t > now)?, HOUR_ONLY_AHEAD),
    };
    Some(if t <= now || t - now > reach { Reset::Past } else { Reset::At(t) })
}

/// When `text` resets, read at `now` for a panel first seen at `seen`:
/// an hour-only reset is the occurrence [`reset_at`] finds at `seen`,
/// past once `now` reaches it, so a panel left up for a day is not taken
/// for the next day's limit; a dated reset names its own day and is
/// read at `now` alone.
pub(super) fn reset_seen(text: &str, seen: i64, now: i64) -> Option<Reset> {
    if words(text).len() != 1 {
        return reset_at(text, now);
    }
    Some(match reset_at(text, seen.min(now))? {
        Reset::At(t) if t > now => Reset::At(t),
        _ => Reset::Past,
    })
}

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect()
}

/// The month a word names, from 0 for January.
fn month(word: &str) -> Option<i32> {
    let w = word.to_ascii_lowercase();
    MONTHS.iter().position(|m| w.starts_with(m)).map(|i| i as i32)
}

/// `6am`, `6:30pm`, `12am` or `18:00` as hour and minute.
fn clock(word: &str) -> Option<(i32, i32)> {
    let w = word.to_ascii_lowercase();
    let (digits, half) = match (w.strip_suffix("am"), w.strip_suffix("pm")) {
        (Some(d), _) => (d, Some(0)),
        (_, Some(d)) => (d, Some(12)),
        _ => (w.as_str(), None),
    };
    let (h, m) = digits.split_once(':').unwrap_or((digits, "0"));
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    let hour = match half {
        Some(add) if (1..=12).contains(&h) => h % 12 + add,
        Some(_) => return None,
        None if (0..24).contains(&h) => h,
        None => return None,
    };
    (0..60).contains(&m).then_some((hour, m))
}

/// The local calendar date of `t`: year, month from 0, day.
fn local_date(t: i64) -> (i32, i32, i32) {
    let t = t as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    (tm.tm_year + 1900, tm.tm_mon, tm.tm_mday)
}

/// A local wall-clock time as unix seconds; an overflowed day rolls into
/// the next month.
pub(super) fn local(year: i32, mon: i32, mday: i32, hour: i32, minute: i32) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min) = (year - 1900, mon, mday, hour, minute);
    // the zone decides daylight time for that instant
    tm.tm_isdst = -1;
    unsafe { libc::mktime(&mut tm) as i64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_reset_the_reset_is_read_from_the_line_or_the_wait_option() {
        assert_eq!(reset_text("You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)"), Some("Dec 14 at 6am"));
        assert_eq!(reset_text("Wait here, then continue automatically at Dec 14 at 6am"), Some("Dec 14 at 6am"));
        assert_eq!(reset_text("You've hit your session limit · resets 3:45pm"), Some("3:45pm"));
        assert_eq!(reset_text("Stop and wait for limit to reset"), None);
    }

    #[test]
    fn limit_reset_the_zone_is_read_from_its_brackets() {
        assert_eq!(reset_zone("You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)"), Some("Asia/Tokyo"));
        assert_eq!(reset_zone("You've hit your session limit · resets 3:45pm"), None);
        assert_eq!(reset_zone("Wait here, then continue automatically at Dec 14 at 6am"), None);
    }

    #[test]
    fn limit_reset_clock_words_are_hours_and_minutes() {
        let cases = [("6am", Some((6, 0))), ("6:30pm", Some((18, 30))), ("12am", Some((0, 0))), ("12pm", Some((12, 0))), ("18:05", Some((18, 5)))];
        for (w, want) in cases {
            assert_eq!(clock(w), want, "{w}");
        }
        for w in ["13pm", "0am", "6:60am", "noon", "25:00"] {
            assert_eq!(clock(w), None, "{w}");
        }
    }

    /// A day without a year is the one nearest the look: a reset read in
    /// early January that names mid December is the December past.
    #[test]
    fn limit_reset_a_day_is_taken_in_the_year_nearest_the_look() {
        let dec14 = local(2026, 11, 14, 6, 0);
        assert_eq!(reset_at("Dec 14 at 6am", dec14 - 3 * 86_400), Some(Reset::At(dec14)));
        assert_eq!(reset_at("Dec 14, 6am", dec14 - 3 * 86_400), Some(Reset::At(dec14)));
        assert_eq!(reset_at("Dec 14 at 6am", local(2027, 0, 3, 0, 0)), Some(Reset::Past));
        assert_eq!(reset_at("Dec 14 at 6am", dec14), Some(Reset::Past), "at the reset it has passed");
        assert_eq!(reset_at("soon", dec14), None);
        assert_eq!(reset_at("Foo 14 at 6am", dec14), None);
    }

    /// A weekly reset cannot be more than a week ahead: one that is
    /// belongs to an older limit or was misread.
    #[test]
    fn limit_reset_a_day_more_than_a_week_ahead_is_past() {
        let dec14 = local(2026, 11, 14, 6, 0);
        assert_eq!(reset_at("Dec 14 at 6am", dec14 - 6 * 86_400), Some(Reset::At(dec14)));
        assert_eq!(reset_at("Dec 14 at 6am", dec14 - 9 * 86_400), Some(Reset::Past));
    }

    /// An hour-only reset is the five-hour window's: ahead only within
    /// six hours of the look; further ahead, the time named was the one
    /// before, which has passed (a panel left up up to 18 hours).
    #[test]
    fn limit_reset_an_hour_is_ahead_only_within_the_five_hour_window() {
        let at = local(2026, 11, 9, 23, 0);
        assert_eq!(reset_at("1am", at), Some(Reset::At(local(2026, 11, 10, 1, 0))));
        assert_eq!(reset_at("11:30pm", at), Some(Reset::At(local(2026, 11, 9, 23, 30))));
        assert_eq!(reset_at("9pm", at), Some(Reset::Past), "two hours ago");
        assert_eq!(reset_at("11pm", at), Some(Reset::Past), "at the reset it has passed");
        let noon = local(2026, 11, 9, 12, 0);
        assert_eq!(reset_at("3pm", noon), Some(Reset::At(local(2026, 11, 9, 15, 0))));
        let three = local(2026, 11, 9, 15, 0);
        assert_eq!(reset_at("3pm", three + 13 * 3_600), Some(Reset::Past), "13 h past");
        assert_eq!(reset_at("3pm", three + 17 * 3_600), Some(Reset::Past), "17 h past");
        // 18 to 24 hours past, the next 3pm is within a five-hour window
        // of the look: it cannot be told from a fresh limit, and counts
        assert_eq!(reset_at("3pm", three + 20 * 3_600), Some(Reset::At(three + 86_400)), "20 h past");
        assert_eq!(reset_at("6am", noon), Some(Reset::Past), "the next 6am is 18 h ahead");
    }
}
