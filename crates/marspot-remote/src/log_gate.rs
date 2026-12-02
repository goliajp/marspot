//! A bound on how many lines one kind of event writes to the log: a
//! peer that fails its handshake in a loop must not fill the disk, and
//! the log is cut back only when the process starts.

use std::time::{Duration, Instant};

pub struct LogGate {
    window: Duration,
    burst: u32,
    since: Option<Instant>,
    written: u32,
    left_out: u32,
}

/// What to do with one line.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// Write it, after saying how many were left out before it.
    Write { left_out: u32 },
    Skip,
}

impl LogGate {
    /// At most `burst` lines per `window`.
    pub const fn new(burst: u32, window: Duration) -> LogGate {
        LogGate { window, burst, since: None, written: 0, left_out: 0 }
    }

    pub fn line(&mut self, now: Instant) -> Line {
        if self.since.is_none_or(|s| now.duration_since(s) >= self.window) {
            self.since = Some(now);
            self.written = 0;
        }
        if self.written >= self.burst {
            self.left_out = self.left_out.saturating_add(1);
            return Line::Skip;
        }
        self.written += 1;
        Line::Write { left_out: std::mem::take(&mut self.left_out) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_written_then_counted_until_the_window_turns() {
        let mut g = LogGate::new(2, Duration::from_secs(60));
        let t = Instant::now();
        assert_eq!(g.line(t), Line::Write { left_out: 0 });
        assert_eq!(g.line(t), Line::Write { left_out: 0 });
        for _ in 0..500 {
            assert_eq!(g.line(t + Duration::from_secs(1)), Line::Skip);
        }
        assert_eq!(g.line(t + Duration::from_secs(61)), Line::Write { left_out: 500 });
        assert_eq!(g.line(t + Duration::from_secs(62)), Line::Write { left_out: 0 });
    }
}
