//! Starting frames as far apart as the display path takes them, where it is what limits
//! them and not the GPU's drawing.
//!
//! On a laptop whose panel hangs on the integrated GPU, every frame the discrete one
//! presents is copied across first, and at 1080p that copy takes longer than drawing the
//! frame (RTX 4060 Laptop, driver 621.47, 2026-12-31: 0.2 ms of drawing, 0.65 to 0.7 ms of
//! the copy engine, at 100%). Started as soon as a slot is free, frames then come in pairs
//! and wait in that queue with their input already sampled: 1.2 ms from there to the end of
//! their drawing, where they need 0.37. [`Pacer`] sees the wait in the GPU's own
//! timestamps and spaces the starts by what the path was last seen to take. That costs 0.3
//! to 0.5% of the frames a second in the same laptop's runs, and they come evenly: the 1%
//! low went from about 450 to 750 at 1080p and from 320 to 355 at 2560x1600.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ash::vk;

use crate::device::Gpu;

/// The GPU's timestamps on the CPU's clock.
#[derive(Debug, Default)]
pub(crate) struct GpuClock {
    /// One moment on both.
    anchor: Option<(Instant, u64)>,
}

impl GpuClock {
    /// How long an anchor is used: the clocks drift apart by some millionths.
    const FRESH: Duration = Duration::from_millis(50);
    /// Ticks further from the anchor than this are no time of a frame just drawn: the
    /// counter wrapped, or the device was away.
    const NEAR: f64 = 1.0;

    /// Reads both clocks, unless they were read a short time ago (3 µs on NVIDIA's driver).
    pub fn calibrate(&mut self, gpu: &Gpu) {
        let Some(f) = &gpu.calibrated_fn else {
            return;
        };
        if self
            .anchor
            .is_some_and(|(at, _)| at.elapsed() < Self::FRESH)
        {
            return;
        }
        let info =
            [vk::CalibratedTimestampInfoKHR::default().time_domain(vk::TimeDomainKHR::DEVICE)];
        let before = Instant::now();
        // SAFETY: the extension is enabled (its functions are loaded), and the device's own
        // time domain is one it says it can calibrate (`DeviceCaps::calibrated_timestamps`).
        let read = unsafe { f.get_calibrated_timestamps(&info) };
        let took = before.elapsed();
        self.anchor = read
            .ok()
            .and_then(|(ticks, _)| Some((before + took / 2, *ticks.first()?)));
    }

    /// When the GPU wrote `ticks`, `period_ns` nanoseconds each.
    pub fn at(&self, ticks: u64, period_ns: f32) -> Option<Instant> {
        let (at, anchor) = self.anchor?;
        let apart = ticks.abs_diff(anchor) as f64 * f64::from(period_ns) / 1e9;
        if apart > Self::NEAR {
            return None;
        }
        let apart = Duration::from_secs_f64(apart);
        if ticks >= anchor {
            at.checked_add(apart)
        } else {
            at.checked_sub(apart)
        }
    }
}

/// How far apart to start frames ([module](self)).
#[derive(Debug, Default)]
pub(crate) struct Pacer {
    /// When the GPU began the last frames, oldest first.
    begins: VecDeque<Instant>,
    /// The last frame noted: its number, and when the GPU was done with it.
    last: Option<(u64, Instant)>,
    /// The shortest time from a submit to its frame's begin, slowly forgotten: what the
    /// system and the driver take when nothing is in the way.
    shortest: Option<Duration>,
    /// Which of the last frames were held up, the newest in the lowest bit.
    held: u16,
    /// What the path takes for a frame, once it is known to hold frames up.
    each: Option<Duration>,
    /// What that was when it was last seen with frames running free, and when.
    measured: Option<(Duration, Instant)>,
    /// How long that is trusted.
    trusted: Duration,
    /// How long the last frame noted was held up.
    late: Duration,
    /// When the last frame started.
    started: Option<Instant>,
}

impl Pacer {
    /// Frames the path's rate is taken over.
    const SPAN: usize = 16;
    /// A frame that began this much later than it could have was held up.
    const MARGIN: Duration = Duration::from_micros(100);
    /// So many of the last [`Self::SPAN`] frames held up are not a chance.
    const SOME: u32 = 4;
    /// So many are the path being slower than it was thought to be.
    const MOST: u32 = 12;
    /// What a frame held up, or not, says of the time the path takes: a sixth of the frames
    /// find it busy where the two are in balance, so that it does not run dry.
    const LONGER: f64 = 1.01;
    const CLOSER: f64 = 0.998;
    /// Frames far apart may be late because the GPU slept between them, which keeps them far
    /// apart. So the path is seen without the spacing again: at once when that has grown by
    /// this much, else after a time that doubles while the answer is about the same.
    const GROWN: f64 = 1.25;
    const TRUSTED: std::ops::RangeInclusive<Duration> =
        Duration::from_millis(250)..=Duration::from_secs(8);
    /// The share of a frame's delay that the next start is put off by, for the queue to empty.
    const GAIN: f64 = 0.25;
    /// Slower frames gain nothing worth having: they are left alone.
    const SLOWEST: Duration = Duration::from_millis(4);
    const FASTEST: Duration = Duration::from_micros(50);
    /// The share of the way to a longer wait that [`Self::shortest`] goes each frame.
    const FORGET: f64 = 0.0002;

