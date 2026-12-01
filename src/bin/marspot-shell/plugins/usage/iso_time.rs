//! Unix seconds written the way the feed's reader parses them.

/// Unix seconds as `2026-11-10T05:55:14+00:00`, the form the feed's
/// reader parses.
pub(in crate::plugins) fn iso_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // civil-from-days, Howard Hinnant's algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
}

/// An RFC 3339 time as unix seconds, its offset applied.
pub(super) fn unix_of(stamp: &str) -> Option<i64> {
    let utc = marspot::cc_usage::parse_iso_utc(stamp.to_string())?;
    let zone = stamp.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let hm = |s: &str| Some(s.get(..2)?.parse::<i64>().ok()? * 3_600 + s.get(3..5)?.parse::<i64>().ok()? * 60);
    match zone.as_bytes().first() {
        Some(b'+') => Some(utc - hm(&zone[1..])?),
        Some(b'-') => Some(utc + hm(&zone[1..])?),
        _ => Some(utc),
    }
}
