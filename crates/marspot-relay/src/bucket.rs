//! A token bucket: one per route, shared by both directions of every
//! session on it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Bucket {
    rate: f64,
    burst: f64,
    state: Mutex<(f64, Instant)>,
}

impl Bucket {
    pub fn new(rate: f64, burst: f64) -> Bucket {
        Bucket { rate, burst, state: Mutex::new((burst, Instant::now())) }
    }

    /// Take `n` bytes; how long the caller must wait before moving
    /// them.  A message larger than the burst is let through on credit
    /// and paid back by the wait.
    pub fn take(&self, n: usize, now: Instant) -> Duration {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let refill = now.saturating_duration_since(s.1).as_secs_f64() * self.rate;
        s.0 = (s.0 + refill).min(self.burst) - n as f64;
        s.1 = now;
        if s.0 >= 0.0 { Duration::ZERO } else { Duration::from_secs_f64(-s.0 / self.rate) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_burst_is_free_and_the_rest_waits_at_the_rate() {
        let b = Bucket::new(1000.0, 500.0);
        let t = Instant::now();
        assert_eq!(b.take(500, t), Duration::ZERO);
        let w = b.take(250, t);
        assert!((w.as_secs_f64() - 0.25).abs() < 1e-6, "{w:?}");
        // a second later the debt is paid and 750 more came in, capped
        assert_eq!(b.take(500, t + Duration::from_secs(1)), Duration::ZERO);
    }

    #[test]
    fn a_message_past_the_burst_goes_on_credit() {
        let b = Bucket::new(1000.0, 100.0);
        let w = b.take(2100, Instant::now());
        assert!((w.as_secs_f64() - 2.0).abs() < 1e-3, "{w:?}");
    }
}