    /// What the GPU's clock says of frame `number`, handed over at `submitted`.
    pub fn note(&mut self, number: u64, submitted: Instant, begin: Instant, end: Instant) {
        let waited = begin.saturating_duration_since(submitted);
        let shortest = match self.shortest {
            Some(s) if waited > s => s + (waited - s).mul_f64(Self::FORGET),
            _ => waited,
        };
        self.shortest = Some(shortest);
        let previous = self
            .last
            .and_then(|(n, end)| (n + 1 == number).then_some(end));
        self.last = Some((number, end));
        self.late = Duration::ZERO;
        let Some(previous) = previous else {
            self.begins.clear();
            self.begins.push_back(begin);
            return;
        };
        if self.begins.len() > Self::SPAN {
            self.begins.pop_front();
        }
        self.begins.push_back(begin);
        // Held up: beyond the usual wait, and not by this program's frame before it.
        self.late = begin
            .saturating_duration_since(previous.max(submitted))
            .min(waited - shortest.min(waited))
            .saturating_sub(Self::MARGIN);
        self.held = (self.held << 1) | u16::from(!self.late.is_zero());
        self.each = match self.each {
            Some(each) if self.held.count_ones() < Self::MOST => {
                Some(each.mul_f64(if self.late.is_zero() {
                    Self::CLOSER
                } else {
                    Self::LONGER
                }))
            }
            Some(each) => Some(self.taken().max(each)),
            None if self.held.count_ones() >= Self::SOME && self.begins.len() > Self::SPAN => {
                Some(self.measure(begin))
            }
            None => return,
        };
        let holds = |each: Duration| {
            (Self::FASTEST..Self::SLOWEST).contains(&each)
                && self.measured.is_some_and(|(was, at)| {
                    each < was.mul_f64(Self::GROWN)
                        && begin.saturating_duration_since(at) < self.trusted
                })
        };
        if !self.each.is_some_and(holds) {
            // The next frames run free, and only they say what the path takes.
            self.each = None;
            self.late = Duration::ZERO;
            self.held = 0;
            self.begins.clear();
            self.begins.push_back(begin);
        }
    }

    /// Takes the path's time from the last frames, which ran free.
    fn measure(&mut self, now: Instant) -> Duration {
        let taken = self.taken();
        let same = self
            .measured
            .is_some_and(|(was, _)| was.max(taken) < was.min(taken).mul_f64(Self::GROWN));
        self.trusted = if same {
            (self.trusted * 2).min(*Self::TRUSTED.end())
        } else {
            *Self::TRUSTED.start()
        };
        self.measured = Some((taken, now));
        taken
    }

    /// What the path took for each of the last frames. They may come in pairs, and a few may
    /// have waited for something else: the median over two.
    fn taken(&self) -> Duration {
        let mut two = [Duration::ZERO; Self::SPAN - 1];
        for (i, t) in two.iter_mut().enumerate() {
            *t = self.begins[i + 2].saturating_duration_since(self.begins[i]);
        }
        two.sort_unstable();
        two[two.len() / 2] / 2
    }

    /// The soonest the next frame should start.
    pub fn next_start(&self) -> Option<Instant> {
        let each = self.each?;
        let late = self.late.mul_f64(Self::GAIN).min(each / 2);
        self.started?.checked_add(each + late)
    }

    /// A frame has started now.
    pub fn start(&mut self, now: Instant) {
        self.started = Some(now);
    }

    /// Forgets all: the path is another one now.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: Duration = Duration::from_micros(1);

