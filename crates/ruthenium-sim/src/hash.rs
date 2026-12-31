//! Hash maps and sets for positions of chunks and sections, which computing light looks
//! up for every block it reaches, and the renderer for every section it goes through.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Hashes a few small integers: much quicker than the standard hasher, and good enough
/// for positions near each other.
#[derive(Debug, Default)]
pub struct GridHasher(u64);

impl GridHasher {
    #[inline]
    fn mix(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for GridHasher {
    #[inline]
    fn finish(&self) -> u64 {
        // A map finds the slot by the low bits, which the multiplications leave the
        // weakest.
        self.0 ^ self.0 >> 32
    }

    /// An array of integers comes here, as the bytes of all of them.
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.mix(u64::from_le_bytes(*w));
        }
        if !rest.is_empty() {
            let mut last = [0; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.mix(u64::from_le_bytes(last));
        }
    }

    #[inline]
    fn write_i32(&mut self, v: i32) {
        self.mix(u64::from(v as u32));
    }
}

/// A map from a position, in no order that means anything.
pub type GridMap<K, V> = HashMap<K, V, BuildHasherDefault<GridHasher>>;
/// A set of positions.
pub type GridSet<K> = HashSet<K, BuildHasherDefault<GridHasher>>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash};

    /// How many keys the fullest of as many slots as a map would have holds, and how
    /// many keys share their tag (the top seven bits) with another in their slot.
    fn crowding<K: Hash>(keys: impl Iterator<Item = K>) -> (usize, usize) {
        let build = BuildHasherDefault::<GridHasher>::default();
        let hashes: Vec<u64> = keys.map(|k| build.hash_one(k)).collect();
        let slots = (hashes.len() * 8 / 7).next_power_of_two();
        let mut found = vec![Vec::new(); slots];
        let mut same = 0;
        for h in hashes {
            let slot = &mut found[h as usize & (slots - 1)];
            same += usize::from(slot.contains(&(h >> 57)));
            slot.push(h >> 57);
        }
        (found.iter().map(Vec::len).max().unwrap_or(0), same)
    }

    #[test]
    fn positions_near_each_other_spread_over_a_map() {
        for (x0, z0) in [(0, 0), (-16, -16), (1_874_990, -1_874_990)] {
            let chunks = (0..33).flat_map(|x| (0..33).map(move |z| (x0 + x, z0 + z)));
            let (most, same) = crowding(chunks.clone());
            assert!(most <= 8 && same <= 20, "chunks: {most} {same}");
            let sections = chunks.flat_map(|(x, z)| (-5..21).map(move |y| [x, y, z]));
            let (most, same) = crowding(sections);
            assert!(most <= 12 && same <= 600, "sections: {most} {same}");
        }
    }
}
