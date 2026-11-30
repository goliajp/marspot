//! Seeded random streams.  A stream is keyed by the world, the seed
//! and its own name, so adding a draw to one stream never moves the
//! draws of another.

/// splitmix64 over a 64-bit state.
#[derive(Clone, Debug)]
pub struct Stream(u64);

fn fnv(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

impl Stream {
    pub fn new(world: &str, seed: u64, name: &str) -> Stream {
        let mut h = fnv(0xcbf2_9ce4_8422_2325, world.as_bytes());
        h = fnv(h, &[0xff]);
        h = fnv(h, &seed.to_le_bytes());
        h = fnv(h, name.as_bytes());
        Stream(h)
    }

    /// Uniform in [0, 1).
    pub fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.uniform() * n as f64) as usize).min(n.saturating_sub(1))
    }

    /// Whether an event of `rate` per hour happens in `secs` seconds.
    pub fn chance(&mut self, rate: f64, secs: f64) -> bool {
        rate > 0.0 && self.uniform() < 1.0 - crate::detmath::exp(-rate * secs / 3600.0)
    }
}

impl Stream {
    /// Exponential with mean `mean`.
    pub fn exp(&mut self, mean: f64) -> f64 {
        -mean * crate::detmath::ln(1.0 - self.uniform())
    }
}
