//! When a limit claude shows on screen resets: "resets Dec 14 at 6am
//! (Asia/Tokyo)" in its limit line, or "continue automatically at Dec 14
//! at 6am" in its limit panel.  Claude words the time on this machine's
//! clock, so it is read as local time.

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// The reset a limit line or the panel's wait option names: what follows
/// "resets " or "automatically at ", without the zone in brackets.
pub(super) fn reset_text(line: &str) -> Option<&str> {
    let start = ["resets ", "automatically at "].iter().find_map(|k| line.find(k).map(|i| i + k.len()))?;
    let rest = &line[start..];
    Some(rest[..rest.find(" (").unwrap_or(rest.len())].trim())
}

/// The instant `text` names ("Dec 14 at 6am", "6:30pm"), read at `now`:
/// a day without a year is taken in the year that puts it nearest `now`,
/// a time without a day on the day that does.
pub(super) fn reset_at(text: &str, now: i64) -> Option<i64> {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let (day, time) = match words.as_slice() {
        [t] => (None, *t),
        [m, d, at, t] if at.eq_ignore_ascii_case("at") => (Some((month(m)?, d.parse::<i32>().ok()?)), *t),
        _ => return None,
    };
    let (hour, minute) = clock(time)?;
    let (year, mon, mday) = local_date(now);
    let at = |y: i32, m: i32, d: i32| local(y, m, d, hour, minute);
    let near = |t: &i64| (t - now).abs();
    match day {
        Some((m, d)) => (-1..=1).map(|dy| at(year + dy, m, d)).min_by_key(near),
        None => (-1..=1).map(|dd| at(year, mon, mday + dd)).min_by_key(near),
    }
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
fn local(year: i32, mon: i32, mday: i32, hour: i32, minute: i32) -> i64 {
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
        assert_eq!(reset_at("Dec 14 at 6am", dec14 - 3 * 86_400), Some(dec14));
        assert_eq!(reset_at("Dec 14 at 6am", local(2027, 0, 3, 0, 0)), Some(dec14));
        let at = local(2026, 11, 9, 23, 0);
        assert_eq!(reset_at("1am", at), Some(local(2026, 11, 10, 1, 0)));
        assert_eq!(reset_at("9pm", at), Some(local(2026, 11, 9, 21, 0)));
        assert_eq!(reset_at("soon", at), None);
    }
}
