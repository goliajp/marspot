//! Hasher for maps and sets keyed by our own integer ids: pane and
//! session ids, process ids, profile and account slots.
//!
//! The default `RandomState` runs SipHash-1-3, and every map type that
//! uses it carries its own inlined copy of it in each lookup, insert and
//! rehash.  These keys are minted by this program or the kernel, or are
//! history line numbers read back from a pane snapshot that a session of
//! the same user wrote (`terminal::snapshot_clusters`); never chosen by a
//! peer, so flooding resistance buys nothing here.  Maps keyed by
//! anything a remote party picks keep `RandomState`.
//!
//! One folded 64x64->128 multiply per word: unlike a plain multiply,
//! the low bits of the result depend on every bit of the key, so ids
//! that share their low bits (multiples of a page size, of 1000) still
//! spread over the table.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

const K: u64 = 0x9e37_79b9_7f4a_7c15;

#[derive(Default, Clone, Copy)]
pub struct IdHasher {
    state: u64,
}

impl Hasher for IdHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.state
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        let full = u128::from(self.state ^ n) * u128::from(K);
        self.state = (full as u64) ^ ((full >> 64) as u64);
    }

    #[inline]
    fn write_u8(&mut self, n: u8) {
        self.write_u64(u64::from(n));
    }
    #[inline]
    fn write_u16(&mut self, n: u16) {
        self.write_u64(u64::from(n));
    }
    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
    #[inline]
    fn write_i32(&mut self, n: i32) {
        self.write_u64(u64::from(n as u32));
    }
    #[inline]
    fn write_i64(&mut self, n: i64) {
        self.write_u64(n as u64);
    }
}

pub type IdBuildHasher = BuildHasherDefault<IdHasher>;
pub type IdMap<K, V> = HashMap<K, V, IdBuildHasher>;
pub type IdSet<K> = HashSet<K, IdBuildHasher>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::BuildHasher;

    #[test]
    fn ids_sharing_low_bits_spread_over_the_low_bits() {
        // a table of 1024 buckets indexes by the low 10 bits; 512 random
        // hashes fill 1024 * (1 - (1023/1024)^512) = 403.1 of them on
        // average, standard deviation 7.5, so 366 is five deviations below
        let b = IdBuildHasher::default();
        let buckets: HashSet<u64> = (1..=512u64).map(|i| b.hash_one(i * 4096) & 1023).collect();
        assert!(buckets.len() >= 366, "{} buckets of 512 keys", buckets.len());
    }

    #[test]
    fn ids_sharing_low_bits_spread_over_the_top_seven_bits() {
        // std's map keeps the top 7 bits of each hash as a control byte to
        // tell keys in a group apart; 128 random hashes take
        // 128 * (1 - (127/128)^128) = 81.1 of the 128 values on average,
        // standard deviation 3.5, so 64 is five deviations below
        let b = IdBuildHasher::default();
        let tags: HashSet<u64> = (1..=128u64).map(|i| b.hash_one(i * 4096) >> 57).collect();
        assert!(tags.len() >= 64, "{} control values of 128 keys", tags.len());
    }

    #[test]
    fn a_map_finds_what_it_holds() {
        let mut m: IdMap<u64, u32> = IdMap::default();
        for i in 0..10_000u64 {
            m.insert(i * 1000, i as u32);
        }
        assert_eq!(m.len(), 10_000);
        assert_eq!(m.get(&7_000), Some(&7));
        assert_eq!(m.get(&7_001), None);
    }

    #[test]
    fn signed_and_composite_keys_hash_apart() {
        let b = IdBuildHasher::default();
        assert_ne!(b.hash_one(-1i32), b.hash_one(1i32));
        assert_ne!(b.hash_one((1u8, 2u64)), b.hash_one((2u8, 1u64)));
    }
}
