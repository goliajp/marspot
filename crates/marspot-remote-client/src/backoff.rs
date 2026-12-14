//! How long a native client waits before it tries to reach the studio
//! again.  The wait doubles from `FIRST_MS` up to `CAP_MS`, and only
//! `ATTEMPTS` waits are given before the client stops and shows the
//! failure; each wait is spread over its upper half so that devices
//! that lost the relay together do not come back together.

/// The wait before the first retry, in milliseconds.
pub const FIRST_MS: u64 = 500;
/// The longest wait, in milliseconds.
pub const CAP_MS: u64 = 30_000;
/// Retries before the client gives up.
pub const ATTEMPTS: u32 = 8;

/// The wait before retry `attempt` (0 for the first retry), with
/// `spread` in `[0, 1)` choosing where in the upper half of the doubled
/// wait it falls; `None` once every retry is used.  A `spread` outside
/// that range (or NaN) counts as 0.
pub fn delay_ms(attempt: u32, spread: f64) -> Option<u64> {
    if attempt >= ATTEMPTS {
        return None;
    }
    let full = FIRST_MS.saturating_mul(1u64 << attempt.min(32)).min(CAP_MS);
    let spread = if (0.0..1.0).contains(&spread) { spread } else { 0.0 };
    let half = full / 2;
    // the product is below `half`, so the conversion back is exact enough
    Some(half + (half as f64 * spread) as u64)
}

/// [`delay_ms`] for native hosts: -1 once the attempts are used up.
#[cfg(all(not(target_arch = "wasm32"), feature = "native-ffi"))]
#[unsafe(no_mangle)]
pub extern "C" fn mr_reconnect_delay_ms(attempt: u32, spread: f64) -> i64 {
    delay_ms(attempt, spread).map_or(-1, |ms| ms as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_from_the_first_to_the_cap() {
        let lows: Vec<u64> = (0..ATTEMPTS).map(|a| delay_ms(a, 0.0).unwrap()).collect();
        assert_eq!(lows, [250, 500, 1_000, 2_000, 4_000, 8_000, 15_000, 15_000]);
    }

    #[test]
    fn the_spread_stays_inside_the_doubled_wait() {
        for attempt in 0..ATTEMPTS {
            let low = delay_ms(attempt, 0.0).unwrap();
            let high = delay_ms(attempt, 0.999_999).unwrap();
            let full = (FIRST_MS << attempt).min(CAP_MS);
            assert!(low * 2 == full && high < full && high >= low, "attempt {attempt}: {low}..{high} of {full}");
        }
    }

    #[test]
    fn retries_end_after_the_last_attempt() {
        assert!(delay_ms(ATTEMPTS - 1, 0.5).is_some());
        assert_eq!(delay_ms(ATTEMPTS, 0.0), None);
        assert_eq!(delay_ms(u32::MAX, 0.0), None);
    }

    #[test]
    fn a_spread_out_of_range_counts_as_none() {
        for bad in [f64::NAN, -0.5, 1.0, f64::INFINITY] {
            assert_eq!(delay_ms(3, bad), delay_ms(3, 0.0));
        }
    }
}
