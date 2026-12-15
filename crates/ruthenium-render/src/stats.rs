//! Frame-time statistics over a sliding window, O(1) per frame and allocation-free after
//! construction.
//!
//! Definitions, as PresentMon and CapFrameX use them: "1% low" = 1000 / P99 frame time (ms),
//! "0.1% low" = 1000 / P99.9 frame time. Times are binned in buckets 1% wide (log scale) from
//! 1 µs to 10 s, so a reported percentile is within 0.5% of the true sample.

/// Bit-bucketed HDR log histogram: 128 linear sub-buckets per power-of-2 octave from
/// `1024 ns` (`2^10`) to `10 s` (`~2^33.22`), so maximum half-bucket error is `<= 0.39%`
/// (tighter than the previous 0.5% `1.01^b` bins) with zero floating-point `ln()` calls.
const MIN_EXP: u32 = 10;
const SUB_BITS: u32 = 7;
const SUB_COUNT: usize = 1 << SUB_BITS;
const MAX_NS: u64 = 10_000_000_000;
/// `1` underflow bucket (`< 1024 ns`), `24 * 128` octave buckets (`2^10 .. 2^34`), plus
/// `1` overflow bucket (`>= 10 s`).
const BUCKETS: usize = 1 + 24 * SUB_COUNT + 1;

#[inline]
fn bucket(ns: u64) -> usize {
    if ns < (1u64 << MIN_EXP) {
        return 0;
    }
    if ns >= MAX_NS {
        return BUCKETS - 1;
    }
    let exp = 63 - ns.leading_zeros();
    let mant = ((ns >> (exp - SUB_BITS)) & ((SUB_COUNT - 1) as u64)) as usize;
    1 + ((exp - MIN_EXP) as usize) * SUB_COUNT + mant
}

/// Representative value of a bucket: its arithmetic midpoint.
fn bucket_ns(b: usize) -> f64 {
    if b == 0 {
        (1u64 << (MIN_EXP - 1)) as f64
    } else if b >= BUCKETS - 1 {
        MAX_NS as f64
    } else {
        let idx = b - 1;
        let exp = MIN_EXP + (idx >> SUB_BITS) as u32;
        let mant = idx & (SUB_COUNT - 1);
        let step = (1u64 << (exp - SUB_BITS)) as f64;
        ((SUB_COUNT + mant) as f64 + 0.5) * step
    }
}

/// The last `capacity` samples of one series (frame interval, CPU time or GPU time), or
/// every sample since the last clear ([`FrameTimes::unbounded`]).
#[derive(Debug)]
pub struct FrameTimes {
    counts: Box<[u32]>,
    ring: Box<[u64]>,
    head: usize,
    len: usize,
    sum_ns: u64,
    max_ns: u64,
}

/// Percentiles of a series at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub samples: usize,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub max_ms: f64,
}

impl Summary {
    /// Average rate, frames per second.
    pub fn fps(&self) -> f64 {
        if self.mean_ms > 0.0 {
            1000.0 / self.mean_ms
        } else {
            0.0
        }
    }

    pub fn low_1_percent_fps(&self) -> f64 {
        if self.p99_ms > 0.0 {
            1000.0 / self.p99_ms
        } else {
            0.0
        }
    }

    pub fn low_01_percent_fps(&self) -> f64 {
        if self.p999_ms > 0.0 {
            1000.0 / self.p999_ms
        } else {
            0.0
        }
    }
}

impl FrameTimes {
    /// Keeps the last `capacity` samples (at least 1).
    pub fn new(capacity: usize) -> FrameTimes {
        FrameTimes {
            counts: vec![0; BUCKETS].into_boxed_slice(),
            ring: vec![0; capacity.max(1)].into_boxed_slice(),
            head: 0,
            len: 0,
            sum_ns: 0,
            max_ns: 0,
        }
    }