    /// Frames through a display path that takes `path` for each, after a GPU that draws one
    /// in `draw`, two at once at most, as [`crate::frame::FrameLoop`] runs them. Returns the
    /// time a frame takes and the median time from its start to the end of its drawing, over
    /// the last half of `frames`.
    fn run(paced: bool, draw: u32, path: impl Fn(usize) -> u32, frames: usize) -> (f64, f64) {
        const WORK: u32 = 60;
        const REACH: u32 = 100;
        let t0 = Instant::now();
        let mut pacer = Pacer::default();
        // Start, submit, begin and end of every frame, and when the path is free again.
        let mut done: Vec<[Instant; 4]> = Vec::new();
        let mut free = t0;
        for i in 0..frames {
            let mut start = done.last().map_or(t0, |f| f[1]);
            if i >= 2 {
                let gate = done[i - 2];
                start = start.max(gate[3] + 27 * US);
                pacer.note(i as u64 - 1, gate[1], gate[2], gate[3]);
            }
            if paced && let Some(at) = pacer.next_start() {
                start = start.max(at);
            }
            pacer.start(start);
            // The work varies a little.
            let submit = start + (WORK + (i as u32 * 7) % 20) * US;
            let before = done.last().map_or(t0, |f| f[3]);
            // A GPU left without work sleeps, and takes a while to wake.
            let idle = submit.saturating_duration_since(free);
            let wake = u32::from(idle > 1000 * US) * (i as u32 * 7919 % 600);
            // The path holds one frame while it takes another.
            let begin = (submit + (REACH + wake) * US).max(before).max(free);
            let end = begin + draw * US;
            free = end.max(free) + path(i) * US - (draw * US).min(path(i) * US);
            done.push([start, submit, begin, end]);
        }
        let half = &done[frames / 2..];
        let each = (half[half.len() - 1][2] - half[0][2]).as_secs_f64() / (half.len() - 1) as f64;
        let mut ages: Vec<_> = half.iter().map(|f| f[3] - f[0]).collect();
        ages.sort_unstable();
        (each * 1e6, ages[ages.len() / 2].as_secs_f64() * 1e6)
    }

    #[test]
    fn frames_a_slow_path_holds_up_start_later_and_no_fewer() {
        let (each, age) = run(false, 200, |_| 700, 8000);
        let (each_paced, age_paced) = run(true, 200, |_| 700, 8000);
        assert!(age > 800.0, "they queued: {age}");
        assert!(age_paced < 0.7 * age, "{age} -> {age_paced}");
        assert!(each_paced < 1.03 * each, "{each} -> {each_paced}");
    }

    #[test]
    fn a_path_that_varies_is_followed() {
        // Faster after a while, slower again, and never the same twice.
        let path = |i: usize| match i {
            0..4000 => 900,
            4000..8000 => 350,
            _ => 600 + (i as u32 * 37) % 200,
        };
        let (each, age) = run(false, 100, path, 24_000);
        let (each_paced, age_paced) = run(true, 100, path, 24_000);
        assert!(age_paced < 0.8 * age, "{age} -> {age_paced}");
        assert!(each_paced < 1.04 * each, "{each} -> {each_paced}");
        let quick = |paced| run(paced, 100, |i| if i < 4000 { 900 } else { 350 }, 12_000).0;
        assert!(quick(true) < 1.04 * quick(false), "{}", quick(true));
    }

    #[test]
    fn a_wide_spacing_does_not_keep_itself_up() {
        // Slow while the world loads, then not, with a GPU that sleeps between far frames.
        let path = |i: usize| if i < 600 { 3300 } else { 700 };
        let each = run(false, 130, path, 6000).0;
        let each_paced = run(true, 130, path, 6000).0;
        assert!(each_paced < 1.04 * each, "{each} -> {each_paced}");
    }

    #[test]
    fn frames_nothing_holds_up_are_left_alone() {
        for draw in [80, 200, 1500] {
            let (each, age) = run(false, draw, |_| 0, 4000);
            let (each_paced, age_paced) = run(true, draw, |_| 0, 4000);
            assert_eq!((each, age), (each_paced, age_paced), "{draw}");
        }
    }

    #[test]
    fn slow_frames_and_gaps_are_left_alone() {
        let (each, _) = run(false, 200, |_| 9000, 600);
        assert_eq!(run(true, 200, |_| 9000, 600).0, each);
        // A frame that is missing says nothing about the one after it.
        let t0 = Instant::now();
        let mut p = Pacer::default();
        for n in (0..200).step_by(2) {
            let at = t0 + n as u32 * 900 * US;
            p.note(n, at, at + 800 * US, at + 1000 * US);
        }
        p.start(t0);
        assert_eq!(p.next_start(), None);
    }

    #[test]
    fn the_gpus_clock_is_read_on_both_sides_of_its_anchor() {
        let at = Instant::now() + Duration::from_secs(1);
        let clock = GpuClock {
            anchor: Some((at, 1000)),
        };
        assert_eq!(clock.at(1500, 2.0), Some(at + US));
        assert_eq!(clock.at(500, 2.0), Some(at - US));
        assert_eq!(clock.at(u64::MAX, 2.0), None);
        assert_eq!(GpuClock::default().at(500, 2.0), None);
    }
}
