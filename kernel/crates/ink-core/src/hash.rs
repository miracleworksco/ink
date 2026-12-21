//! Fast hashes for small keys. Some of their tables are walked, so the values
//! these give are part of what the kernel answers: the test below pins them.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// FxHash as rustc first had it (rustc-hash 1: rotate, xor, multiply, a word at
/// a time), for keys of small integers, ids and names. `MIXED` ends with
/// murmur3's finaliser, for grid cells: a table slots by the low bits, which
/// are otherwise a cell's (a size's multiples).
#[derive(Clone, Copy, Default)]
pub struct Fx<const MIXED: bool>(u64);

pub type FxHash = BuildHasherDefault<Fx<false>>;
pub type MixHash = BuildHasherDefault<Fx<true>>;
pub type FxMap<K, V> = HashMap<K, V, FxHash>;

impl<const MIXED: bool> Fx<MIXED> {
    #[inline]
    fn mix(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl<const MIXED: bool> Hasher for Fx<MIXED> {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            self.mix(u64::from_ne_bytes(bytes[..8].try_into().unwrap()));
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            self.mix(u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as u64);
            bytes = &bytes[4..];
        }
        if bytes.len() >= 2 {
            self.mix(u16::from_ne_bytes(bytes[..2].try_into().unwrap()) as u64);
            bytes = &bytes[2..];
        }
        if let Some(&b) = bytes.first() {
            self.mix(b as u64);
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.mix(i as u64);
    }
    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.mix(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.mix(i as u64);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.mix(i);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        if !MIXED {
            return self.0;
        }
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^ h >> 33
    }
}

#[cfg(test)]
mod tests {
    use super::{FxHash, MixHash};
    use std::hash::BuildHasher;

    /// The values the crates' own copies gave, before they were this one.
    #[test]
    #[cfg(target_endian = "little")]
    fn hashes_are_those_of_the_copies_this_replaced() {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let fx = |words: &[u64]| words.iter().fold(0u64, |h, &w| (h.rotate_left(5) ^ w).wrapping_mul(K));
        let murmur = |mut h: u64| {
            h ^= h >> 33;
            h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
            h ^= h >> 33;
            h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
            h ^ h >> 33
        };
        // A slice says its length, then its words; a 4-byte tail is one word.
        assert_eq!(MixHash::default().hash_one([-3i64, 7, 1 << 40]), murmur(fx(&[3, -3i64 as u64, 7, 1 << 40])));
        assert_eq!(MixHash::default().hash_one((-2i32, [5i64, -1, 0])), murmur(fx(&[-2i32 as u32 as u64, 3, 5, u64::MAX, 0])));
        assert_eq!(MixHash::default().hash_one([1u32, 2, 3]), murmur(fx(&[3, 1 | 2 << 32, 3])));
        assert_eq!(FxHash::default().hash_one((9usize, 2u8, 5u64, u64::MAX)), fx(&[9, 2, 5, u64::MAX]));
        assert_eq!(FxHash::default().hash_one(7u128 << 64 | 11), fx(&[11, 7]));
        // A name: eight bytes, four, two, one, then the 0xff that ends a str.
        let word = |b: &[u8]| b.iter().rev().fold(0u64, |w, &b| w << 8 | b as u64);
        assert_eq!(FxHash::default().hash_one("fifteen letters"), fx(&[word(b"fifteen "), word(b"lett"), word(b"er"), b's' as u64, 0xff]));
    }
}
