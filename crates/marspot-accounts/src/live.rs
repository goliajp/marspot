//! Whether the process a lease names is still the one that wrote it.
//!
//! The same rule peerbus applies to a session record: the pid exists and
//! its start time, printed the way `LC_ALL=C TZ=UTC ps -o lstart=` prints
//! it, still equals the string the record carries.  A recycled pid has
//! another start time.

/// Whether a process with this pid exists and is ours to signal.  A
/// process of another user answers `kill(pid, 0)` with `EPERM` and so
/// reads as gone: a lease held by another user's process counts for
/// nothing here and the next sweep removes it.  Every holder runs as
/// the user whose accounts directory it is.
pub fn alive(pid: i32) -> bool {
    pid > 1 && unsafe { marspot_sys::kill(pid, 0) } == 0
}

/// The start-time string of a live pid; `None` when it is gone.
pub fn lstart(pid: i32) -> Option<String> {
    let mut info: marspot_sys::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<marspot_sys::proc_bsdinfo>() as marspot_sys::c_int;
    let n = unsafe { marspot_sys::proc_pidinfo(pid, marspot_sys::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (n == size).then(|| lstart_utc(info.pbi_start_tvsec as i64))
}

/// Whether `pid` is alive and started at `proc_start`.
pub(crate) fn same(pid: i32, proc_start: &str) -> bool {
    alive(pid) && lstart(pid).as_deref() == Some(proc_start)
}

/// `%a %b %e %H:%M:%S %Y` in UTC, as BSD `ps -o lstart` prints it.
fn lstart_utc(secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{} {} {:>2} {:02}:{:02}:{:02} {}", DAYS[days.rem_euclid(7) as usize], MONTHS[(m - 1) as usize], d, rem / 3600, rem % 3600 / 60, rem % 60, y)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
pub(crate) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_string_is_the_one_peerbus_compares() {
        let me = std::process::id() as i32;
        assert_eq!(lstart(me), marspot_peer::proc::lstart(me));
        for secs in [0, 951_782_400, 1_791_072_000, 1_792_578_775] {
            assert_eq!(lstart_utc(secs), marspot_peer::proc::lstart_utc(secs));
        }
    }

    #[test]
    fn a_wrong_start_time_or_a_dead_pid_is_not_the_holder() {
        let me = std::process::id() as i32;
        assert!(same(me, &lstart(me).unwrap()));
        assert!(!same(me, "Thu Jan  1 00:00:00 1970"));
        assert!(!same(0, ""));
        assert!(!same(-5, ""));
    }
}
