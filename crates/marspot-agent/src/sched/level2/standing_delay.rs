//! A fixed lateness of each switch's window, for the replay: the shell
//! opens a window at the first scan after it, a few seconds late, and a
//! few seconds can move a switch to the next cut of the grid.

/// Every window of one switch opens up to `span_s` seconds late, the
/// same at every pass, by `seed`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delay {
    pub seed: u64,
    pub span_s: i64,
}

impl Delay {
    /// The lateness of the switch of pane `sid` from `from` to `to`,
    /// seconds, in `0..=span_s`.
    pub fn of(&self, sid: u64, from: u8, to: u8) -> i64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in [sid, u64::from(from), u64::from(to), self.seed] {
            h = (h ^ b).wrapping_mul(0x100_0000_01b3);
            h ^= h >> 29;
        }
        (h % (self.span_s as u64 + 1)) as i64
    }

    /// `of`, for a window opening `t_open` hours from now with its
    /// deadline at `t_dead`: none for a window open now, never past the
    /// deadline.
    pub fn late(&self, sid: u64, from: u8, to: u8, t_open: f64, t_dead: f64) -> i64 {
        if t_open <= 0.0 {
            return 0;
        }
        let room = ((t_dead - t_open) * 3600.0).floor().max(0.0) as i64;
        self.of(sid, from, to).min(room)
    }
}

#[cfg(test)]
mod tests {
    use super::Delay;

    #[test]
    fn sched_level2_a_switch_is_late_by_the_same_seconds_within_the_span() {
        let d = Delay { seed: 3, span_s: 10 };
        let mut seen = std::collections::BTreeSet::new();
        for sid in 0..200u64 {
            for (from, to) in [(1u8, 2u8), (2, 1), (5, 8)] {
                let o = d.of(sid, from, to);
                assert!((0..=10).contains(&o), "{o}");
                assert_eq!(o, d.of(sid, from, to));
                seen.insert(o);
            }
        }
        assert_eq!(seen.len(), 11, "every second of the span is drawn: {seen:?}");
        assert_ne!((0..50).map(|s| d.of(s, 1, 2)).collect::<Vec<_>>(), (0..50).map(|s| Delay { seed: 4, ..d }.of(s, 1, 2)).collect::<Vec<_>>());
    }

    #[test]
    fn sched_level2_a_late_window_is_not_one_open_now_and_not_past_its_deadline() {
        let d = Delay { seed: 1, span_s: 10 };
        let sid = (0..).find(|s| d.of(*s, 1, 2) >= 5).expect("a switch five seconds late");
        let o = d.of(sid, 1, 2);
        assert_eq!(d.late(sid, 1, 2, 0.0, 1.0), 0);
        assert_eq!(d.late(sid, 1, 2, -0.5, 1.0), 0);
        assert_eq!(d.late(sid, 1, 2, 1.0, 2.0), o);
        // 3.515625 seconds of room, exact in binary
        assert_eq!(d.late(sid, 1, 2, 1.0, 1.0 + 1.0 / 1024.0), 3);
        assert_eq!(d.late(sid, 1, 2, 1.0, 0.5), 0);
    }
}
