//! Random streams keyed by (world, seed, stream name): two policies run
//! on the same seed draw the same world, and a stream added later does
//! not shift what the others draw.

/// SplitMix64.
#[derive(Clone, Debug)]
pub struct Stream(u64);

fn fnv(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Stream {
    pub fn new(world: &str, seed: u64, name: &str) -> Stream {
        let mut h = fnv(world.as_bytes(), 0xcbf2_9ce4_8422_2325);
        h = fnv(&seed.to_le_bytes(), h);
        Stream(fnv(name.as_bytes(), h))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `0..n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.unit() * n as f64) as usize % n.max(1)
    }

    /// Exponential with mean `mean`, through `detmath` so every machine
    /// draws the same bits.
    pub fn exp(&mut self, mean: f64) -> f64 {
        -mean * crate::detmath::ln(1.0 - self.unit())
    }
}
