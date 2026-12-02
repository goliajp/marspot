//! Which of the studio's stream ids were handed an opener, as grpcx's
//! `e2e` keeps them: the highest id opened and a window of the
//! `WINDOW` ids ending at it, one bit each.  An id above the highest,
//! or in the window and not opened before, may be opened; an id opened
//! before, or below the window, never again.  A second opener for an id
//! would accept that stream's records a second time.

use crate::Error;

/// How many ids, counting the highest, the window remembers.
pub const WINDOW: u32 = 1024;

const WORDS: usize = (WINDOW / 64) as usize;

#[derive(Default)]
pub struct OpenedIds {
    highest: Option<u32>,
    /// bit `k` is set when id `highest - k` was opened
    seen: [u64; WORDS],
}

impl OpenedIds {
    /// Mark `id` opened, or refuse it with `StreamInUse`.
    pub fn claim(&mut self, id: u32) -> Result<(), Error> {
        match self.highest {
            Some(h) if id <= h => {
                let k = h - id;
                if k >= WINDOW || self.is_set(k) {
                    return Err(Error::StreamInUse);
                }
                self.set(k);
            }
            Some(h) => {
                self.shift(id - h);
                self.highest = Some(id);
                self.set(0);
            }
            None => {
                self.highest = Some(id);
                self.set(0);
            }
        }
        Ok(())
    }

    /// Whether `id` lies in the window (opened or not).
    pub fn in_window(&self, id: u32) -> bool {
        self.highest.is_some_and(|h| id <= h && h - id < WINDOW)
    }

    fn is_set(&self, k: u32) -> bool {
        self.seen[(k / 64) as usize] & (1 << (k % 64)) != 0
    }

    fn set(&mut self, k: u32) {
        self.seen[(k / 64) as usize] |= 1 << (k % 64);
    }

    /// Move every bit `n` places up; bits pushed past the window drop.
    fn shift(&mut self, n: u32) {
        if n >= WINDOW {
            self.seen = [0; WORDS];
            return;
        }
        let (words, bits) = ((n / 64) as usize, n % 64);
        for i in (0..WORDS).rev() {
            let mut w = 0;
            if i >= words {
                w = self.seen[i - words] << bits;
                if bits > 0 && i > words {
                    w |= self.seen[i - words - 1] >> (64 - bits);
                }
            }
            self.seen[i] = w;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn model_ok(opened: &BTreeSet<u32>, id: u32) -> bool {
        let Some(&h) = opened.last() else { return true };
        !opened.contains(&id) && (id > h || h - id < WINDOW)
    }

    #[test]
    fn matches_a_set_of_every_opened_id() {
        let (mut ids, mut opened) = (OpenedIds::default(), BTreeSet::new());
        let (mut x, mut high) = (0x9e37_79b9_7f4a_7c15u64, 0u32);
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let r = (x >> 8) as u32;
            let id = match x % 16 {
                0 => high.saturating_add(r % 3000),
                1 => high.saturating_sub(r % 3000),
                _ => high.saturating_sub(1100).saturating_add(r % 1200),
            };
            let want = model_ok(&opened, id);
            assert_eq!(ids.claim(id).is_ok(), want, "id {id} high {high}");
            if want {
                opened.insert(id);
                high = high.max(id);
            }
        }
    }

    #[test]
    fn a_stream_far_ahead_closes_the_ones_left_behind() {
        let mut ids = OpenedIds::default();
        ids.claim(3).unwrap();
        ids.claim(1).unwrap();
        assert_eq!(ids.claim(1), Err(Error::StreamInUse));
        ids.claim(3 + WINDOW).unwrap();
        assert!(!ids.in_window(3) && ids.in_window(4));
        assert_eq!(ids.claim(2), Err(Error::StreamInUse), "below the window, never opened");
        ids.claim(4).unwrap();
    }
}
