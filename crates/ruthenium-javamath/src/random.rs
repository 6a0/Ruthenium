//! `java.util.Random`'s generator, which vanilla's `LegacyRandomSource` is: a 48-bit
//! linear congruential generator.

const MULTIPLIER: i64 = 0x5_DEEC_E66D;
const INCREMENT: i64 = 0xB;
const MASK: i64 = (1 << 48) - 1;

/// `java.util.Random`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JavaRandom(i64);

impl JavaRandom {
    pub fn new(seed: i64) -> JavaRandom {
        JavaRandom((seed ^ MULTIPLIER) & MASK)
    }

    /// `setSeed`.
    pub fn set_seed(&mut self, seed: i64) {
        *self = JavaRandom::new(seed);
    }

    /// `next(bits)`.
    pub fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(MULTIPLIER).wrapping_add(INCREMENT)) & MASK;
        (self.0 >> (48 - bits)) as i32
    }

    /// `nextFloat` as `LegacyRandomSource` has it.
    pub fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * 5.960_464_5E-8
    }

    /// `nextInt(bound)`, for a bound above 0.
    pub fn next_int(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }
}

/// `nextDouble` as vanilla's `BitRandomSource` draws it.
impl JavaRandom {
    /// `nextDouble`: 26 bits over 27, in [0, 1).
    pub fn next_double(&mut self) -> f64 {
        let upper = i64::from(self.next(26));
        let lower = i64::from(self.next(27));
        ((upper << 27) + lower) as f64 * 1.110_223_024_625_156_5e-16
    }
}

/// `RandomSupport.generateUniqueSeed`: a number stepped on by a large odd one each
/// time, mixed with the clock (what `RandomSource.create()` is seeded with: the seed
/// does not matter, only that two randoms made one after the other differ).
pub fn unique_seed() -> i64 {
    use std::sync::atomic::{AtomicI64, Ordering};
    static UNIQUIFIER: AtomicI64 = AtomicI64::new(8_682_522_807_148_012);
    let step = |x: i64| x.wrapping_mul(1_181_783_497_276_652_981);
    let next = UNIQUIFIER
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |x| Some(step(x)))
        .map_or(0, step);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64);
    next ^ nanos
}

/// Vanilla's `LegacyRandomSource`: `java.util.Random`'s generator with vanilla's own
/// draws on top (`BitRandomSource`) and its bell curve (`MarsagliaPolarGaussian`, which
/// keeps the second value of each pair for the next call).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegacyRandom {
    bits: JavaRandom,
    next_gaussian: Option<f64>,
}

impl LegacyRandom {
    pub fn new(seed: i64) -> LegacyRandom {
        LegacyRandom {
            bits: JavaRandom::new(seed),
            next_gaussian: None,
        }
    }

    /// `setSeed`: the kept half of a bell-curve pair goes too.
    pub fn set_seed(&mut self, seed: i64) {
        *self = LegacyRandom::new(seed);
    }

    pub fn next(&mut self, bits: u32) -> i32 {
        self.bits.next(bits)
    }

    pub fn next_int(&mut self, bound: i32) -> i32 {
        self.bits.next_int(bound)
    }

    pub fn next_float(&mut self) -> f32 {
        self.bits.next_float()
    }

    pub fn next_double(&mut self) -> f64 {
        self.bits.next_double()
    }

    /// `nextGaussian`: a point in the unit disc, off its centre, turned into two
    /// independent values of a bell curve; this call's and the next's. The logarithm is
    /// the `libm` crate's, the same on every platform. Vanilla takes `Math.log`, which
    /// HotSpot computes by a routine of its own for each kind of processor (on x86-64
    /// its last bit is not even `StrictMath`'s for one input in fourteen), so a value
    /// here can be an ulp off a JVM's, as two JVMs' can be off each other's.
    pub fn next_gaussian(&mut self) -> f64 {
        if let Some(kept) = self.next_gaussian.take() {
            return kept;
        }
        loop {
            let x = 2.0 * self.next_double() - 1.0;
            let y = 2.0 * self.next_double() - 1.0;
            let radius_squared = x * x + y * y;
            if radius_squared < 1.0 && radius_squared != 0.0 {
                let multiplier = (-2.0 * libm::log(radius_squared) / radius_squared).sqrt();
                self.next_gaussian = Some(y * multiplier);
                return x * multiplier;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_what_java_draws() {
        // new Random(42): nextInt(2) x 4, nextInt(3) x 4, nextInt(10) x 4.
        let mut r = JavaRandom::new(42);
        let two: Vec<i32> = (0..4).map(|_| r.next_int(2)).collect();
        let three: Vec<i32> = (0..4).map(|_| r.next_int(3)).collect();
        let ten: Vec<i32> = (0..4).map(|_| r.next_int(10)).collect();
        assert_eq!(
            (two, three, ten),
            (JAVA.0.to_vec(), JAVA.1.to_vec(), JAVA.2.to_vec())
        );
        r.set_seed(42);
        assert_eq!(r, JavaRandom::new(42));
    }

    #[test]
    fn floats_doubles_and_bell_curves_are_the_jvms() {
        // RandomSource.create(42L): nextFloat x 3, nextDouble x 2, nextGaussian x 3.
        let mut r = LegacyRandom::new(42);
        let floats: Vec<u32> = (0..3).map(|_| r.next_float().to_bits()).collect();
        let doubles: Vec<u64> = (0..2).map(|_| r.next_double().to_bits()).collect();
        let bells: Vec<u64> = (0..3).map(|_| r.next_gaussian().to_bits()).collect();
        assert_eq!(floats, LEGACY.0);
        assert_eq!(doubles, LEGACY.1);
        assert_eq!(bells, LEGACY.2);
        // The kept half of a pair goes with a new seed.
        let mut a = LegacyRandom::new(7);
        a.next_gaussian();
        a.set_seed(7);
        assert_eq!(a, LegacyRandom::new(7));
    }

    /// Printed by the JVM (`ParticleGolden random`, a private tool), as raw bits.
    const LEGACY: ([u32; 3], [u64; 2], [u64; 3]) = (
        [0x3f3a419d, 0x3d5fe8a0, 0x3f2ee7bb],
        [0x3fa88b8027841e70, 0x3fee25776a3774ec],
        [0x3fd11618765ec424, 0xbfe0cf112d5e46a3, 0xbfec72c6e2101ffd],
    );

    /// Printed by the JVM.
    const JAVA: ([i32; 4], [i32; 4], [i32; 4]) = ([1, 0, 1, 0], [0, 1, 2, 2], [9, 3, 2, 2]);
}