    /// Keeps every sample since the last clear, in the histogram alone: a whole run's
    /// percentiles in a few kilobytes, however long it is.
    pub fn unbounded() -> FrameTimes {
        FrameTimes {
            counts: vec![0; BUCKETS].into_boxed_slice(),
            ring: Box::default(),
            head: 0,
            len: 0,
            sum_ns: 0,
            max_ns: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.counts.fill(0);
        self.head = 0;
        self.len = 0;
        self.sum_ns = 0;
        self.max_ns = 0;
    }

    pub fn push(&mut self, ns: u64) {
        if self.ring.is_empty() {
            self.len += 1;
        } else {
            if self.len == self.ring.len() {
                let old = self.ring[self.head];
                self.counts[bucket(old)] -= 1;
                self.sum_ns -= old;
            } else {
                self.len += 1;
            }
            self.ring[self.head] = ns;
            self.head = (self.head + 1) % self.ring.len();
        }
        self.counts[bucket(ns)] += 1;
        self.sum_ns += ns;
        // The maximum is over everything since the last clear, not just the window.
        self.max_ns = self.max_ns.max(ns);
    }

    /// The `p`-quantile (0..=1) in milliseconds: the smallest bucket at or above rank
    /// ceil(p·n), and never more than the largest sample.
    pub fn percentile_ms(&self, p: f64) -> f64 {
        if self.len == 0 {
            return 0.0;
        }
        let rank = ((p.clamp(0.0, 1.0) * self.len as f64).ceil() as usize).max(1);
        let mut seen = 0usize;
        for (b, &c) in self.counts.iter().enumerate() {
            seen += c as usize;
            if seen >= rank {
                return bucket_ns(b).min(self.max_ns as f64) / 1e6;
            }
        }
        bucket_ns(BUCKETS - 1) / 1e6
    }

    pub fn summary(&self) -> Summary {
        if self.len == 0 {
            return Summary::default();
        }
        Summary {
            samples: self.len,
            mean_ms: self.sum_ns as f64 / self.len as f64 / 1e6,
            p50_ms: self.percentile_ms(0.5),
            p99_ms: self.percentile_ms(0.99),
            p999_ms: self.percentile_ms(0.999),
            max_ms: self.max_ns as f64 / 1e6,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= b * 0.006
    }

    #[test]
    fn percentiles_of_a_known_distribution() {
        let mut t = FrameTimes::new(10_000);
        for _ in 0..1000 {
            t.push(1_000_000);
        }
        for _ in 0..10 {
            t.push(10_000_000);
        }
        let s = t.summary();
        assert_eq!(s.samples, 1010);
        // Rank ceil(0.99 * 1010) = 1000 is still a 1 ms frame; ceil(0.999 * 1010) = 1009 is not.
        assert!(close(s.p50_ms, 1.0), "{s:?}");
        assert!(close(s.p99_ms, 1.0), "{s:?}");
        assert!(close(s.p999_ms, 10.0), "{s:?}");
        assert!((s.mean_ms - (1000.0 + 100.0) / 1010.0).abs() < 1e-9);
        assert_eq!(s.max_ms, 10.0);
        assert!(close(s.low_01_percent_fps(), 100.0));
    }

    #[test]
    fn window_slides() {
        let mut t = FrameTimes::new(100);
        for _ in 0..100 {
            t.push(20_000_000);
        }
        for _ in 0..100 {
            t.push(2_000_000);
        }
        let s = t.summary();
        assert_eq!(s.samples, 100);
        assert!(close(s.p999_ms, 2.0), "{s:?}");
        assert!((s.mean_ms - 2.0).abs() < 1e-9);
    }

    #[test]
    fn unbounded_keeps_everything() {
        let mut t = FrameTimes::unbounded();
        for _ in 0..5000 {
            t.push(20_000_000);
        }
        for _ in 0..5000 {
            t.push(2_000_000);
        }
        let s = t.summary();
        assert_eq!(s.samples, 10_000);
        assert!(close(s.p50_ms, 2.0), "{s:?}");
        assert!(close(s.p99_ms, 20.0), "{s:?}");
        assert!((s.mean_ms - 11.0).abs() < 1e-9);
        t.clear();
        assert!(t.is_empty());
    }

    #[test]
    fn extremes_are_clamped() {
        let mut t = FrameTimes::new(4);
        t.push(0);
        t.push(u64::from(u32::MAX) * 1000);
        assert!(t.percentile_ms(0.0) < 0.001);
        assert!(t.percentile_ms(1.0) >= 10_000.0);
        t.clear();
        assert_eq!(t.summary(), Summary::default());
        // A series of zeros reports zero, not its bucket's middle.
        t.push(0);
        assert_eq!(t.summary().p999_ms, 0.0);
    }
}
