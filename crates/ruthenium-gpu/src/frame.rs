use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ash::vk;
use ash::vk::{Handle, TaggedStructure};

use crate::device::{Gpu, PretendSrgb, SwapchainMaintenance};
use crate::pace::{GpuClock, Pacer};
use crate::swapchain::{
    DisplayTiming, ModeChange, PresentBackend, PresentBackendChoice, PresentPolicy, Swapchain,
    TIMING_QUEUE_SIZE,
};
use crate::{Error, VkContext};

/// Frames the CPU may record while the GPU works on earlier ones. The governor in the
/// client usually waits for fewer (see [`FrameLoop::wait_for_gpu`]).
pub const MAX_FRAMES_IN_FLIGHT: usize = 2;

/// The longest one acquire may block before the frame is skipped, so a stalled compositor
/// never stalls the game loop (vanilla gives up only after 5 s). It can be made shorter
/// ([`FrameLoop::set_acquire_limit`]).
pub const ACQUIRE_TIMEOUT: Duration = Duration::from_millis(100);

/// How long dropping the frame loop waits for presents that are still out.
const DROP_PRESENT_WAIT: Duration = Duration::from_millis(250);

/// Bounded timeout for `vkWaitForPresentKHR` under VSync so an occluded or minimised
/// surface (e.g. Wayland compositor suspending frame callbacks) never stalls the loop.
const PRESENT_WAIT_TIMEOUT: Duration = ACQUIRE_TIMEOUT;

/// Semaphore waits a frame can carry besides its acquire (see [`FrameCtx::wait_timeline`]).
pub const MAX_FRAME_WAITS: usize = 4;

/// How long before the GPU is expected to finish a frame the wait for it stops sleeping
/// and polls ([`FrameLoop::wait_for_gpu`]). On a GPU-bound laptop (RTX 4060, 2026-11-26)
/// a sleep to the end added 0.08 ms to the median frame and 0.11 ms to the 1% slowest:
/// the time to wake the core, and its work running slower after.
pub const DEFAULT_GPU_SPIN: Duration = Duration::from_micros(300);

/// Poll ceiling before [`FrameLoop::wait_for_gpu`] falls back to a blocking
/// `vkWaitSemaphores` sleep, and local spin backoff on integrated GPUs between
/// `vkGetSemaphoreCounterValue` queries so polling never hammers kernel syncobj ioctls.
const DISCRETE_GPU_POLL: Duration = Duration::from_millis(3);
const INTEGRATED_GPU_POLL: Duration = Duration::from_millis(2);
const IGPU_POLL_IOCTL_BACKOFF: Duration = Duration::from_micros(16);

/// How long after the GPU is seen to have finished a frame the next one's submit is held
/// back when it was ready before then ([`FrameLoop::set_overlap`]). Measured on an RTX 5070
/// (NVIDIA 620.85, Wayland, 2026-12-20): a submit in the first 5 to 10 µs after a frame's
/// end, or one queued behind a frame still being drawn, starts on the GPU about 50 µs after
/// that end; one made 10 µs after it starts 18 µs later (28 µs after the end).
const SUBMIT_SETTLE: Duration = Duration::from_micros(10);

/// Recent frames' main-thread times kept by [`LeadEstimator`].
const LEAD_WINDOW: usize = 8;

/// How long before the GPU is expected to finish a frame the main thread starts the next
/// one ([`FrameLoop::set_overlap`]): the second longest of the last [`LEAD_WINDOW`] times
/// from sampling input to having the frame ready to submit. One long frame (a tick, a
/// hitch) is so left out; a frame longer than the estimate leaves the GPU idle for the
/// difference, a shorter one waits that long with its input sampled.
#[derive(Clone, Copy, Debug, Default)]
struct LeadEstimator {
    recent: [Duration; LEAD_WINDOW],
    count: usize,
}

impl LeadEstimator {
    fn record(&mut self, observed: Duration) {
        self.recent[self.count % LEAD_WINDOW] = observed;
        self.count = self.count.saturating_add(1);
    }

    fn estimate(&self) -> Duration {
        let n = self.count.min(LEAD_WINDOW);
        let (mut longest, mut second) = (Duration::ZERO, Duration::ZERO);
        for &d in &self.recent[..n] {
            if d > longest {
                second = longest;
                longest = d;
            } else if d > second {
                second = d;
            }
        }
        if n < 2 { longest } else { second }
    }
}

/// Whether a frame's time from its submit to being seen done, less its GPU time, says how
/// long a frame takes beyond its GPU time ([`FrameLoop::wait_to_start`]). Seen to end, it
/// does. Found already done when the next frame was ready, it is only known to be no more
/// than this, which counts where it is less than what is assumed: otherwise the frames
/// whose end is watched, which are the late ones (another program's turn on the GPU), are
/// all that is ever learnt from, and the main thread starts later than it should when it
/// is the slower of the two.
fn counts_for_beyond(beyond: Duration, seen_end: bool, assumed: Duration) -> bool {
    seen_end || beyond < assumed
}

/// When the main thread starts a frame that is to be ready `lead` before `end`, the
/// expected end of the frame the GPU draws now: no sooner than that frame's submit, since
/// what the main thread does before it belongs to that frame.
fn start_before(end: Instant, lead: Duration, submitted: Instant) -> Instant {
    end.checked_sub(lead)
        .map_or(submitted, |s| s.max(submitted))
}

/// How long after a frame's end the next one starts on the GPU when it was queued behind it
/// ([`Handover::BeforeEnd`]): 14 to 28 µs on a Radeon 890M (RADV, 2026-12-20).
const QUEUED_START: Duration = Duration::from_micros(20);

/// How an overlapping frame ([`FrameLoop::set_overlap`]) is handed to the GPU, which is
/// what the driver's way of queueing asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handover {
    /// Submitted once the GPU has finished the frame before, and [`SUBMIT_SETTLE`] later:
    /// for a driver that starts a frame on an idle GPU at once and one queued behind
    /// another late (NVIDIA's: 28 µs after the end against 50).
    AfterEnd,
    /// Submitted this long before the frame before is expected to end, so it waits its
    /// turn in the kernel's queue: for a driver that starts a queued frame at once and one
    /// on an idle GPU late (RADV on amdgpu: 22 µs after the end against 150 to 180).
    BeforeEnd(Duration),
}

impl Handover {
    /// What suits the driver on standard Vulkan WSI (2026-12-20: NVIDIA 620.85 and RADV,
    /// on Linux); elsewhere the submit after the end, which in both was no slower than not
    /// overlapping at all. On Windows Intel (`INTEL_PROPRIETARY_WINDOWS`), flip-model
    /// presentation benefits enormously from early handover (3.17x FPS on an N100,
    /// 2026-12-25), while windowed GDI copy prefers `AfterEnd`; see
    /// [`Handover::for_driver_and_backend`] and [`AdaptiveHandover`].
    pub fn for_driver(driver: vk::DriverId) -> Handover {
        match driver {
            vk::DriverId::MESA_RADV => Handover::BeforeEnd(RADV_AHEAD),
            _ => Handover::AfterEnd,
        }
    }

    /// Driver- and backend-aware default handover:
    /// - RADV uses `BeforeEnd(100 µs)`.
    /// - Windows Intel uses `BeforeEnd(300 µs)` on zero-copy backends (`Vulkan` fullscreen
    ///   `Hardware: Legacy Flip` under [`AdaptiveHandover`], and `Composition`).
    /// - Windows NVIDIA uses `BeforeEnd(300 µs)` on zero-copy backends (`Vulkan` and
    ///   `Composition`): unlike Linux Wayland (28 µs idle-GPU start), WDDM's CPU timeline
    ///   notification takes ~200–220 µs, and `AfterEnd` at 2560×1440 fullscreen causes
    ///   alternating frames' `gpu_ns` to balloon 10× (18 → 212 µs, 3,858 FPS vs ~5,923–6,023
    ///   FPS queued on an RTX 5080, driver 621.47, 2026-12-26). Linux NVIDIA stays `AfterEnd`.
    /// - Windows `Dxgi` uses `AfterEnd`: draining Vulkan between frames lets D3D11
    ///   `CopyResource` + `Present` run immediately on the empty GPU without 2-frame display
    ///   bunching and without a per-frame `D3D11 -> Vulkan` cross-API semaphore round-trip.
    pub fn for_driver_and_backend(driver: vk::DriverId, backend: PresentBackend) -> Handover {
        Self::for_driver_and_backend_on(driver, backend, cfg!(windows))
    }

    fn for_driver_and_backend_on(
        driver: vk::DriverId,
        backend: PresentBackend,
        is_windows: bool,
    ) -> Handover {
        match (driver, backend) {
            (vk::DriverId::MESA_RADV, _) => Handover::BeforeEnd(RADV_AHEAD),
            (
                vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
                PresentBackend::Vulkan | PresentBackend::Composition,
            ) => Handover::BeforeEnd(INTEL_WIN_AHEAD),
            (
                vk::DriverId::NVIDIA_PROPRIETARY,
                PresentBackend::Vulkan | PresentBackend::Composition,
            ) if is_windows => Handover::BeforeEnd(NVIDIA_WIN_AHEAD),
            _ => Handover::AfterEnd,
        }
    }
}

/// Whether Windows [`FrameLoop`] should use a D3D11/DXGI flip-model presenter rather than
/// native Vulkan WSI (`VkSwapchainKHR`).
///
/// Under [`PresentBackendChoice::Auto`]:
/// - **Fullscreen** uses native Vulkan WSI (`Hardware: Legacy Flip` / `Independent Flip`,
///   zero copy, tearing, 43 µs handover gap, 1,775 FPS / 1.02 ms on Intel N100).
/// - **Windowed / maximised** on Intel's Windows driver (where Vulkan WSI falls back to
///   60 Hz DWM `Composed: Copy with GPU GDI`) uses `WinDxgi` (`Hardware Composed:
///   Independent Flip` with `ALLOW_TEARING`). NVIDIA's Windows driver already layers
///   windowed Vulkan onto zero-copy DXGI flip model natively. AMD's and every other driver
///   keep Vulkan WSI until DXGI has been tried on them.
/// - Explicit `--present-backend dxgi | comp | vulkan` always overrides `Auto`.
#[cfg_attr(not(windows), allow(dead_code))]
fn use_windows_presenter(
    choice: PresentBackendChoice,
    driver: vk::DriverId,
    fullscreen: bool,
    vulkan_only_overrides: bool,
) -> bool {
    match choice {
        PresentBackendChoice::Vulkan => false,
        PresentBackendChoice::Composition | PresentBackendChoice::Dxgi => true,
        PresentBackendChoice::Auto => {
            !fullscreen
                && !vulkan_only_overrides
                && driver == vk::DriverId::INTEL_PROPRIETARY_WINDOWS
        }
    }
}

/// How long before the previous frame ends a frame is submitted on Intel's Windows driver
/// when presenting through a flip path (N100 fullscreen, 2026-12-25: `300-400 µs` dropped
/// `gpu_gap_ns` from `648 µs` to `43 µs`, `MsGPUWait` from `0.32 ms` to `0.000 ms`,
/// `MsUntilDisplayed` from `1.74 ms` to `0.90 ms`, and lifted FPS from 487 to 1,720).
const INTEL_WIN_AHEAD: Duration = Duration::from_micros(300);

/// How long before the previous frame ends a frame is submitted on NVIDIA's Windows driver
/// (RTX 5080, driver 621.47, 2026-12-26: WDDM timeline notification takes ~200-220 µs;
/// queueing 300 µs ahead pairs consecutive frames back-to-back on the GPU at 1.5 µs gap,
/// lifting 2560x1440 fullscreen from 3,858 to ~5,923-6,023 FPS and 854x480 windowed from
/// ~6,350 to 6,960 FPS).
const NVIDIA_WIN_AHEAD: Duration = Duration::from_micros(300);

/// Shortest kernel `vkWaitSemaphores` sleep worth taking inside
/// [`FrameLoop::wait_for_gpu_spun`]; shorter waits cost more in syscall and core-wake
/// latency than polling.
const MIN_TIMELINE_SLEEP: Duration = Duration::from_micros(100);

/// Maximum CPU-side WDDM semaphore notification lag subtracted when estimating when the
/// previous frame finished on the GPU in [`FrameLoop::wait_to_start_queued`]. On Intel
/// Windows with cross-API `D3D12_FENCE` signalling, `vkGetSemaphoreCounterValue` can lag
/// the hardware GPU timestamp end by ~1.4-2.0 ms; clamping prevents unbounded drift while
/// cancelling that lag.
const MAX_TIMELINE_NOTIFY_LAG: Duration = Duration::from_millis(3);

/// Resolves when `before` actually finished on the GPU given an optional CPU completion
/// instant `done` and a timestamp-propagated estimate `est_end`, cancelling WDDM cross-API
/// semaphore notification lag while bounding drift against `done`.
fn resolve_before_end(done: Option<Instant>, est_end: Option<Instant>) -> Option<Instant> {
    match (done, est_end) {
        (Some(done), Some(est)) => {
            let floor = done.checked_sub(MAX_TIMELINE_NOTIFY_LAG).unwrap_or(est);
            Some(est.clamp(floor, done))
        }
        (Some(done), None) => Some(done),
        (None, Some(est)) => Some(est),
        (None, None) => None,
    }
}

/// Adaptive handover controller for Windows Intel on Vulkan WSI
/// (`INTEL_PROPRIETARY_WINDOWS` + `PresentBackend::Vulkan`): fullscreen (`Hardware: Legacy
/// Flip`) collapses `gpu_gap_ns` to ~43 µs under `BeforeEnd`, whereas windowed/maximised
/// (`Composed: Copy with GPU GDI`) holds `gpu_gap_ns` at ~870-1010 µs due to DWM's hidden
/// Blt copy and runs ~10-15% faster under `AfterEnd`. Watching `gpu_gap_ns` switches
/// cleanly across fullscreen, windowed, and Alt-Tab focus transitions while skipping
/// post-recreate warmup frames and OS hitch outliers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AdaptiveHandover {
    mode: Handover,
    ahead: Duration,
    window: [u64; Self::WINDOW],
    count: usize,
    warmup: u32,
    cooldown: u32,
    high_streak: u8,
}

impl AdaptiveHandover {
    const WINDOW: usize = 16;
    const CHECK_STRIDE: usize = 8;
    const WARMUP: u32 = 32;
    const COOLDOWN: u32 = 64;
    const HIGH_STREAK_TO_SWITCH: u8 = 2;
    /// Median and lower-quartile (`p25`) `gpu_gap_ns` thresholds for heavy
    /// `Composed: Copy with GPU GDI` on Intel Windows Vulkan WSI (e.g. 1366x768 maximised,
    /// where every frame pays ~870-1010 µs of hidden Blt copy). Requiring both `p25` and
    /// `median` to stay elevated prevents bimodal wakeup jitter on fullscreen flip
    /// (`p25 ~ 40-55 µs`) or small windowed GDI (`p25 ~ 320-450 µs`, where `BeforeEnd` is
    /// still slightly faster) from triggering `AfterEnd`.
    const GDI_MEDIAN_MIN_NS: u64 = 650_000;
    const GDI_P25_MIN_NS: u64 = 500_000;
    /// Hysteresis thresholds for returning to `BeforeEnd` once in `AfterEnd`.
    const FLIP_MEDIAN_MAX_NS: u64 = 550_000;
    const FLIP_P25_MAX_NS: u64 = 400_000;
    /// Ignore isolated OS/fullscreen-transition stalls above 3 ms so they do not masquerade
    /// as steady GDI Blt copy overhead.
    const MAX_SAMPLE_NS: u64 = 3_000_000;

    fn new(ahead: Duration) -> Self {
        Self {
            mode: Handover::BeforeEnd(ahead),
            ahead,
            window: [0; Self::WINDOW],
            count: 0,
            warmup: Self::WARMUP,
            cooldown: 0,
            high_streak: 0,
        }
    }

    /// Feeds one observed `gpu_gap_ns` sample; returns `Some(new_mode)` when the handover
    /// strategy should switch.
    fn observe(&mut self, gap_ns: u64) -> Option<Handover> {
        if self.warmup > 0 {
            self.warmup -= 1;
            return None;
        }
        if gap_ns > Self::MAX_SAMPLE_NS {
            return None;
        }
        self.window[self.count % Self::WINDOW] = gap_ns;
        self.count = self.count.saturating_add(1);
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return None;
        }
        if self.count < Self::WINDOW || !self.count.is_multiple_of(Self::CHECK_STRIDE) {
            return None;
        }
        let mut sorted = self.window;
        sorted.sort_unstable();
        let p25 = sorted[Self::WINDOW / 4];
        let median = sorted[Self::WINDOW / 2];
        let wanted = match self.mode {
            Handover::BeforeEnd(_) => {
                if p25 >= Self::GDI_P25_MIN_NS && median >= Self::GDI_MEDIAN_MIN_NS {
                    self.high_streak = self.high_streak.saturating_add(1);
                    if self.high_streak >= Self::HIGH_STREAK_TO_SWITCH {
                        Handover::AfterEnd
                    } else {
                        self.mode
                    }
                } else {
                    self.high_streak = 0;
                    self.mode
                }
            }
            Handover::AfterEnd => {
                if p25 <= Self::FLIP_P25_MAX_NS || median <= Self::FLIP_MEDIAN_MAX_NS {
                    Handover::BeforeEnd(self.ahead)
                } else {
                    Handover::AfterEnd
                }
            }
        };
        if wanted != self.mode {
            self.mode = wanted;
            self.cooldown = Self::COOLDOWN;
            self.high_streak = 0;
            Some(wanted)
        } else {
            None
        }
    }
}

/// How late the system wakes the main thread from the sleep before a frame's start, by
/// which [`FrameLoop::wait_to_start`] sleeps shorter. Linux wakes it within microseconds;
/// Windows' timers go off in steps of about 0.5 ms (seen in the frame log of an Intel N100,
/// 2026-12-22), longer than the time polled after the sleep, so frames started late.
#[derive(Clone, Copy, Debug, Default)]
struct SleepLate {
    recent: LeadEstimator,
    /// Waits without a sleep only because of the margin since the last one taken.
    skipped: u32,
}

impl SleepLate {
    /// The longest margin: the most of a frame that is polled through instead of slept.
    const MOST: Duration = Duration::from_millis(1);
    /// After this many waits without a sleep the margin is learnt anew, so a few late wakes don't
    /// keep a core awake for good.
    const FORGET: u32 = 2048;

    /// How long to sleep when `left` remains, `spin` of which is polled in any case.
    /// `None`: no sleep, poll. `first`: this wait has not been asked about yet (the
    /// polling asks again and again).
    fn sleep(&mut self, left: Duration, spin: Duration, first: bool) -> Option<Duration> {
        let margin = spin.max(self.recent.estimate().min(Self::MOST));
        if left > margin {
            self.skipped = 0;
            return Some(left - margin);
        }
        if left > spin && first {
            self.skipped += 1;
            if self.skipped >= Self::FORGET {
                *self = SleepLate::default();
            }
        }
        None
    }

    fn record(&mut self, asked: Duration, slept: Duration) {
        self.recent.record(slept.saturating_sub(asked));
    }

    /// How long [`FrameLoop::wait_for_gpu_spun`] should sleep in `vkWaitSemaphores` so the
    /// thread wakes `spin` *before* `left`, adding the learnt OS timer/wait overshoot (up to
    /// [`Self::MOST`]) and skipping waits shorter than [`MIN_TIMELINE_SLEEP`]. Adding `late`
    /// to `spin` prevents a Windows kernel-wait wake (~350-650 µs) after a preemption stall
    /// from feeding back into `WallWaitEstimator` and trapping the loop in slow sleeps.
    fn sleep_before_spin(&mut self, left: Duration, spin: Duration) -> Option<Duration> {
        let late = self.recent.estimate().min(Self::MOST);
        let margin = spin.saturating_add(late);
        if let Some(budget) = left.checked_sub(margin)
            && budget >= MIN_TIMELINE_SLEEP
        {
            self.skipped = 0;
            return Some(budget);
        }
        if left > spin.saturating_add(MIN_TIMELINE_SLEEP) {
            self.skipped += 1;
            if self.skipped >= Self::FORGET {
                *self = SleepLate::default();
            }
        }
        None
    }
}

/// The GPU's idle time between two frames in timestamp ticks: from one's end to the next
/// one's start, 0 if that began before the other had ended.
fn gap_ticks(end: u64, start: u64, bits: u32) -> u64 {
    let gap = elapsed_ticks(end, start, bits);
    let half = 1u64 << (bits.clamp(1, 64) - 1);
    if gap >= half { 0 } else { gap }
}

/// How long before the end of the frame before a frame is submitted on RADV: with 100 µs
/// as many frames found their place in the queue as with 400 (Radeon 890M, 2026-12-20:
/// 1,568 against 1,579 frames a second where 0 gave 1,232), and their input is younger.
const RADV_AHEAD: Duration = Duration::from_micros(100);

/// Number of recent submit-to-completion wall times kept by [`WallWaitEstimator`].
const WALL_WAIT_WINDOW: usize = 4;

/// Windowed estimator of submit-to-completion wall time for [`FrameLoop::wait_for_gpu`].
///
/// Discrete GPUs use the minimum of the last [`WALL_WAIT_WINDOW`] completed waits so an
/// isolated spike (compositor or PRIME copy stall) never pushes a sub-millisecond GPU into a
/// spurious sleep. Integrated GPUs use the 2nd-smallest of the last [`WALL_WAIT_WINDOW`] waits
/// so `sleep = expected - gpu_spin` wakes early with a hot P-core (beating compositor wakeup
/// races on bimodal frames), while `INTEGRATED_GPU_POLL` (2 ms) bridges `lo → hi` transitions
/// without hitting `vkWaitSemaphores` fallbacks.
#[derive(Clone, Copy, Debug, Default)]
struct WallWaitEstimator {
    recent: [Duration; WALL_WAIT_WINDOW],
    count: usize,
}

impl WallWaitEstimator {
    fn record(&mut self, observed: Duration) {
        self.recent[self.count % WALL_WAIT_WINDOW] = observed;
        self.count = self.count.saturating_add(1);
    }

    fn estimate(&self) -> Duration {
        let n = self.count.min(WALL_WAIT_WINDOW);
        if n == 0 {
            return Duration::ZERO;
        }
        self.recent[..n]
            .iter()
            .copied()
            .min()
            .unwrap_or(Duration::ZERO)
    }

    /// 2nd-smallest of the last [`WALL_WAIT_WINDOW`] (4) frames (`sorted[(n / 2).saturating_sub(1)]`)
    /// for integrated GPUs: rejects single short dips and isolated high spikes while keeping
    /// wakeups ahead of completion on bimodal frames so `gpu_spin` keeps the core hot and
    /// `INTEGRATED_GPU_POLL` (2 ms) bridges `lo → hi` transitions without fallbacks.
    fn estimate_igpu(&self) -> Duration {
        let n = self.count.min(WALL_WAIT_WINDOW);
        if n == 0 {
            return Duration::ZERO;
        }
        let mut sorted = [Duration::ZERO; WALL_WAIT_WINDOW];
        sorted[..n].copy_from_slice(&self.recent[..n]);
        sorted[..n].sort_unstable();
        sorted[(n / 2).saturating_sub(1)]
    }
}

/// Named GPU zones one frame can record (see [`FrameLoop::zone_begin`]); more are ignored.
pub const MAX_GPU_ZONES: usize = 32;
/// Timestamp queries per frame slot: the frame's start and end, then two per zone.
const QUERIES_PER_SLOT: u32 = 2 + 2 * MAX_GPU_ZONES as u32;

/// Per-frame-in-flight objects.
struct Slot {
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    /// Dedicated timestamp query pool for this slot so host `vkResetQueryPool` never
    /// touches a pool referenced by another in-flight slot's command buffer.
    query_pool: vk::QueryPool,
    /// Signalled by acquire, waited by this slot's submit.
    acquire: vk::Semaphore,
    /// Timeline value of the last frame recorded in this slot (0: never used).
    frame: u64,
    /// When that frame was submitted.
    submitted: Option<Instant>,
    timed: bool,
    /// Zones recorded in the slot's frame for [`FrameLoop::zone_stats`], their names, and
    /// whether that frame belonged to the active measurement window.
    stat_zones: u32,
    stat_collect: bool,
    stat_names: [&'static str; MAX_GPU_ZONES],
    /// True once [`FrameLoop::prepare_next_slot`] has already read timestamps, reaped
    /// presents, reset/begun this slot's command pool/buffer, and (when `host_query_reset`)
    /// reset `prepared_queries` timestamps while the previous frame ran on the GPU.
    prepared: bool,
    prepared_queries: u32,
    pending_gpu_time: Option<GpuTime>,
    prepared_reap_ns: u64,
    prepared_reset_pool_ns: u64,
    /// Zones recorded in the slot's frame.
    #[cfg(feature = "tracy")]
    zones: u32,
    /// Tracy query ids in the order their timestamps were recorded.
    #[cfg(feature = "tracy")]
    events: [u16; QUERIES_PER_SLOT as usize],
    #[cfg(feature = "tracy")]
    event_count: usize,
}

/// A swapchain that has been replaced, kept until nothing uses it: the frames that drew
/// to it and the presents of its images.
struct Retired {
    swapchain: Swapchain,
    /// The last frame that drew to one of its images (0: none did).
    last_frame: u64,
    /// Some of its presents had no fence when it was replaced, and never will: they are
    /// over once a present to a later swapchain is.
    chained: bool,
}

/// A present not known to be over, or the fence of an acquire still to signal.
///
/// With swapchain maintenance a present carries its own fence, which signals when the
/// presentation engine is done with the present's semaphore and image. Without it, the
/// fence is the one given to the acquire that next returns the same image (an image comes
/// back only after its present is over), unknown until then; and when a swapchain is
/// replaced first, its presents wait for a present to a later swapchain instead
/// ([`Retired::chained`]). This is the scheme of Khronos' swapchain recreation sample.
#[derive(Clone, Copy)]
struct PresentOp {
    generation: u32,
    image: u32,
    /// Null: not known yet (only without swapchain maintenance).
    fence: vk::Fence,
    /// False: an acquire of an image that had no present waiting; only its fence is kept,
    /// to be taken back.
    present: bool,
    /// The present was refused (out of date): its fence may never signal, and it proves
    /// nothing about earlier presents.
    rejected: bool,
}

/// GPU execution time of an earlier frame, read back from timestamp queries.
#[derive(Clone, Copy, Debug)]
pub struct GpuTime {
    pub frame: u64,
    pub nanos: u64,
    /// How long the GPU stood idle between the frame before and this one, as far as this
    /// program's frames go (`None`: the frame before was not timed).
    pub gap_nanos: Option<u64>,
}

/// How a frame's acquire ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Acquired {
    /// The frame has not reached its acquire.
    #[default]
    NotTried,
    Image,
    /// An image, from a swapchain that no longer matches the surface exactly.
    Suboptimal,
    /// No image within the acquire timeout.
    Timeout,
    NotReady,
    OutOfDate,
    /// There is no swapchain: the window has no area.
    NoSurface,
}

impl Acquired {
    /// A short name for logs.
    pub fn name(self) -> &'static str {
        match self {
            Acquired::NotTried => "none",
            Acquired::Image => "image",
            Acquired::Suboptimal => "suboptimal",
            Acquired::Timeout => "timeout",
            Acquired::NotReady => "not-ready",
            Acquired::OutOfDate => "out-of-date",
            Acquired::NoSurface => "no-surface",
        }
    }
}

/// Where one frame's time inside the frame loop went: the calls that can block, timed on
/// the calling thread. The frame number ties them to the frame's GPU time ([`GpuTime`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTimings {
    pub frame: u64,
    /// Waiting in [`FrameLoop::begin`] for the slot's previous frame.
    pub begin_wait_ns: u64,
    /// Rebuilding the swapchain before the acquire (0: it was not rebuilt).
    pub recreate_ns: u64,
    /// The `vkAcquireNextImageKHR` call (0: there was none), and how it ended.
    pub acquire_ns: u64,
    pub acquired: Acquired,
    /// Holding the finished frame back until the GPU was done with the one before
    /// ([`FrameLoop::set_overlap`]; 0: it was done already, or frames don't overlap).
    pub hold_ns: u64,
    /// The `vkQueueSubmit2` call.
    pub submit_ns: u64,
    /// The `vkQueuePresentKHR` call (0: nothing was presented).
    pub present_ns: u64,
    /// Diagnostic breakdown of hidden Vulkan calls inside `cpu_record_ms`.
    pub reap_ns: u64,
    pub reset_pool_ns: u64,
    pub end_cmd_ns: u64,
    pub take_fence_ns: u64,
    /// Swapchains created up to and including this frame: a change marks a rebuild.
    pub swapchains: u32,
}

/// What has happened at acquire and present since the frame loop was made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameCounters {
    /// Acquires that gave an image (suboptimal ones included).
    pub images: u64,
    pub suboptimal: u64,
    pub timeouts: u64,
    pub not_ready: u64,
    pub out_of_date: u64,
    /// Frames with no swapchain to acquire from.
    pub no_surface: u64,
    pub present_suboptimal: u64,
    pub present_out_of_date: u64,
    pub swapchains: u32,
    /// Replaced swapchains destroyed, and the most that were waiting for it at once.
    pub swapchains_destroyed: u32,
    pub retired_peak: u32,
    /// `vkGetSemaphoreCounterValue` polls and blocking fallbacks inside `wait_for_gpu`.
    pub wait_polls: u64,
    pub wait_fallbacks: u64,
    /// Completed `VK_EXT_present_timing` reports drained and refreshes missed under fixed-rate VSync.
    pub present_timing_samples: u64,
    pub missed_refreshes: u64,
}

/// The swapchain frames are presented to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwapchainInfo {
    /// Which of the window's swapchains it is, counted from 1.
    pub generation: u32,
    pub extent: vk::Extent2D,
    pub format: vk::Format,
    pub present_mode: vk::PresentModeKHR,
    pub images: u32,
    pub backend: PresentBackend,
}

/// The frame being recorded.
#[derive(Debug)]
pub struct FrameCtx {
    /// Frame number, starting at 1; also the timeline value its submit signals.
    pub number: u64,
    pub cmd: vk::CommandBuffer,
    slot: usize,
    waits: [vk::SemaphoreSubmitInfo<'static>; MAX_FRAME_WAITS],
    wait_count: usize,
}

impl FrameCtx {
    /// Makes this frame's submit wait, before `stages`, until timeline `semaphore`
    /// reaches `value` (another queue's work, such as uploads on the transfer queue). A
    /// second wait on the same semaphore raises the first one's value.
    ///
    /// # Panics
    /// If the frame already waits on [`MAX_FRAME_WAITS`] other semaphores.
    pub fn wait_timeline(
        &mut self,
        semaphore: vk::Semaphore,
        value: u64,
        stages: vk::PipelineStageFlags2,
    ) {
        if let Some(w) = self.waits[..self.wait_count]
            .iter_mut()
            .find(|w| w.semaphore == semaphore)
        {
            w.value = w.value.max(value);
            w.stage_mask |= stages;
            return;
        }
        assert!(self.wait_count < MAX_FRAME_WAITS, "too many frame waits");
        self.waits[self.wait_count] = vk::SemaphoreSubmitInfo::default()
            .semaphore(semaphore)
            .value(value)
            .stage_mask(stages);
        self.wait_count += 1;
    }

    /// Which frame-in-flight slot this frame uses (`number % MAX_FRAMES_IN_FLIGHT`).
    /// Per-slot objects, such as the texture table's descriptor sets, are free to update:
    /// the slot's previous frame has finished.
    pub fn slot(&self) -> usize {
        self.slot
    }
}

/// The acquired swapchain image to draw into this frame. Its layout is UNDEFINED; the
/// frame must leave it ready for presentation via [`Target::release_barrier`].
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub extent: vk::Extent2D,
    pub format: vk::Format,
    /// The image may be copied from (see [`crate::Screenshot`]).
    pub readable: bool,
    /// Its swapchain ([`SwapchainInfo::generation`]), and whether it is the first image
    /// acquired from that one.
    pub generation: u32,
    pub first: bool,
    index: u32,
    /// True when `image` is an imported external D3D11 texture (Windows flip-model
    /// presenter) rather than a `VkSwapchainKHR` image.
    external: bool,
}

impl Target {
    /// Transitions this target image out of Vulkan rendering into the state expected by
    /// the presentation engine: `PRESENT_SRC_KHR` for Vulkan WSI swapchain images, or a
    /// queue-family ownership release to `VK_QUEUE_FAMILY_EXTERNAL` in `GENERAL` layout
    /// for imported Windows D3D11 textures (flushing L2 and resolving Intel CCS / AMD DCC
    /// compression before D3D11/DWM reads them).
    pub(crate) fn release_barrier(
        &self,
        queue_family: u32,
        src_stage: vk::PipelineStageFlags2,
        src_access: vk::AccessFlags2,
        old_layout: vk::ImageLayout,
    ) -> vk::ImageMemoryBarrier2<'static> {
        let base = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(src_stage)
            .src_access_mask(src_access)
            .dst_stage_mask(vk::PipelineStageFlags2::NONE)
            .dst_access_mask(vk::AccessFlags2::NONE)
            .old_layout(old_layout)
            .image(self.image)
            .subresource_range(crate::swapchain::COLOR_RANGE);
        if self.external {
            base.new_layout(vk::ImageLayout::GENERAL)
                .src_queue_family_index(queue_family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
        } else {
            base.new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
        }
    }
}

/// A GPU zone being recorded (see [`FrameLoop::zone_begin`]).
#[derive(Debug)]
#[must_use = "end it with FrameLoop::zone_end"]
pub struct GpuZone {
    /// Query index of its start; the end is the next one. None: not recorded.
    #[cfg(feature = "tracy")]
    query: Option<u32>,
    /// The same for a zone recorded for [`FrameLoop::zone_stats`].
    stat: Option<u32>,
}

/// The GPU time of the zones of one name over the frames that recorded it (see
/// [`FrameLoop::set_zone_stats`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneStat {
    pub name: &'static str,
    /// Zones of this name that were read back, their time together, and the longest.
    pub zones: u64,
    pub total_ns: u64,
    pub max_ns: u64,
}

/// What happened to a submitted frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    Yes,
    /// Nothing to present to (minimised, out of date, or acquire timed out).
    Skipped,
}

/// Active presentation surface owned by [`FrameLoop`]. Ensures at most one presentation
/// target (`VkSwapchainKHR`, DirectComposition `IPresentationManager`, or DXGI
/// `IDXGISwapChain3`) is attached to the window at any time.
enum SurfacePresenter {
    None,
    Vulkan(Box<Swapchain>),
    #[cfg(windows)]
    Windows(crate::win_present::WinPresenter),
}

impl SurfacePresenter {
    fn is_none(&self) -> bool {
        matches!(self, SurfacePresenter::None)
    }

    fn backend(&self) -> PresentBackend {
        match self {
            SurfacePresenter::None | SurfacePresenter::Vulkan(_) => PresentBackend::Vulkan,
            #[cfg(windows)]
            SurfacePresenter::Windows(w) => w.backend(),
        }
    }

    fn as_vulkan(&self) -> Option<&Swapchain> {
        match self {
            SurfacePresenter::Vulkan(sc) => Some(sc),
            _ => None,
        }
    }

    fn as_vulkan_mut(&mut self) -> Option<&mut Swapchain> {
        match self {
            SurfacePresenter::Vulkan(sc) => Some(sc),
            _ => None,
        }
    }
}

/// Command recording, submission and presentation for one window. Frames are numbered and
/// tracked with one timeline semaphore; nothing in here allocates per frame.
pub struct FrameLoop {
    gpu: Arc<Gpu>,
    slots: [Slot; MAX_FRAMES_IN_FLIGHT],
    timeline: vk::Semaphore,
    /// Number of the last frame begun.
    frame: u64,
    /// Number of the last frame submitted to the GPU (0: none yet).
    submitted_frame: u64,
    /// True between `begin()` and `submit()`, preventing mid-frame `wait_for_gpu` calls
    /// (e.g. `ensure_format`) from touching the next slot.
    recording: bool,
    /// Highest timeline value already proven complete on the GPU, avoiding redundant
    /// `vkWaitSemaphores` / `vkGetSemaphoreCounterValue` calls in the same frame.
    known_completed: std::cell::Cell<u64>,
    wait_polls: std::cell::Cell<u64>,
    wait_fallbacks: std::cell::Cell<u64>,
    presenter: SurfacePresenter,
    #[cfg_attr(not(windows), allow(dead_code))]
    window_hwnd: Option<isize>,
    backend_choice: PresentBackendChoice,
    fullscreen: bool,
    #[cfg(windows)]
    pending_win_wait: Option<(vk::Semaphore, u64)>,
    /// Pending inline present-mode switch via `VkSwapchainPresentModeInfoKHR`.
    pending_present_mode: Option<vk::PresentModeKHR>,
    /// The last frame that drew to the swapchain, and the images acquired from it.
    drawn_frame: u64,
    acquired_images: u64,
    /// Monotonic `VkPresentIdKHR` counter for the current swapchain (0: none presented
    /// yet; reset when the swapchain is recreated).
    present_id: u64,
    /// Highest `present_id` already proven presented on the current swapchain.
    known_presented: std::cell::Cell<u64>,
    retired: Vec<Retired>,
    presents: VecDeque<PresentOp>,
    /// Fences free to use: unsignalled and in no pending operation.
    fences: Vec<vk::Fence>,
    /// Fences of refused presents that never signalled, kept until the frame loop goes.
    stuck_fences: Vec<vk::Fence>,
    /// The newest swapchain with a present known to be over (0: none yet).
    completed_generation: u32,
    acquire_timeout: Duration,
    acquire_deadline: Option<Instant>,
    /// How long before the GPU is expected to finish [`Self::wait_for_gpu`] polls instead
    /// of sleeping (zero: it sleeps until woken), the GPU execution time of the last frame
    /// measured, and the smoothed wall-clock submit-to-completion time (including any
    /// shared-iGPU / compositor queue latency).
    gpu_spin: Duration,
    last_gpu: Duration,
    wait_wall: std::cell::Cell<WallWaitEstimator>,
    /// Whether, without VSync, a frame is recorded while the GPU draws the one before and
    /// submitted when that one is done ([`Self::set_overlap`]); the main thread's recent
    /// times for a frame; and when [`Self::wait_for_gpu`] last let a frame start.
    overlap: bool,
    handover: Handover,
    /// True once the caller explicitly overrode handover via [`Self::set_handover`],
    /// disabling [`AdaptiveHandover`].
    handover_locked: bool,
    adaptive_handover: AdaptiveHandover,
    lead: LeadEstimator,
    released: Option<Instant>,
    /// The last frame whose end was seen by polling, with its time from submit to that end
    /// (`true`), or which was found done when the next frame was ready, with the time from
    /// its submit to then (`false`: an upper bound, [`counts_for_beyond`]);
    /// and what such times were longer than the frames' GPU times (starting on the GPU and
    /// being seen to end), by which [`Self::wait_to_start`] tells a frame's end from the
    /// GPU time of the one before.
    seen_done: std::cell::Cell<(u64, Duration, bool)>,
    beyond_gpu: WallWaitEstimator,
    /// The GPU times of the last frames read back; the shortest is what a frame handed
    /// over before the end of the one before is taken to need ([`Handover::BeforeEnd`]):
    /// one that ends sooner than expected finds nothing queued behind it.
    gpu_recent: WallWaitEstimator,
    /// The number and end (in ticks) of the last frame whose timestamps were read.
    last_end: (u64, u64),
    /// Estimated wall-clock instant when `last_gpu_end.0`'s GPU work finished, propagated
    /// from hardware GPU timestamps (`gpu_ns` + `gpu_gap_ns`) and anchored to `submitted` /
    /// completion so WDDM cross-API semaphore notification lag does not push
    /// [`Self::wait_to_start_queued`] past the next frame's end.
    last_gpu_end: (u64, Option<Instant>),
    /// How late thread sleeps end ([`Self::sleep_before_start`]).
    sleep_late: std::cell::Cell<SleepLate>,
    /// How late `vkWaitSemaphores` returns ([`Self::wait_for_gpu_spun`]). Kept apart from
    /// `sleep_late`: on Mesa that call wakes only at the next scheduler tick, which would
    /// have [`Self::sleep_before_start`] poll where it can sleep.
    timeline_late: std::cell::Cell<SleepLate>,
    /// Whether frames start further apart where the display path holds them up, and what
    /// that is told by ([`Self::set_pacing`]).
    pacing: bool,
    pacer: Pacer,
    gpu_clock: GpuClock,
    policy: PresentPolicy,
    /// Whether a frame may be shown in the middle of a refresh where the policy is
    /// `NoVSync`: see [`Self::set_tearing`].
    tearing: bool,
    frames_ahead_hint: u64,
    min_images: Option<u32>,
    present_mode_override: Option<vk::PresentModeKHR>,
    /// Whether swapchain images include `TRANSFER_SRC` for screenshots/readbacks.
    screenshot_usage: bool,
    /// Whether `VK_EXT_present_timing` is enabled on new swapchains when supported.
    present_timing_enabled: bool,
    /// Whether VRR auto-cap is currently active (enables present-timing feedback even
    /// outside pure FIFO if forced).
    vrr_cap_active: bool,
    /// Whether `VK_AMD_anti_lag` is enabled when supported (and `low_latency2` is absent).
    anti_lag_enabled: bool,
    /// True once `vkAntiLagUpdateAMD(ON)` has been issued so Drop/disable sends `OFF`.
    anti_lag_active: bool,
    /// Monotonic frame index passed to `vkAntiLagUpdateAMD`.
    anti_lag_frame: u64,
    /// Frame index signaled at `AntiLagStageAMD::INPUT`, awaiting `PRESENT`.
    anti_lag_pending: Option<u64>,
    /// Display-to-display and queue-end-to-display intervals drained from
    /// `vkGetPastPresentationTimingEXT` on the most recent frame (nanoseconds).
    drained_display_intervals: [u64; 8],
    drained_display_count: usize,
    drained_queue_to_display: [u64; 8],
    drained_q2d_count: usize,
    pixel_size: (u32, u32),
    stale: bool,
    /// The frame being recorded, or the last one submitted.
    timings: FrameTimings,
    counters: FrameCounters,
    /// The zones' GPU times by name, if they are kept (see [`Self::set_zone_stats`]),
    /// whether newly recorded frames should be accumulated, and how many frames have been
    /// accumulated into `zone_stats`.
    zone_stats: Option<Vec<ZoneStat>>,
    zone_collecting: bool,
    zone_frames: u64,
    /// The graphics queue's GPU context in Tracy, if the profiler is running.
    #[cfg(feature = "tracy")]
    tracy: Option<tracy_client::GpuContext>,
}

impl std::fmt::Debug for FrameLoop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameLoop")
            .field("frame", &self.frame)
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl FrameLoop {
    pub fn new(
        gpu: Arc<Gpu>,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
    ) -> Result<FrameLoop, Error> {
        Self::new_with_window(
            gpu,
            pixel_size,
            policy,
            None,
            PresentBackendChoice::Auto,
            false,
        )
    }

    /// Creates a frame loop targeting a window with an optional native Win32 `HWND`,
    /// requested presentation backend (`Auto` uses native Vulkan WSI in fullscreen and DXGI
    /// flip-discard in windowed/maximised mode on Intel's Windows driver), and initial
    /// fullscreen state.
    pub fn new_with_window(
        gpu: Arc<Gpu>,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        window_hwnd: Option<isize>,
        backend_choice: PresentBackendChoice,
        fullscreen: bool,
    ) -> Result<FrameLoop, Error> {
        let d = &gpu.device;
        let mut type_info = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let timeline_info = vk::SemaphoreCreateInfo::default().push(&mut type_info);
        // SAFETY: plain object creation; everything is destroyed in Drop (or below on error).
        let timeline = unsafe { d.create_semaphore(&timeline_info, None) }
            .ctx("vkCreateSemaphore(timeline)")?;
        let handover =
            Handover::for_driver_and_backend(gpu.caps().driver_id, PresentBackend::Vulkan);
        let mut fl = FrameLoop {
            slots: std::array::from_fn(|_| Slot {
                pool: vk::CommandPool::null(),
                cmd: vk::CommandBuffer::null(),
                query_pool: vk::QueryPool::null(),
                acquire: vk::Semaphore::null(),
                frame: 0,
                submitted: None,
                timed: false,
                stat_zones: 0,
                stat_collect: false,
                stat_names: [""; MAX_GPU_ZONES],
                prepared: false,
                prepared_queries: 0,
                pending_gpu_time: None,
                prepared_reap_ns: 0,
                prepared_reset_pool_ns: 0,
                #[cfg(feature = "tracy")]
                zones: 0,
                #[cfg(feature = "tracy")]
                events: [0; QUERIES_PER_SLOT as usize],
                #[cfg(feature = "tracy")]
                event_count: 0,
            }),
            gpu,
            timeline,
            frame: 0,
            submitted_frame: 0,
            recording: false,
            known_completed: std::cell::Cell::new(0),
            wait_polls: std::cell::Cell::new(0),
            wait_fallbacks: std::cell::Cell::new(0),
            presenter: SurfacePresenter::None,
            window_hwnd,
            backend_choice,
            fullscreen,
            #[cfg(windows)]
            pending_win_wait: None,
            pending_present_mode: None,
            drawn_frame: 0,
            acquired_images: 0,
            present_id: 0,
            known_presented: std::cell::Cell::new(0),
            retired: Vec::with_capacity(8),
            presents: VecDeque::with_capacity(32),
            fences: Vec::with_capacity(16),
            stuck_fences: Vec::new(),
            completed_generation: 0,
            acquire_timeout: ACQUIRE_TIMEOUT,
            acquire_deadline: None,
            gpu_spin: DEFAULT_GPU_SPIN,
            last_gpu: Duration::ZERO,
            wait_wall: std::cell::Cell::new(WallWaitEstimator::default()),
            overlap: true,
            handover,
            handover_locked: false,
            adaptive_handover: AdaptiveHandover::new(INTEL_WIN_AHEAD),
            lead: LeadEstimator::default(),
            released: None,
            seen_done: std::cell::Cell::new((0, Duration::ZERO, false)),
            beyond_gpu: WallWaitEstimator::default(),
            gpu_recent: WallWaitEstimator::default(),
            last_end: (0, 0),
            last_gpu_end: (0, None),
            sleep_late: std::cell::Cell::new(SleepLate::default()),
            timeline_late: std::cell::Cell::new(SleepLate::default()),
            pacing: true,
            pacer: Pacer::default(),
            gpu_clock: GpuClock::default(),
            policy,
            tearing: true,
            frames_ahead_hint: 0,
            min_images: None,
            present_mode_override: None,
            screenshot_usage: false,
            present_timing_enabled: true,
            vrr_cap_active: false,
            anti_lag_enabled: true,
            anti_lag_active: false,
            anti_lag_frame: 0,
            anti_lag_pending: None,
            drained_display_intervals: [0; 8],
            drained_display_count: 0,
            drained_queue_to_display: [0; 8],
            drained_q2d_count: 0,
            pixel_size,
            stale: true,
            timings: FrameTimings::default(),
            counters: FrameCounters::default(),
            zone_stats: None,
            zone_collecting: true,
            zone_frames: 0,
            #[cfg(feature = "tracy")]
            tracy: None,
        };
        // Drop cleans up whatever was created if this fails part-way.
        for i in 0..MAX_FRAMES_IN_FLIGHT {
            let d = &fl.gpu.device;
            let pool_info = vk::CommandPoolCreateInfo::default()
                .flags(vk::CommandPoolCreateFlags::TRANSIENT)
                .queue_family_index(fl.gpu.queue_family);
            // SAFETY: plain object creation.
            unsafe {
                fl.slots[i].pool = d
                    .create_command_pool(&pool_info, None)
                    .ctx("vkCreateCommandPool")?;
                let alloc = vk::CommandBufferAllocateInfo::default()
                    .command_pool(fl.slots[i].pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1);
                fl.slots[i].cmd = d
                    .allocate_command_buffers(&alloc)
                    .ctx("vkAllocateCommandBuffers")?[0];
                fl.slots[i].acquire = d
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
                    .ctx("vkCreateSemaphore")?;
                if fl.gpu.caps().timestamps {
                    let qp_info = vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(QUERIES_PER_SLOT);
                    let qp = d
                        .create_query_pool(&qp_info, None)
                        .ctx("vkCreateQueryPool")?;
                    if fl.gpu.caps().optional.host_query_reset {
                        d.reset_query_pool(qp, 0, QUERIES_PER_SLOT);
                    }
                    fl.slots[i].query_pool = qp;
                }
            }
        }
        // Pre-warm the present-fence pool so high-FPS bursts (3,000+ FPS) never hit
        // `vkCreateFence` on the hot path.
        for _ in 0..16 {
            // SAFETY: plain fence creation; destroyed in Drop.
            let fence = unsafe {
                fl.gpu
                    .device
                    .create_fence(&vk::FenceCreateInfo::default(), None)
            }
            .ctx("vkCreateFence")?;
            fl.fences.push(fence);
        }
        #[cfg(feature = "tracy")]
        if !fl.slots[0].query_pool.is_null() && tracy_client::Client::running().is_some() {
            fl.tracy = fl.tracy_context()?;
        }
        fl.recreate_swapchain()?;
        Ok(fl)
    }

    pub fn gpu(&self) -> &Arc<Gpu> {
        &self.gpu
    }

    /// The colour format frames are drawn in: the swapchain's, or the one a swapchain for
    /// this window would have.
    pub fn color_format(&self) -> Result<vk::Format, Error> {
        match &self.presenter {
            SurfacePresenter::Vulkan(sc) => Ok(sc.format),
            #[cfg(windows)]
            SurfacePresenter::Windows(w) => Ok(w.format()),
            SurfacePresenter::None => crate::swapchain::surface_format(&self.gpu),
        }
    }

    /// The present mode in use, if there is a swapchain.
    pub fn present_mode(&self) -> Option<vk::PresentModeKHR> {
        match &self.presenter {
            SurfacePresenter::Vulkan(s) => Some(s.present_mode),
            #[cfg(windows)]
            SurfacePresenter::Windows(w) => Some(w.present_mode(self.policy, self.tearing)),
            SurfacePresenter::None => None,
        }
    }

    /// The presentation backend currently active.
    pub fn present_backend(&self) -> PresentBackend {
        self.presenter.backend()
    }

    /// The swapchain in use, if there is one.
    pub fn swapchain_info(&self) -> Option<SwapchainInfo> {
        match &self.presenter {
            SurfacePresenter::Vulkan(s) => Some(SwapchainInfo {
                generation: s.generation,
                extent: s.extent,
                format: s.format,
                present_mode: s.present_mode,
                images: s.images.len() as u32,
                backend: PresentBackend::Vulkan,
            }),
            #[cfg(windows)]
            SurfacePresenter::Windows(w) => Some(SwapchainInfo {
                generation: w.generation(),
                extent: w.extent(),
                format: w.format(),
                present_mode: w.present_mode(self.policy, self.tearing),
                images: w.images(),
                backend: w.backend(),
            }),
            SurfacePresenter::None => None,
        }
    }

    pub fn policy(&self) -> PresentPolicy {
        self.policy
    }

    /// Timings of the frame being recorded, complete once it is submitted.
    pub fn timings(&self) -> &FrameTimings {
        &self.timings
    }

    pub fn counters(&self) -> &FrameCounters {
        &self.counters
    }

    /// Display refresh timing reported by `VK_EXT_present_timing` (or Windows
    /// `IPresentationManager` statistics) on the live presenter.
    pub fn display_timing(&self) -> Option<DisplayTiming> {
        match &self.presenter {
            SurfacePresenter::Vulkan(s) => s
                .present_timing
                .as_ref()
                .filter(|pt| pt.timing_ready)
                .map(|pt| pt.display_timing),
            #[cfg(windows)]
            SurfacePresenter::Windows(w) => w.display_timing(),
            SurfacePresenter::None => None,
        }
    }

    /// Whether `VK_EXT_present_timing` (or Windows Composition timing) is active.
    pub fn present_timing_active(&self) -> bool {
        match &self.presenter {
            SurfacePresenter::Vulkan(s) => s.present_timing.is_some(),
            #[cfg(windows)]
            SurfacePresenter::Windows(w) => w.backend() == PresentBackend::Composition,
            SurfacePresenter::None => false,
        }
    }

    /// Whether `VK_AMD_anti_lag` is enabled and usable on this device (unused when
    /// `VK_NV_low_latency2` is also present so two vendor pacers never fight).
    pub fn anti_lag_available(&self) -> bool {
        self.anti_lag_enabled
            && self.gpu.anti_lag_fn.is_some()
            && self.gpu.low_latency2_fn.is_none()
    }

    /// Enables or disables `VK_EXT_present_timing` on swapchains (default: on).
    pub fn set_present_timing_enabled(&mut self, enabled: bool) {
        if enabled != self.present_timing_enabled {
            self.present_timing_enabled = enabled;
            self.stale = true;
        }
    }

    /// Tells the frame loop whether VRR auto-cap is currently active.
    pub fn set_vrr_cap_active(&mut self, active: bool) {
        self.vrr_cap_active = active;
    }

    /// Enables or disables `VK_AMD_anti_lag` (default: on when supported).
    pub fn set_anti_lag_enabled(&mut self, enabled: bool) {
        if enabled != self.anti_lag_enabled {
            self.anti_lag_enabled = enabled;
            if !enabled {
                self.anti_lag_off();
            }
        }
    }

    /// Display-to-display intervals (ns) drained from `VK_EXT_present_timing` this frame.
    pub fn drained_display_intervals(&self) -> &[u64] {
        &self.drained_display_intervals[..self.drained_display_count]
    }

    /// Queue-operations-end to display-visible intervals (ns) drained this frame.
    pub fn drained_queue_to_display(&self) -> &[u64] {
        &self.drained_queue_to_display[..self.drained_q2d_count]
    }

    /// Switches VSync; uses inline `VkSwapchainPresentModeInfoKHR` when the current
    /// swapchain supports the target mode with the same image count, otherwise rebuilds
    /// the swapchain (with `oldSwapchain`, no idle wait) on the next frame.
    pub fn set_policy(&mut self, policy: PresentPolicy) {
        if policy != self.policy {
            let old_default =
                crate::swapchain::default_image_count(self.policy, self.image_ring_ahead());
            let new_default =
                crate::swapchain::default_image_count(policy, self.image_ring_ahead());
            self.policy = policy;
            self.wait_wall.set(WallWaitEstimator::default());
            self.lead = LeadEstimator::default();
            self.last_gpu_end = (0, None);
            self.pacer.reset();
            #[cfg(windows)]
            {
                // Not `image_ring_ahead`: overlap needs an image, not a longer queue.
                let ahead = self.frames_ahead_hint;
                if let SurfacePresenter::Windows(w) = &mut self.presenter {
                    w.update_policy(policy, ahead);
                    return;
                }
            }
            if self.present_mode_override.is_none()
                && (self.min_images.is_some() || old_default == new_default)
            {
                self.change_mode();
            } else {
                self.pending_present_mode = None;
                self.stale = true;
            }
        }
    }

    /// Goes over to the policy's best present mode: within the swapchain where it can take
    /// the mode as it is; else with a new one, whose creation sees what the surface offers.
    fn change_mode(&mut self) {
        #[cfg(windows)]
        if matches!(self.presenter, SurfacePresenter::Windows(_)) {
            return;
        }
        let wanted = self.policy.preference(self.tearing)[0];
        let change = self
            .presenter
            .as_vulkan()
            .map_or(ModeChange::Rebuild, |sc| {
                ModeChange::to(wanted, sc.present_mode, &sc.compatible_modes)
            });
        self.pending_present_mode = match change {
            ModeChange::Inline(mode) => Some(mode),
            ModeChange::None | ModeChange::Rebuild => None,
        };
        self.stale |= change == ModeChange::Rebuild;
    }

    /// Whether, without VSync, a frame is shown the moment it is presented, in the middle
    /// of a refresh (IMMEDIATE; the default), or only whole frames are, the newest at each
    /// refresh (MAILBOX, and FIFO where there is none). The frame rate is not held back
    /// either way where MAILBOX exists. Tearing shows the newest picture soonest, but a
    /// compositor that does not put the window on the screen directly redraws the screen
    /// for every torn frame: KWin 6.8 with NVIDIA took 20 to 70% of the GPU that way in
    /// fullscreen (docs/world-baseline.md, "Fullscreen on KWin"). A present mode forced by
    /// [`Self::set_present_mode_override`] stays.
    pub fn set_tearing(&mut self, tearing: bool) {
        if tearing == self.tearing {
            return;
        }
        self.tearing = tearing;
        if self.present_mode_override.is_some() || self.policy != PresentPolicy::NoVSync {
            return;
        }
        self.change_mode();
    }

    /// See [`Self::set_tearing`].
    pub fn tearing(&self) -> bool {
        self.tearing
    }

    /// Tells the swapchain how many frames ahead the client intends to keep in flight under
    /// `NoVSync` so it can size the image ring to avoid `vkAcquireNextImageKHR` stalls.
    pub fn set_frames_ahead_hint(&mut self, frames_ahead: u64) {
        if frames_ahead != self.frames_ahead_hint {
            let old_default =
                crate::swapchain::default_image_count(self.policy, self.image_ring_ahead());
            self.frames_ahead_hint = frames_ahead;
            let new_default =
                crate::swapchain::default_image_count(self.policy, self.image_ring_ahead());
            self.wait_wall.set(WallWaitEstimator::default());
            if self.min_images.is_none() && old_default != new_default {
                self.stale = true;
            }
        }
    }

    /// Whether, without VSync, the main thread records a frame while the GPU still draws
    /// the one before, and submits it when that one is done (on by default). A frame then
    /// takes the longer of the two times instead of their sum, and its input is no older
    /// when it is shown: [`Self::wait_for_gpu`] lets the frame start only as long before the
    /// GPU's expected end as the main thread has lately needed, and nothing is queued behind
    /// a frame the GPU has not finished. Off: the frame starts when the GPU is done.
    pub fn set_overlap(&mut self, on: bool) {
        if on != self.overlap {
            let old_default =
                crate::swapchain::default_image_count(self.policy, self.image_ring_ahead());
            self.overlap = on;
            let new_default =
                crate::swapchain::default_image_count(self.policy, self.image_ring_ahead());
            self.wait_wall.set(WallWaitEstimator::default());
            self.lead = LeadEstimator::default();
            self.beyond_gpu = WallWaitEstimator::default();
            self.last_gpu_end = (0, None);
            self.pacer.reset();
            self.released = None;
            if self.min_images.is_none() && old_default != new_default {
                self.stale = true;
            }
        }
    }

    /// Whether frames overlap ([`Self::set_overlap`]).
    pub fn overlap(&self) -> bool {
        self.overlap
    }

    /// How overlapping frames are handed to the GPU (by default what suits the driver:
    /// [`Handover::for_driver_and_backend`]). Calling this locks the handover and disables
    /// adaptive handover switching.
    pub fn set_handover(&mut self, handover: Handover) {
        self.handover_locked = true;
        if handover != self.handover {
            self.handover = handover;
            self.wait_wall.set(WallWaitEstimator::default());
            self.beyond_gpu = WallWaitEstimator::default();
            self.last_gpu_end = (0, None);
            self.pacer.reset();
        }
    }

    /// Whether frames start further apart where the display path takes fewer than the GPU
    /// draws, so that they don't wait there with their input already sampled (on by default;
    /// it acts only without VSync, on a discrete GPU, under [`Handover::BeforeEnd`]).
    pub fn set_pacing(&mut self, on: bool) {
        self.pacing = on;
        self.pacer.reset();
    }

    pub fn handover(&self) -> Handover {
        self.handover
    }

    /// The frames the image ring is sized for: an overlapping frame has its image while
    /// the one before is drawn, as a frame ahead has.
    fn image_ring_ahead(&self) -> u64 {
        self.frames_ahead_hint.max(u64::from(self.overlap))
    }

    /// Overrides the minimum swapchain image count requested (clamped to surface caps).
    pub fn set_swapchain_images(&mut self, min_images: Option<u32>) {
        if min_images != self.min_images {
            self.min_images = min_images;
            self.stale = true;
        }
    }

    /// Overrides the Vulkan present mode when the surface supports it.
    pub fn set_present_mode_override(&mut self, mode: Option<vk::PresentModeKHR>) {
        if mode != self.present_mode_override {
            self.present_mode_override = mode;
            self.stale = true;
        }
    }

    /// Records a new drawable size; the swapchain is rebuilt at most once per frame, when
    /// the next frame is prepared, however many resize events arrive.
    pub fn resize(&mut self, pixel_size: (u32, u32)) {
        if pixel_size != self.pixel_size {
            self.pixel_size = pixel_size;
            self.stale = true;
        }
    }

    /// Updates whether the window is fullscreen. Under `PresentBackendChoice::Auto` on
    /// Intel's Windows driver, toggling between windowed/maximised (`WinDxgi` Independent
    /// Flip) and fullscreen (zero-copy `Vulkan` WSI `Hardware: Legacy Flip`) marks the
    /// presenter stale so the next [`Self::prepare`] switches cleanly.
    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if fullscreen == self.fullscreen {
            return;
        }
        self.fullscreen = fullscreen;
        #[cfg(windows)]
        if self.backend_choice == PresentBackendChoice::Auto && self.window_hwnd.is_some() {
            let want_win = use_windows_presenter(
                self.backend_choice,
                self.gpu.caps().driver_id,
                self.fullscreen,
                self.gpu.pretend_srgb != PretendSrgb::Never
                    || self.present_mode_override.is_some()
                    || self.min_images.is_some(),
            );
            let is_win = matches!(self.presenter, SurfacePresenter::Windows(_));
            if want_win != is_win {
                self.stale = true;
            }
        }
    }

    /// Has the swapchain rebuilt when the next frame is prepared although nothing changed
    /// (development: to exercise recreation).
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Enables `TRANSFER_SRC` on swapchain images so frames can be copied out for
    /// screenshots or colour-check readbacks. If the current swapchain was created without
    /// `TRANSFER_SRC`, marks it stale so the next [`Self::prepare`] recreates it once.
    pub fn enable_screenshot_usage(&mut self) {
        if !self.screenshot_usage {
            self.screenshot_usage = true;
            let not_readable = match &self.presenter {
                SurfacePresenter::Vulkan(sc) => !sc.readable,
                #[cfg(windows)]
                SurfacePresenter::Windows(w) => !w.readable(),
                SurfacePresenter::None => false,
            };
            if not_readable {
                self.stale = true;
            }
        }
    }

    /// How long the acquires from now on may block: `timeout` each ([`ACQUIRE_TIMEOUT`] at
    /// most, and by default), and not past `deadline` if there is one. Past the deadline an
    /// acquire only takes an image that is free.
    pub fn set_acquire_limit(&mut self, timeout: Duration, deadline: Option<Instant>) {
        self.acquire_timeout = timeout.min(ACQUIRE_TIMEOUT);
        self.acquire_deadline = deadline;
    }

    /// Number of the last frame the GPU has finished.
    pub fn completed(&self) -> Result<u64, Error> {
        let known = self.known_completed.get();
        if known >= self.submitted_frame {
            return Ok(known);
        }
        // SAFETY: live timeline semaphore.
        let value = unsafe { self.gpu.device.get_semaphore_counter_value(self.timeline) }
            .ctx("vkGetSemaphoreCounterValue")?;
        if value > known {
            self.known_completed.set(value);
        }
        Ok(value)
    }

    /// Pre-warms the next frame-in-flight slot (`(self.frame + 1) % MAX_FRAMES_IN_FLIGHT`)
    /// if its previous GPU submission is already proven complete (`<= known_completed`).
    ///
    /// Called at the start of [`Self::wait_for_gpu`] so timestamp readback, present fence
    /// reaping, `vkResetCommandPool`, `vkBeginCommandBuffer`, and host `vkResetQueryPool`
    /// overlap with the current frame's GPU execution instead of sitting on the post-wait
    /// critical path in [`Self::begin`]. No-ops when a frame is currently recording or the
    /// next slot is still in flight (e.g. `frames_ahead >= 1`).
    pub fn prepare_next_slot(&mut self) -> Result<(), Error> {
        if self.recording {
            return Ok(());
        }
        let next_frame = self.frame + 1;
        let slot_index = (next_frame % MAX_FRAMES_IN_FLIGHT as u64) as usize;
        if self.slots[slot_index].prepared {
            return Ok(());
        }
        let previous = self.slots[slot_index].frame;
        if previous > self.known_completed.get() {
            return Ok(());
        }
        let gpu_time = self.read_timestamps_and_zones(slot_index);
        if let Some(t) = gpu_time {
            self.last_gpu = Duration::from_nanos(t.nanos);
            self.gpu_recent.record(self.last_gpu);
        }
        #[cfg(feature = "tracy")]
        self.upload_zones(slot_index);

        let reap_started = Instant::now();
        self.reap()?;
        let reap_ns = reap_started.elapsed().as_nanos() as u64;

        let gpu = &self.gpu;
        let d = &gpu.device;
        let host_query_reset = gpu.caps().optional.host_query_reset;
        #[cfg(feature = "tracy")]
        let tracy_on = self.tracy.is_some();
        #[cfg(not(feature = "tracy"))]
        let tracy_on = false;
        let want_all_queries = (self.zone_stats.is_some() && self.zone_collecting) || tracy_on;

        let slot = &mut self.slots[slot_index];
        slot.timed = false;
        slot.pending_gpu_time = gpu_time;
        let cmd = slot.cmd;
        // SAFETY: `previous <= known_completed`, so this slot's previous submission has
        // finished on the GPU and nothing references its command pool, buffer, or queries.
        let (reset_pool_ns, prepared_queries) = unsafe {
            let reset_started = Instant::now();
            d.reset_command_pool(slot.pool, vk::CommandPoolResetFlags::empty())
                .ctx("vkResetCommandPool")?;
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            d.begin_command_buffer(cmd, &begin)
                .ctx("vkBeginCommandBuffer")?;
            let reset_pool_ns = reset_started.elapsed().as_nanos() as u64;
            let mut prepared_queries = 0u32;
            if !slot.query_pool.is_null() && host_query_reset {
                let reset_count = if want_all_queries {
                    QUERIES_PER_SLOT
                } else {
                    (2 + 2 * slot.stat_zones).min(QUERIES_PER_SLOT)
                };
                d.reset_query_pool(slot.query_pool, 0, reset_count);
                gpu.cmd_write_timestamp2(
                    cmd,
                    vk::PipelineStageFlags2::TOP_OF_PIPE,
                    slot.query_pool,
                    0,
                );
                prepared_queries = reset_count;
            }
            (reset_pool_ns, prepared_queries)
        };
        slot.timed = prepared_queries > 0;
        slot.prepared_reap_ns = reap_ns;
        slot.prepared_reset_pool_ns = reset_pool_ns;
        slot.prepared_queries = prepared_queries;
        slot.prepared = true;
        Ok(())
    }

    /// Blocks until at most `frames_ahead` submitted frames are unfinished on the GPU. The
    /// client calls this *before* sampling input: `0` holds the next frame until the GPU
    /// has finished the previous one, so a GPU-bound game never queues stale input.
    pub fn wait_for_gpu(&mut self, frames_ahead: u64) -> Result<(), Error> {
        profiling::scope!("wait_for_gpu");
        self.prepare_next_slot()?;
        // Under FIFO VSync, pace against the presentation engine rather than GPU
        // completion alone so input is sampled just after a previous frame begins
        // scanout instead of filling the swapchain queue with stale frames and stalling
        // later in vkAcquireNextImageKHR.
        if self.policy == PresentPolicy::VSync && !self.stale {
            match &mut self.presenter {
                SurfacePresenter::Vulkan(sc) if sc.present_mode == vk::PresentModeKHR::FIFO => {
                    // Allow `frames_ahead + 1` presents in flight: on composited desktops
                    // (Wayland/DWM), `vkWaitForPresent[2]KHR` wakes once the frame has scanned out
                    // rather than when it was latched, so waiting on `present_id - frames_ahead`
                    // leaves no compositor latch margin and drops to half refresh rate.
                    let target_id = self.present_id.saturating_sub(frames_ahead + 1);
                    if target_id > self.known_presented.get() {
                        let nanos =
                            u64::try_from(PRESENT_WAIT_TIMEOUT.as_nanos()).unwrap_or(u64::MAX);
                        if sc.present_wait2
                            && let Some(pw2) = &self.gpu.present_wait2_fn
                        {
                            profiling::scope!("wait_for_present2");
                            let info = vk::PresentWait2InfoKHR::default()
                                .present_id(target_id)
                                .timeout(nanos);
                            // SAFETY: `sc.raw` was created with `PRESENT_ID_2 | PRESENT_WAIT_2`,
                            // `target_id` was submitted on `sc.raw`, and both features are enabled.
                            match unsafe { pw2.wait_for_present2(sc.raw, &info) } {
                                Ok(()) => self.known_presented.set(target_id),
                                Err(
                                    vk::Result::TIMEOUT
                                    | vk::Result::ERROR_OUT_OF_DATE_KHR
                                    | vk::Result::ERROR_SURFACE_LOST_KHR,
                                ) => {}
                                Err(e) => return Err(e).ctx("vkWaitForPresent2KHR"),
                            }
                        } else if !sc.present_id2
                            && let Some(pw) = &self.gpu.present_wait_fn
                        {
                            profiling::scope!("wait_for_present");
                            // SAFETY: `sc.raw` is the live non-retired swapchain, `target_id` was
                            // submitted in a prior successful `vkQueuePresentKHR` with
                            // `VkPresentIdKHR` on `sc.raw`, and both features are enabled.
                            match unsafe { pw.wait_for_present(sc.raw, target_id, nanos) } {
                                Ok(()) => self.known_presented.set(target_id),
                                Err(
                                    vk::Result::TIMEOUT
                                    | vk::Result::ERROR_OUT_OF_DATE_KHR
                                    | vk::Result::ERROR_SURFACE_LOST_KHR,
                                ) => {}
                                Err(e) => return Err(e).ctx("vkWaitForPresentKHR"),
                            }
                        }
                    }
                }
                #[cfg(windows)]
                SurfacePresenter::Windows(w) => {
                    profiling::scope!("win_wait_for_present");
                    w.wait_for_present(frames_ahead, PRESENT_WAIT_TIMEOUT);
                }
                _ => {}
            }
        }
        self.drain_present_timing();
        if self.overlap && frames_ahead == 0 && self.policy == PresentPolicy::NoVSync {
            match self.handover {
                Handover::AfterEnd => self.wait_to_start()?,
                Handover::BeforeEnd(ahead) => {
                    self.wait_to_start_queued(ahead)?;
                    self.wait_for_pace();
                }
            }
            self.anti_lag_input();
            self.released = Some(Instant::now());
            return Ok(());
        }
        self.released = None;
        let target = self.frame.saturating_sub(frames_ahead);
        let wait_res = if target == 0 || self.gpu_spin.is_zero() {
            self.wait_timeline(target)
        } else {
            self.wait_for_gpu_spun(target)
        };
        wait_res?;
        self.anti_lag_input();
        Ok(())
    }

    /// Whether frames are held apart where the display path takes fewer than the GPU draws
    /// ([`crate::pace`]): only on a discrete GPU, whose frames may have to reach a panel on
    /// another one, and where frames are queued behind each other.
    fn paces(&self) -> bool {
        self.pacing
            && self.overlap
            && self.policy == PresentPolicy::NoVSync
            && matches!(self.handover, Handover::BeforeEnd(_))
            && self.gpu.caps().device_type == vk::PhysicalDeviceType::DISCRETE_GPU
    }

    /// Waits until the display path is expected to take another frame ([`Pacer`]).
    fn wait_for_pace(&mut self) {
        if !self.paces() {
            return;
        }
        let mut first = true;
        while let Some(left) = self
            .pacer
            .next_start()
            .and_then(|at| at.checked_duration_since(Instant::now()))
            .filter(|left| !left.is_zero())
        {
            if self.sleep_before_start(left, std::mem::take(&mut first)) {
                if self.gpu_spin.is_zero() {
                    break;
                }
                continue;
            }
            for _ in 0..64 {
                std::hint::spin_loop();
            }
        }
        self.pacer.start(Instant::now());
    }

    /// With overlapping frames ([`Self::set_overlap`]): waits until the main thread should
    /// start the next frame, which is its recent time for one ([`LeadEstimator`]) before the
    /// GPU is expected to finish the last frame submitted, or at once when the GPU already
    /// has. The frame is then ready about when the GPU is free, and [`Self::submit`] holds
    /// it for what is left.
    fn wait_to_start(&mut self) -> Result<(), Error> {
        let target = self.frame;
        if target == 0 {
            return Ok(());
        }
        let slot = &self.slots[(target % MAX_FRAMES_IN_FLIGHT as u64) as usize];
        let sub = (slot.frame == target).then_some(slot.submitted).flatten();
        if self.completed()? >= target {
            // Done already: it took no longer than from its submit to now.
            if let Some(sub) = sub
                && self.seen_done.get().0 != target
            {
                self.seen_done.set((target, sub.elapsed(), false));
            }
            return Ok(());
        }
        let Some(sub) = sub else {
            return self.wait_timeline(target);
        };
        let record_wall = |watched: bool| {
            let wall = sub.elapsed();
            let mut est = self.wait_wall.get();
            est.record(wall);
            self.wait_wall.set(est);
            if watched {
                self.seen_done.set((target, wall, true));
            }
        };
        let is_igpu = self.gpu.caps().device_type == vk::PhysicalDeviceType::INTEGRATED_GPU;
        // Whether the look before this one found the frame unfinished: only then is the
        // moment it is found done the moment it ended. After a sleep it is not, and a time
        // taken then would say the GPU needs longer than it does ([`Self::seen_done`]).
        let mut watched = true;
        let mut first = true;
        // The frame before took `last_gpu` on the GPU (read back just now), and this one
        // will take about as long, after the time a frame needs to start there.
        let end = sub + self.last_gpu + self.beyond_gpu.estimate();
        let start = start_before(end, self.lead.estimate(), sub);
        loop {
            let Some(left) = start
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
            else {
                // The GPU is still drawing: the frame recorded now is ready as it ends.
                return Ok(());
            };
            // Sleep through what is long, the core kept awake for the last of it: by the
            // clock, not on the semaphore, whose timeout Mesa counts in scheduler ticks (a
            // 0.4 ms wait came back when the frame was done, 1.3 ms later). Seeing the GPU
            // finish after it means the start came late: it is idle from now on, and the
            // time it took corrects the next start.
            if self.sleep_before_start(left, std::mem::take(&mut first)) {
                if self.gpu_spin.is_zero() {
                    return Ok(());
                }
                watched = false;
                continue;
            }
            self.wait_polls.set(self.wait_polls.get().wrapping_add(1));
            if self.completed()? >= target {
                record_wall(watched);
                return Ok(());
            }
            watched = true;
            if is_igpu {
                let backoff_end = Instant::now() + IGPU_POLL_IOCTL_BACKOFF;
                while Instant::now() < backoff_end {
                    std::hint::spin_loop();
                }
            } else {
                for _ in 0..64 {
                    std::hint::spin_loop();
                }
            }
        }
    }

    /// Sleeps through what is long of the `left` until a frame's start, less the margin for
    /// polling and for how late the system wakes the thread ([`SleepLate`]). `false`: there
    /// was too little left to sleep.
    fn sleep_before_start(&self, left: Duration, first: bool) -> bool {
        if self.gpu_spin.is_zero() {
            std::thread::sleep(left);
            return true;
        }
        let mut late = self.sleep_late.get();
        let asked = late.sleep(left, self.gpu_spin, first);
        if let Some(asked) = asked {
            let from = Instant::now();
            std::thread::sleep(asked);
            late.record(asked, from.elapsed());
        }
        self.sleep_late.set(late);
        asked.is_some()
    }

    /// [`Self::wait_to_start`] for [`Handover::BeforeEnd`]: the last frame submitted waits
    /// behind the one before it or is being drawn, and the next one is to be ready `ahead`
    /// before it ends. The frame before must be done first, for its slot.
    fn wait_to_start_queued(&mut self, ahead: Duration) -> Result<(), Error> {
        let target = self.frame;
        if target == 0 {
            return Ok(());
        }
        let before = target - 1;
        let mut before_done = None;
        if self.completed()? < before {
            if self.gpu_spin.is_zero() {
                self.wait_timeline(before)?;
            } else {
                self.wait_for_gpu_spun(before)?;
            }
            before_done = Some(Instant::now());
        }
        // `before` is now proven complete: prepare its slot and read its fresh GPU
        // timestamps + `last_gpu_end` before estimating when `target` finishes.
        self.prepare_next_slot()?;
        if self.completed()? >= target {
            return Ok(());
        }
        let est_end = (self.last_gpu_end.0 == before)
            .then_some(self.last_gpu_end.1)
            .flatten();
        let before_end = resolve_before_end(before_done, est_end);
        if let Some(end) = before_end
            && self.last_gpu_end.0 == before
        {
            self.last_gpu_end.1 = Some(end);
        }
        let slot = &self.slots[(target % MAX_FRAMES_IN_FLIGHT as u64) as usize];
        let Some(sub) = (slot.frame == target).then_some(slot.submitted).flatten() else {
            return Ok(());
        };
        // It started when the frame before ended, or when it was submitted if that was
        // later (then on an idle GPU, and later than this says: the next start is early).
        let began = before_end.map_or(sub, |end| end.max(sub));
        let end = began + QUEUED_START + self.gpu_recent.estimate();
        let start = start_before(end, self.lead.estimate() + ahead, sub);
        let mut first = true;
        let is_igpu = self.gpu.caps().device_type == vk::PhysicalDeviceType::INTEGRATED_GPU;
        loop {
            let Some(left) = start
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
            else {
                return Ok(());
            };
            if self.sleep_before_start(left, std::mem::take(&mut first)) {
                if self.gpu_spin.is_zero() {
                    return Ok(());
                }
                continue;
            }
            self.wait_polls.set(self.wait_polls.get().wrapping_add(1));
            if self.completed()? >= target {
                return Ok(());
            }
            if is_igpu {
                let backoff_end = Instant::now() + IGPU_POLL_IOCTL_BACKOFF;
                while Instant::now() < backoff_end {
                    std::hint::spin_loop();
                }
            } else {
                for _ in 0..64 {
                    std::hint::spin_loop();
                }
            }
        }
    }

    /// With overlapping frames: holds the frame that is ready to submit until the GPU has
    /// finished the one before, and [`SUBMIT_SETTLE`] longer (for [`Handover::AfterEnd`]).
    /// Under [`Handover::BeforeEnd`], returns `Some(released)` so [`Self::submit`] records
    /// `lead` *after* `vkQueueSubmit2` completes (including driver submission latency, which
    /// is 150-300 µs on Windows Intel WDDM).
    fn hold_for_previous(&mut self, number: u64) -> Result<Option<Instant>, Error> {
        let Some(released) = self.released.take() else {
            return Ok(None);
        };
        if matches!(self.handover, Handover::BeforeEnd(_)) {
            return Ok(Some(released));
        }
        let ready = Instant::now();
        self.lead.record(ready.saturating_duration_since(released));
        let previous = number.saturating_sub(1);
        if previous == 0 {
            return Ok(None);
        }
        if self.completed()? >= previous {
            // Done already, but when? If by the estimate it has only just ended, the
            // submit waits out the rest of the settling time as well.
            let slot = &self.slots[(previous % MAX_FRAMES_IN_FLIGHT as u64) as usize];
            if let Some(sub) = (slot.frame == previous).then_some(slot.submitted).flatten() {
                if self.seen_done.get().0 != previous {
                    self.seen_done
                        .set((previous, ready.saturating_duration_since(sub), false));
                }
                let settled = sub + self.last_gpu + self.beyond_gpu.estimate() + SUBMIT_SETTLE;
                if settled.saturating_duration_since(ready) <= SUBMIT_SETTLE {
                    while Instant::now() < settled {
                        std::hint::spin_loop();
                    }
                    self.timings.hold_ns = ready.elapsed().as_nanos() as u64;
                }
            }
            return Ok(None);
        }
        if self.gpu_spin.is_zero() {
            self.wait_timeline(previous)?;
        } else {
            self.wait_for_gpu_spun(previous)?;
        }
        let done = Instant::now();
        while done.elapsed() < SUBMIT_SETTLE {
            std::hint::spin_loop();
        }
        self.timings.hold_ns = ready.elapsed().as_nanos() as u64;
        Ok(None)
    }

    fn wait_for_gpu_spun(&mut self, target: u64) -> Result<(), Error> {
        let slot = &self.slots[(target % MAX_FRAMES_IN_FLIGHT as u64) as usize];
        let submitted = (slot.frame == target).then_some(slot.submitted).flatten();
        // `watched`: the look before found the frame unfinished, so this is when it ended.
        // A blocking wait comes back some time after that (the thread has to wake; on Mesa
        // at the next scheduler tick), which is no measure of the frame.
        let record_wall = |submitted: Option<Instant>, watched: bool| {
            if let Some(sub) = submitted {
                let wall = sub.elapsed();
                let mut est = self.wait_wall.get();
                est.record(wall);
                self.wait_wall.set(est);
                if watched {
                    self.seen_done.set((target, wall, true));
                }
            }
        };
        if self.completed()? >= target {
            // Done before the first look: when is not known, so it is no measure of how
            // long the frame took past its GPU time.
            if let Some(sub) = submitted {
                let mut est = self.wait_wall.get();
                est.record(sub.elapsed());
                self.wait_wall.set(est);
            }
            return Ok(());
        }
        let is_igpu = self.gpu.caps().device_type == vk::PhysicalDeviceType::INTEGRATED_GPU;
        // Sleep through what the GPU + compositor queue should still take, minus the spin
        // margin: waking from sleep takes the core out of idle, while spinning too early
        // hammers `vkGetSemaphoreCounterValue` ioctls on shared iGPUs.
        let est = self.wait_wall.get();
        let wall_est = if is_igpu {
            est.estimate_igpu()
        } else {
            est.estimate()
        };
        let expected = self.last_gpu.max(wall_est);
        if let Some(sub) = submitted
            && let Some(left) = (sub + expected).checked_duration_since(Instant::now())
        {
            let mut late = self.timeline_late.get();
            let sleep = late.sleep_before_spin(left, self.gpu_spin);
            self.timeline_late.set(late);
            if let Some(asked) = sleep {
                let from = Instant::now();
                let signaled = self.wait_timeline_for(target, asked)?;
                let slept = from.elapsed();
                if !signaled || slept > asked {
                    let mut late = self.timeline_late.get();
                    late.record(asked, slept);
                    self.timeline_late.set(late);
                }
                if signaled {
                    record_wall(submitted, false);
                    return Ok(());
                }
            }
        }
        // Then poll, the core kept awake, until the frame is done; a frame much later than
        // expected falls back to a blocking wait instead of burning CPU/driver ioctls.
        let poll_cap = if is_igpu {
            self.gpu_spin.saturating_mul(2).max(INTEGRATED_GPU_POLL)
        } else {
            DISCRETE_GPU_POLL
        };
        let polling = Instant::now();
        loop {
            self.wait_polls.set(self.wait_polls.get().wrapping_add(1));
            if self.completed()? >= target {
                record_wall(submitted, true);
                return Ok(());
            }
            let elapsed = polling.elapsed();
            if elapsed >= poll_cap {
                self.wait_fallbacks
                    .set(self.wait_fallbacks.get().wrapping_add(1));
                let res = self.wait_timeline(target);
                if res.is_ok() {
                    record_wall(submitted, false);
                }
                return res;
            }
            if is_igpu {
                // Spin locally for a short backoff before issuing the next iGPU syncobj ioctl.
                let backoff_end = Instant::now() + IGPU_POLL_IOCTL_BACKOFF;
                while Instant::now() < backoff_end {
                    std::hint::spin_loop();
                }
            } else {
                // Two-stage adaptive backoff on discrete GPUs: short spin during normal
                // sub-millisecond frames, wider spin during longer PRIME/compositor stalls.
                let spins = if elapsed < self.gpu_spin { 64 } else { 256 };
                for _ in 0..spins {
                    std::hint::spin_loop();
                }
            }
        }
    }

    fn anti_lag_input(&mut self) {
        if !self.anti_lag_available() || self.presenter.as_vulkan().is_none() {
            return;
        }
        let Some(al) = &self.gpu.anti_lag_fn else {
            return;
        };
        self.anti_lag_frame += 1;
        let pinfo = vk::AntiLagPresentationInfoAMD::default()
            .stage(vk::AntiLagStageAMD::INPUT)
            .frame_index(self.anti_lag_frame);
        let data = vk::AntiLagDataAMD::default()
            .mode(vk::AntiLagModeAMD::ON)
            .max_fps(0)
            .presentation_info(&pinfo);
        // SAFETY: `VK_AMD_anti_lag` and its `antiLag` feature are enabled on `self.gpu`.
        unsafe { al.anti_lag_update(&data) };
        self.anti_lag_active = true;
        self.anti_lag_pending = Some(self.anti_lag_frame);
    }

    fn anti_lag_off(&mut self) {
        if !self.anti_lag_active {
            return;
        }
        if let Some(al) = &self.gpu.anti_lag_fn {
            let data = vk::AntiLagDataAMD::default()
                .mode(vk::AntiLagModeAMD::OFF)
                .max_fps(0);
            // SAFETY: `VK_AMD_anti_lag` and its `antiLag` feature are enabled on `self.gpu`.
            unsafe { al.anti_lag_update(&data) };
        }
        self.anti_lag_active = false;
        self.anti_lag_pending = None;
    }

    /// Drains completed `VK_EXT_present_timing` (or Windows Composition) feedback for the
    /// live presenter with zero heap allocation, updating live refresh/VRR properties and
    /// missed-refresh counters.
    fn drain_present_timing(&mut self) {
        self.drained_display_count = 0;
        self.drained_q2d_count = 0;
        #[cfg(windows)]
        if let SurfacePresenter::Windows(w) = &mut self.presenter {
            w.drain_present_timing(
                self.policy,
                self.vrr_cap_active,
                &mut self.drained_display_intervals,
                &mut self.drained_display_count,
                &mut self.counters.present_timing_samples,
                &mut self.counters.missed_refreshes,
            );
            return;
        }
        let Some(pt_fn) = &self.gpu.present_timing_fn else {
            return;
        };
        let Some(sc) = self.presenter.as_vulkan_mut() else {
            return;
        };
        let Some(pt) = &mut sc.present_timing else {
            return;
        };
        if !pt.timing_ready && self.drawn_frame > 0 {
            pt.refresh_timing_properties(&self.gpu, sc.raw);
        }
        if pt.in_flight == 0 {
            return;
        }
        const MAX_BATCH: usize = 8;
        const MAX_STAGES: usize = 4;
        let mut stages = [[vk::PresentStageTimeEXT::default(); MAX_STAGES]; MAX_BATCH];
        let mut entries = [vk::PastPresentationTimingEXT::default(); MAX_BATCH];
        for i in 0..MAX_BATCH {
            entries[i].present_stage_count = MAX_STAGES as u32;
            entries[i].p_present_stages = stages[i].as_mut_ptr();
        }
        let info = vk::PastPresentationTimingInfoEXT::default().swapchain(sc.raw);
        let mut props = vk::PastPresentationTimingPropertiesEXT {
            presentation_timing_count: MAX_BATCH as u32,
            p_presentation_timings: entries.as_mut_ptr(),
            ..vk::PastPresentationTimingPropertiesEXT::default()
        };
        // SAFETY: `sc.raw` was created with `PRESENT_TIMING_EXT`, `entries` and `stages`
        // stay live for the duration of the call, and every entry's `present_stage_count`
        // (`MAX_STAGES == 4`) is at least the maximum possible number of stage flags.
        let res = unsafe {
            (pt_fn.fp().get_past_presentation_timing_ext)(pt_fn.device(), &info, &mut props)
        };
        if res != vk::Result::SUCCESS && res != vk::Result::INCOMPLETE {
            return;
        }
        if props.timing_properties_counter != pt.timing_properties_counter || !pt.timing_ready {
            pt.refresh_timing_properties(&self.gpu, sc.raw);
        }
        if props.time_domains_counter != pt.time_domains_counter {
            pt.refresh_time_domains(&self.gpu, sc.raw);
        }
        let count = (props.presentation_timing_count as usize).min(MAX_BATCH);
        let fixed_refresh_ns = if self.policy == PresentPolicy::VSync
            && sc.present_mode == vk::PresentModeKHR::FIFO
            && !self.vrr_cap_active
            && pt.timing_ready
            && !pt.display_timing.vrr
            && pt.display_timing.refresh_duration_ns > 0
        {
            Some(pt.display_timing.refresh_duration_ns)
        } else {
            None
        };
        for i in 0..count {
            let entry = &entries[i];
            if entry.report_complete == vk::TRUE {
                pt.in_flight = pt.in_flight.saturating_sub(1);
                self.counters.present_timing_samples += 1;
            }
            let n_stages = (entry.present_stage_count as usize).min(MAX_STAGES);
            let (display_ns, queue_end_ns) = extract_stage_times(&stages[i][..n_stages]);
            // Guard against bogus deltas from driver sentinels or clock jumps (10 s cap).
            const MAX_PLAUSIBLE_NS: u64 = 10_000_000_000;
            if let Some(disp) = display_ns {
                if entry.time_domain_id == pt.last_time_domain_id
                    && let Some(prev) = pt.last_display_time_ns
                    && disp > prev
                {
                    let delta = disp - prev;
                    if delta <= MAX_PLAUSIBLE_NS {
                        if self.drained_display_count < self.drained_display_intervals.len() {
                            self.drained_display_intervals[self.drained_display_count] = delta;
                            self.drained_display_count += 1;
                        }
                        if let Some(refresh_ns) = fixed_refresh_ns {
                            self.counters.missed_refreshes +=
                                missed_refresh_count(delta, refresh_ns);
                        }
                    }
                }
                pt.last_display_time_ns = Some(disp);
                pt.last_time_domain_id = entry.time_domain_id;
                // Cross-stage differences are only meaningful when all stages share a clock
                // domain (not `PRESENT_STAGE_LOCAL_EXT`, where each stage has its own origin).
                if entry.time_domain != vk::TimeDomainKHR::PRESENT_STAGE_LOCAL_EXT
                    && let Some(qend) = queue_end_ns
                    && disp >= qend
                    && disp - qend <= MAX_PLAUSIBLE_NS
                    && self.drained_q2d_count < self.drained_queue_to_display.len()
                {
                    self.drained_queue_to_display[self.drained_q2d_count] = disp - qend;
                    self.drained_q2d_count += 1;
                }
            }
        }
    }

    /// How long before the GPU is expected to finish [`Self::wait_for_gpu`] stops sleeping
    /// and polls instead ([`DEFAULT_GPU_SPIN`] unless set); zero: it sleeps until woken.
    pub fn set_gpu_spin(&mut self, margin: Duration) {
        self.gpu_spin = margin;
    }

    /// Waits at most `timeout` for the timeline to reach `value`; whether it did.
    fn wait_timeline_for(&self, value: u64, timeout: Duration) -> Result<bool, Error> {
        if value <= self.known_completed.get() {
            return Ok(true);
        }
        let semaphores = [self.timeline];
        let values = [value];
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        let nanos = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
        // SAFETY: live timeline semaphore; every waited value has been submitted.
        match unsafe { self.gpu.device.wait_semaphores(&info, nanos) } {
            Ok(()) => {
                self.known_completed
                    .set(self.known_completed.get().max(value));
                Ok(true)
            }
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(e).ctx("vkWaitSemaphores"),
        }
    }

    fn wait_timeline(&self, value: u64) -> Result<(), Error> {
        if value <= self.known_completed.get() {
            return Ok(());
        }
        let semaphores = [self.timeline];
        let values = [value];
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: live timeline semaphore; every waited value has been submitted.
        unsafe { self.gpu.device.wait_semaphores(&info, u64::MAX) }.ctx("vkWaitSemaphores")?;
        self.known_completed
            .set(self.known_completed.get().max(value));
        Ok(())
    }

    /// Starts recording the next frame. Waits until its slot's previous frame is done
    /// (normally already true after [`Self::wait_for_gpu`]) and returns that frame's GPU time.
    pub fn begin(&mut self) -> Result<(FrameCtx, Option<GpuTime>), Error> {
        profiling::scope!("begin_frame");
        self.frame += 1;
        let number = self.frame;
        self.gpu.newest_frame.store(number, Ordering::Relaxed);
        let slot_index = (number % MAX_FRAMES_IN_FLIGHT as u64) as usize;
        let was_prepared = self.slots[slot_index].prepared;
        let (gpu_time, prepared_queries) = if was_prepared {
            let slot = &mut self.slots[slot_index];
            slot.prepared = false;
            let prepared_queries = slot.prepared_queries;
            slot.prepared_queries = 0;
            let gpu_time = slot.pending_gpu_time.take();
            let reap_ns = slot.prepared_reap_ns;
            let reset_pool_ns = slot.prepared_reset_pool_ns;
            self.counters.wait_polls = self.wait_polls.get();
            self.counters.wait_fallbacks = self.wait_fallbacks.get();
            self.timings = FrameTimings {
                frame: number,
                begin_wait_ns: 0,
                reap_ns,
                reset_pool_ns,
                swapchains: self.counters.swapchains,
                ..FrameTimings::default()
            };
            (gpu_time, prepared_queries)
        } else {
            let previous = self.slots[slot_index].frame;
            let waited = Instant::now();
            self.wait_timeline(previous)?;
            self.counters.wait_polls = self.wait_polls.get();
            self.counters.wait_fallbacks = self.wait_fallbacks.get();
            self.timings = FrameTimings {
                frame: number,
                begin_wait_ns: waited.elapsed().as_nanos() as u64,
                swapchains: self.counters.swapchains,
                ..FrameTimings::default()
            };
            let gpu_time = self.read_timestamps_and_zones(slot_index);
            if let Some(t) = gpu_time {
                self.last_gpu = Duration::from_nanos(t.nanos);
                self.gpu_recent.record(self.last_gpu);
            }
            #[cfg(feature = "tracy")]
            self.upload_zones(slot_index);
            let reap_started = Instant::now();
            self.reap()?;
            self.timings.reap_ns = reap_started.elapsed().as_nanos() as u64;
            (gpu_time, 0)
        };
        // SAFETY: the timeline said these frames have finished.
        unsafe { self.gpu.destroy_retired(self.known_completed.get()) };

        let d = &self.gpu.device;
        let host_query_reset = self.gpu.caps().optional.host_query_reset;
        let slot = &mut self.slots[slot_index];
        slot.frame = number;
        let cmd = slot.cmd;
        // SAFETY: the slot's previous submission has completed (proven before
        // `prepare_next_slot` or waited above).
        unsafe {
            if !was_prepared {
                let reset_started = Instant::now();
                d.reset_command_pool(slot.pool, vk::CommandPoolResetFlags::empty())
                    .ctx("vkResetCommandPool")?;
                let begin = vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
                d.begin_command_buffer(cmd, &begin)
                    .ctx("vkBeginCommandBuffer")?;
                self.timings.reset_pool_ns = reset_started.elapsed().as_nanos() as u64;
            }
            slot.stat_zones = 0;
            slot.stat_collect = self.zone_stats.is_some() && self.zone_collecting;
            #[cfg(feature = "tracy")]
            {
                slot.zones = 0;
                slot.event_count = 0;
            }
            if !slot.query_pool.is_null() {
                let reset_count = if slot.stat_collect {
                    QUERIES_PER_SLOT
                } else {
                    #[cfg(feature = "tracy")]
                    let count = if self.tracy.is_some() {
                        QUERIES_PER_SLOT
                    } else {
                        2
                    };
                    #[cfg(not(feature = "tracy"))]
                    let count = 2;
                    count
                };
                if host_query_reset {
                    if reset_count > prepared_queries {
                        d.reset_query_pool(
                            slot.query_pool,
                            prepared_queries,
                            reset_count - prepared_queries,
                        );
                    }
                    if prepared_queries == 0 {
                        self.gpu.cmd_write_timestamp2(
                            cmd,
                            vk::PipelineStageFlags2::TOP_OF_PIPE,
                            slot.query_pool,
                            0,
                        );
                        slot.timed = true;
                    }
                } else {
                    d.cmd_reset_query_pool(cmd, slot.query_pool, 0, reset_count);
                    self.gpu.cmd_write_timestamp2(
                        cmd,
                        vk::PipelineStageFlags2::TOP_OF_PIPE,
                        slot.query_pool,
                        0,
                    );
                    slot.timed = true;
                }
                #[cfg(feature = "tracy")]
                if let Some(t) = &self.tracy {
                    let tracy_id = (QUERIES_PER_SLOT * slot_index as u32) as u16;
                    t.begin_span_alloc("frame", "gpu", file!(), line!(), tracy_id);
                    slot.events[0] = tracy_id;
                    slot.event_count = 1;
                }
            }
        }
        self.recording = true;
        Ok((
            FrameCtx {
                number,
                cmd,
                slot: slot_index,
                waits: [vk::SemaphoreSubmitInfo::default(); MAX_FRAME_WAITS],
                wait_count: 0,
            },
            gpu_time,
        ))
    }

    /// Reads the slot's frame timestamps (and zone timestamps when `zone_stats` is enabled)
    /// in a single `vkGetQueryPoolResults` call.
    fn read_timestamps_and_zones(&mut self, slot_index: usize) -> Option<GpuTime> {
        let slot = &self.slots[slot_index];
        if !slot.timed || slot.query_pool.is_null() {
            return None;
        }
        let collect_zones = self.zone_stats.is_some() && slot.stat_collect;
        let zones = if collect_zones {
            slot.stat_zones as usize
        } else {
            0
        };
        let used = 2 + 2 * zones;
        let mut ticks = [0u64; QUERIES_PER_SLOT as usize];
        // SAFETY: the slot's frame has completed, so every query it wrote is available.
        unsafe {
            self.gpu
                .device
                .get_query_pool_results(
                    slot.query_pool,
                    0,
                    &mut ticks[..used],
                    vk::QueryResultFlags::TYPE_64,
                )
                .ok()?;
        }
        let caps = self.gpu.caps();
        let elapsed = elapsed_ticks(ticks[0], ticks[1], caps.timestamp_bits);
        let ns = elapsed as f64 * f64::from(caps.timestamp_period_ns);
        let (last_frame, last_end) = self.last_end;
        let gap_nanos = (last_frame != 0 && last_frame + 1 == slot.frame).then(|| {
            let gap = gap_ticks(last_end, ticks[0], caps.timestamp_bits);
            (gap as f64 * f64::from(caps.timestamp_period_ns)) as u64
        });
        self.last_end = (slot.frame, ticks[1]);
        if self.paces()
            && let Some(sub) = slot.submitted
        {
            self.gpu_clock.calibrate(&self.gpu);
            let at = |ticks| self.gpu_clock.at(ticks, caps.timestamp_period_ns);
            if let (Some(begin), Some(end)) = (at(ticks[0]), at(ticks[1])) {
                self.pacer.note(slot.frame, sub, begin, end);
            }
        }
        if let Some(sub) = slot.submitted {
            let now = Instant::now();
            let est_start = match (self.last_gpu_end, gap_nanos) {
                ((prev_f, Some(prev_end)), Some(gap)) if prev_f + 1 == slot.frame => {
                    (prev_end + Duration::from_nanos(gap)).max(sub)
                }
                _ => sub,
            };
            let est_end = (est_start + Duration::from_nanos(ns as u64)).min(now);
            self.last_gpu_end = (slot.frame, Some(est_end));
        }
        let gpu_time = GpuTime {
            frame: slot.frame,
            nanos: ns as u64,
            gap_nanos,
        };
        if !self.handover_locked
            && self.overlap
            && self.policy == PresentPolicy::NoVSync
            && self.gpu.caps().driver_id == vk::DriverId::INTEL_PROPRIETARY_WINDOWS
            && self.presenter.backend() == PresentBackend::Vulkan
            && let Some(gap) = gap_nanos
            && let Some(next) = self.adaptive_handover.observe(gap)
            && next != self.handover
        {
            self.handover = next;
            self.wait_wall.set(WallWaitEstimator::default());
            self.beyond_gpu = WallWaitEstimator::default();
        }
        let (seen_frame, seen_wall, seen_end) = self.seen_done.get();
        if seen_frame == gpu_time.frame && seen_frame != 0 {
            let beyond = seen_wall.saturating_sub(Duration::from_nanos(gpu_time.nanos));
            if counts_for_beyond(beyond, seen_end, self.beyond_gpu.estimate()) {
                self.beyond_gpu.record(beyond);
            }
            self.seen_done.set((0, Duration::ZERO, false));
        }
        if zones > 0
            && let Some(stats) = &mut self.zone_stats
        {
            let mut frame_zones = [("", 0u64); MAX_GPU_ZONES];
            for (k, name) in slot.stat_names[..zones].iter().enumerate() {
                let elapsed =
                    elapsed_ticks(ticks[2 + 2 * k], ticks[3 + 2 * k], caps.timestamp_bits);
                let ns = (elapsed as f64 * f64::from(caps.timestamp_period_ns)) as u64;
                frame_zones[k] = (*name, ns);
            }
            accumulate_frame_zones(stats, &frame_zones[..zones]);
            self.zone_frames += 1;
        }
        Some(gpu_time)
    }

    /// Makes the swapchain match the window, as the first thing a frame does after
    /// [`Self::begin`]: what it returns is what this frame's acquire will draw to, so
    /// pipelines and off-screen images can be chosen for its format and size before anything
    /// is recorded. `None`: the window has no area. A swapchain the acquire or the present
    /// finds out of date is replaced here in the next frame.
    pub fn prepare(&mut self) -> Result<Option<SwapchainInfo>, Error> {
        // Without a swapchain, try again each frame: not every window system says when a
        // window has an area again.
        if self.stale || self.presenter.is_none() {
            let started = Instant::now();
            self.recreate_swapchain()?;
            self.timings.recreate_ns += started.elapsed().as_nanos() as u64;
            self.timings.swapchains = self.counters.swapchains;
        }
        Ok(self.swapchain_info())
    }

    /// Acquires the swapchain image for this frame, from the swapchain [`Self::prepare`]
    /// returned. Call it as late as possible: after all work that doesn't write to the
    /// window has been recorded. `None`: nothing to draw to this frame (still submit it).
    pub fn acquire(&mut self, ctx: &FrameCtx) -> Result<Option<Target>, Error> {
        profiling::scope!("acquire");
        #[cfg(windows)]
        {
            self.pending_win_wait = None;
        }
        if self.presenter.is_none() {
            self.timings.acquired = Acquired::NoSurface;
            self.counters.no_surface += 1;
            return Ok(None);
        }
        let started = Instant::now();
        let timeout = match self.acquire_deadline {
            Some(d) => d
                .saturating_duration_since(started)
                .min(self.acquire_timeout),
            None => self.acquire_timeout,
        };
        #[cfg(windows)]
        if let SurfacePresenter::Windows(_) = &self.presenter {
            let completed = self.completed()?;
            let result = match &mut self.presenter {
                SurfacePresenter::Windows(w) => w.acquire(completed, timeout),
                _ => unreachable!(),
            };
            self.timings.acquire_ns = started.elapsed().as_nanos() as u64;
            return match result {
                crate::win_present::WinAcquire::Ready(img) => {
                    self.counters.images += 1;
                    self.timings.acquired = Acquired::Image;
                    self.drawn_frame = ctx.number;
                    self.acquired_images += 1;
                    self.pending_win_wait = img.wait_timeline;
                    Ok(Some(Target {
                        image: img.image,
                        view: img.view,
                        extent: img.extent,
                        format: img.format,
                        readable: img.readable,
                        generation: img.generation,
                        first: self.acquired_images == 1,
                        index: img.index,
                        external: true,
                    }))
                }
                crate::win_present::WinAcquire::Timeout => {
                    self.counters.timeouts += 1;
                    self.timings.acquired = Acquired::Timeout;
                    Ok(None)
                }
                crate::win_present::WinAcquire::Lost => {
                    self.stale = true;
                    self.counters.out_of_date += 1;
                    self.timings.acquired = Acquired::OutOfDate;
                    Ok(None)
                }
            };
        }
        // Without present fences, the acquire's fence says when the image's last present
        // was over.
        let fence = match self.gpu.caps().swapchain_maintenance {
            SwapchainMaintenance::None => take_fence(&self.gpu, &mut self.fences)?,
            _ => vk::Fence::null(),
        };
        let sc = self.presenter.as_vulkan().expect("checked above");
        let acquire = self.slots[ctx.slot].acquire;
        // SAFETY: the acquire semaphore is unsignalled (its last wait has completed); the
        // fence, if any, is unsignalled and in no pending operation.
        let result = unsafe {
            self.gpu.swapchain_fn.acquire_next_image(
                sc.raw,
                timeout.as_nanos() as u64,
                acquire,
                fence,
            )
        };
        self.timings.acquire_ns = started.elapsed().as_nanos() as u64;
        if result.is_err() && !fence.is_null() {
            // No image, so the fence was not taken.
            self.fences.push(fence);
        }
        match result {
            Ok((index, suboptimal)) => {
                self.counters.images += 1;
                self.timings.acquired = Acquired::Image;
                if suboptimal {
                    self.stale = true;
                    self.counters.suboptimal += 1;
                    self.timings.acquired = Acquired::Suboptimal;
                }
                if !fence.is_null() {
                    let waiting = self.presents.iter_mut().find(|p| {
                        p.present
                            && p.fence.is_null()
                            && p.generation == sc.generation
                            && p.image == index
                    });
                    match waiting {
                        Some(p) => p.fence = fence,
                        None => self.presents.push_back(PresentOp {
                            generation: sc.generation,
                            image: index,
                            fence,
                            present: false,
                            rejected: false,
                        }),
                    }
                }
                self.drawn_frame = ctx.number;
                self.acquired_images += 1;
                let i = index as usize;
                Ok(Some(Target {
                    image: sc.images[i],
                    view: sc.views[i],
                    extent: sc.extent,
                    format: sc.format,
                    readable: sc.readable,
                    generation: sc.generation,
                    first: self.acquired_images == 1,
                    index,
                    external: false,
                }))
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.stale = true;
                self.counters.out_of_date += 1;
                self.timings.acquired = Acquired::OutOfDate;
                Ok(None)
            }
            Err(vk::Result::TIMEOUT) => {
                self.counters.timeouts += 1;
                self.timings.acquired = Acquired::Timeout;
                Ok(None)
            }
            Err(vk::Result::NOT_READY) => {
                self.counters.not_ready += 1;
                self.timings.acquired = Acquired::NotReady;
                Ok(None)
            }
            Err(e) => Err(Error::Vk {
                call: "vkAcquireNextImageKHR",
                result: e,
            }),
        }
    }

    /// Ends recording, submits (signalling the frame's timeline value) and presents.
    pub fn submit(&mut self, ctx: FrameCtx, target: Option<Target>) -> Result<Presented, Error> {
        profiling::scope!("submit_present");
        self.recording = false;
        let gpu = &self.gpu;
        let d = &gpu.device;
        let slot = &mut self.slots[ctx.slot];
        // SAFETY: ctx.cmd is in the recording state (begin()).
        unsafe {
            if slot.timed {
                gpu.cmd_write_timestamp2(
                    ctx.cmd,
                    vk::PipelineStageFlags2::ALL_COMMANDS,
                    slot.query_pool,
                    1,
                );
                #[cfg(feature = "tracy")]
                if let Some(t) = &self.tracy {
                    let tracy_id = (QUERIES_PER_SLOT * ctx.slot as u32 + 1) as u16;
                    t.end_span(tracy_id);
                    slot.events[slot.event_count] = tracy_id;
                    slot.event_count += 1;
                }
            }
            let end_started = Instant::now();
            d.end_command_buffer(ctx.cmd).ctx("vkEndCommandBuffer")?;
            self.timings.end_cmd_ns = end_started.elapsed().as_nanos() as u64;
        }
        let released_for_queued = self.hold_for_previous(ctx.number)?;
        #[cfg(windows)]
        let win_wait = self.pending_win_wait.take();
        #[cfg(windows)]
        let win_signal = if target.is_some()
            && let SurfacePresenter::Windows(w) = &mut self.presenter
        {
            Some(w.next_render_signal())
        } else {
            None
        };
        let gpu = &self.gpu;
        let slot = &self.slots[ctx.slot];
        let render_done = target.and_then(|t| {
            self.presenter
                .as_vulkan()
                .map(|s| s.render_done[t.index as usize])
        });
        let cmds = [vk::CommandBufferSubmitInfo::default().command_buffer(ctx.cmd)];
        // The acquire (if an image was acquired), then the frame's own waits.
        let mut waits = [vk::SemaphoreSubmitInfo::default(); 1 + MAX_FRAME_WAITS];
        let mut wait_count = 0;
        if render_done.is_some() {
            waits[0] = vk::SemaphoreSubmitInfo::default()
                .semaphore(slot.acquire)
                .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT);
            wait_count = 1;
        }
        #[cfg(windows)]
        if let Some((sem, val)) = win_wait {
            waits[wait_count] = vk::SemaphoreSubmitInfo::default()
                .semaphore(sem)
                .value(val)
                .stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE);
            wait_count += 1;
        }
        for w in &ctx.waits[..ctx.wait_count] {
            waits[wait_count] = *w;
            wait_count += 1;
        }
        let mut signals = [
            vk::SemaphoreSubmitInfo::default()
                .semaphore(self.timeline)
                .value(ctx.number)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
            vk::SemaphoreSubmitInfo::default(),
        ];
        let mut signal_count = 1;
        if let Some(sem) = render_done {
            signals[1] = vk::SemaphoreSubmitInfo::default()
                .semaphore(sem)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
            signal_count = 2;
        }
        #[cfg(windows)]
        if let Some((sem, val)) = win_signal {
            signals[1] = vk::SemaphoreSubmitInfo::default()
                .semaphore(sem)
                .value(val)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
            signal_count = 2;
        }
        let submit = vk::SubmitInfo2::default()
            .command_buffer_infos(&cmds)
            .wait_semaphore_infos(&waits[..wait_count])
            .signal_semaphore_infos(&signals[..signal_count]);
        let started = Instant::now();
        // SAFETY: one submitting thread; all handles are live; the waited semaphore was
        // signalled by this frame's acquire (or prior D3D11 copy).
        unsafe { gpu.queue_submit2(std::slice::from_ref(&submit))? };
        let after_submit = Instant::now();
        self.timings.submit_ns = after_submit.saturating_duration_since(started).as_nanos() as u64;
        if let Some(released) = released_for_queued {
            self.lead
                .record(after_submit.saturating_duration_since(released));
        }
        self.submitted_frame = ctx.number;
        // Record `started` (just before `vkQueueSubmit2`) rather than `after_submit`: the GPU
        // cannot begin executing a submission before `vkQueueSubmit2` is called, whereas it
        // can begin before `vkQueueSubmit2` returns (which would otherwise ratchet
        // `last_gpu_end` upward past true GPU completion).
        self.slots[ctx.slot].submitted = Some(started);

        #[cfg(windows)]
        if let (Some(t), Some((_, render_seq)), SurfacePresenter::Windows(w)) =
            (target, win_signal, &mut self.presenter)
        {
            let pres_started = Instant::now();
            let res = w.present(t.index, ctx.number, render_seq, self.policy, self.tearing);
            self.timings.present_ns = pres_started.elapsed().as_nanos() as u64;
            return match res {
                crate::win_present::WinPresentResult::Presented => Ok(Presented::Yes),
                crate::win_present::WinPresentResult::Lost => {
                    self.stale = true;
                    self.counters.present_out_of_date += 1;
                    Ok(Presented::Skipped)
                }
            };
        }

        let (Some(t), Some(sem), Some(sc)) = (target, render_done, self.presenter.as_vulkan_mut())
        else {
            return Ok(Presented::Skipped);
        };
        // With swapchain maintenance, a fence that signals when this present is over.
        let fence_started = Instant::now();
        let fence = match gpu.caps().swapchain_maintenance {
            SwapchainMaintenance::None => vk::Fence::null(),
            _ => take_fence(gpu, &mut self.fences)?,
        };
        self.timings.take_fence_ns = fence_started.elapsed().as_nanos() as u64;
        let swapchains = [sc.raw];
        let indices = [t.index];
        let wait = [sem];
        let fences = [fence];
        let mut fence_info = vk::SwapchainPresentFenceInfoKHR::default().fences(&fences);
        let switch_mode = self.pending_present_mode;
        let active_mode = switch_mode.unwrap_or(sc.present_mode);
        let switch_modes = [active_mode];
        let mut mode_info = vk::SwapchainPresentModeInfoKHR::default().present_modes(&switch_modes);
        // Only attach present IDs / present timing under FIFO VSync or active VRR cap,
        // avoiding Wayland presentation-feedback overhead at 2,000+ FPS uncapped.
        let pacing_feedback = (self.policy == PresentPolicy::VSync
            && active_mode == vk::PresentModeKHR::FIFO)
            || self.vrr_cap_active;
        let next_present_id =
            if pacing_feedback && (sc.present_id2 || gpu.present_wait_fn.is_some()) {
                self.present_id + 1
            } else {
                0
            };
        let present_ids = [next_present_id];
        let mut present_id_info = vk::PresentIdKHR::default().present_ids(&present_ids);
        let mut present_id2_info = vk::PresentId2KHR::default().present_ids(&present_ids);
        let timing_query = if pacing_feedback
            && let Some(pt) = &sc.present_timing
            && pt.in_flight + 1 < TIMING_QUEUE_SIZE
            && !pt.query_stages.is_empty()
        {
            Some((pt.time_domain_id, pt.query_stages))
        } else {
            None
        };
        let timing_entry = timing_query.map(|(domain_id, stages)| {
            [vk::PresentTimingInfoEXT::default()
                .time_domain_id(domain_id)
                .present_stage_queries(stages)]
        });
        let mut timings_info = timing_entry
            .as_ref()
            .map(|e| vk::PresentTimingsInfoEXT::default().timing_infos(e));
        let mut present = vk::PresentInfoKHR::default()
            .wait_semaphores(&wait)
            .swapchains(&swapchains)
            .image_indices(&indices);
        if !fence.is_null() {
            present = present.push(&mut fence_info);
        }
        if switch_mode.is_some() {
            present = present.push(&mut mode_info);
        }
        if next_present_id != 0 {
            if sc.present_id2 {
                present = present.push(&mut present_id2_info);
            } else {
                present = present.push(&mut present_id_info);
            }
        }
        if let Some(ti) = &mut timings_info {
            present = present.push(ti);
        }
        if let Some(frame_idx) = self.anti_lag_pending.take()
            && let Some(al) = &gpu.anti_lag_fn
        {
            let pinfo = vk::AntiLagPresentationInfoAMD::default()
                .stage(vk::AntiLagStageAMD::PRESENT)
                .frame_index(frame_idx);
            let data = vk::AntiLagDataAMD::default()
                .mode(vk::AntiLagModeAMD::ON)
                .max_fps(0)
                .presentation_info(&pinfo);
            // SAFETY: `VK_AMD_anti_lag` and its `antiLag` feature are enabled on `gpu`.
            unsafe { al.anti_lag_update(&data) };
        }
        let started = Instant::now();
        // SAFETY: the image was acquired this frame and is in PRESENT_SRC_KHR after the
        // submitted commands (the Target contract); the fence, if any, is unsignalled and
        // in no pending operation, and the device has the extension its structure is from.
        let result = unsafe { gpu.swapchain_fn.queue_present(gpu.queue, &present) };
        self.timings.present_ns = started.elapsed().as_nanos() as u64;
        let rejected = match result {
            Ok(_) => {
                if let Some(m) = switch_mode {
                    sc.present_mode = m;
                    self.pending_present_mode = None;
                }
                if next_present_id != 0 {
                    self.present_id = next_present_id;
                }
                if timing_query.is_some()
                    && let Some(pt) = &mut sc.present_timing
                {
                    pt.in_flight = pt.in_flight.saturating_add(1);
                }
                false
            }
            // Refused, but queued as far as its semaphore goes.
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => true,
            Err(e) => {
                if !fence.is_null() {
                    self.stuck_fences.push(fence);
                }
                return Err(Error::Vk {
                    call: "vkQueuePresentKHR",
                    result: e,
                });
            }
        };
        self.presents.push_back(PresentOp {
            generation: sc.generation,
            image: t.index,
            fence,
            present: true,
            rejected,
        });
        match result {
            Ok(true) => {
                self.stale = true;
                self.counters.present_suboptimal += 1;
                Ok(Presented::Yes)
            }
            Ok(false) => Ok(Presented::Yes),
            Err(_) => {
                self.stale = true;
                self.counters.present_out_of_date += 1;
                Ok(Presented::Skipped)
            }
        }
    }

    /// Starts a named GPU zone in `ctx`'s command buffer, shown in the Tracy profiler when
    /// it is running (built with the `tracy` feature); otherwise it records nothing. Zones
    /// may nest; each must be ended with [`Self::zone_end`] in the same frame, outside or
    /// inside the same render pass it started in. A frame records at most
    /// [`MAX_GPU_ZONES`]; more are ignored.
    #[track_caller]
    pub fn zone_begin(&mut self, ctx: &FrameCtx, name: &'static str) -> GpuZone {
        #[cfg(feature = "tracy")]
        if let Some(t) = &self.tracy {
            let slot = &mut self.slots[ctx.slot];
            if slot.timed && (slot.zones as usize) < MAX_GPU_ZONES {
                let local_q = 2 + 2 * slot.zones;
                let tracy_id = (QUERIES_PER_SLOT * ctx.slot as u32 + local_q) as u16;
                slot.zones += 1;
                // SAFETY: ctx.cmd is recording; the query was reset at the frame's start.
                unsafe {
                    self.gpu.cmd_write_timestamp2(
                        ctx.cmd,
                        vk::PipelineStageFlags2::ALL_COMMANDS,
                        slot.query_pool,
                        local_q,
                    )
                };
                let at = std::panic::Location::caller();
                t.begin_span_alloc(name, "gpu", at.file(), at.line(), tracy_id);
                slot.events[slot.event_count] = tracy_id;
                slot.event_count += 1;
                return GpuZone {
                    query: Some(local_q),
                    stat: None,
                };
            }
        }
        if self.zone_stats.is_some() {
            let slot = &mut self.slots[ctx.slot];
            if slot.timed && slot.stat_collect && (slot.stat_zones as usize) < MAX_GPU_ZONES {
                let q = 2 + 2 * slot.stat_zones;
                slot.stat_names[slot.stat_zones as usize] = name;
                slot.stat_zones += 1;
                // SAFETY: ctx.cmd is recording; the query was reset at the frame's start.
                unsafe {
                    self.gpu.cmd_write_timestamp2(
                        ctx.cmd,
                        vk::PipelineStageFlags2::ALL_COMMANDS,
                        slot.query_pool,
                        q,
                    )
                };
                return GpuZone {
                    #[cfg(feature = "tracy")]
                    query: None,
                    stat: Some(q),
                };
            }
        }
        let _ = (ctx, name);
        GpuZone {
            #[cfg(feature = "tracy")]
            query: None,
            stat: None,
        }
    }

    /// Whether the zones' GPU times are kept by name, for [`Self::zone_stats`]: each zone
    /// then writes two timestamps of its own, in a frame's command buffer and inside its
    /// passes, which is not free on every driver. Not with the Tracy profiler running,
    /// which takes the zones' queries itself. Turning it on or off forgets what was kept.
    pub fn set_zone_stats(&mut self, on: bool) {
        #[cfg(feature = "tracy")]
        let on = on && self.tracy.is_none();
        self.zone_stats = (on && !self.slots[0].query_pool.is_null()).then(Vec::new);
        self.zone_collecting = on;
        self.zone_frames = 0;
        for slot in &mut self.slots {
            slot.stat_collect = false;
        }
    }

    /// Controls whether newly begun frames record and accumulate GPU zones into
    /// [`Self::zone_stats`]. Already-submitted frames keep the state they were begun with,
    /// so in-flight measured frames finish draining without post-capture frames leaking in.
    pub fn set_zone_stats_collecting(&mut self, collecting: bool) {
        self.zone_collecting = collecting;
    }

    /// The zones' GPU times so far, in the order their names first appeared.
    pub fn zone_stats(&self) -> &[ZoneStat] {
        self.zone_stats.as_deref().unwrap_or(&[])
    }

    /// Number of completed frames accumulated into [`Self::zone_stats`] since the last
    /// [`Self::reset_zone_stats`] or [`Self::set_zone_stats`].
    pub fn zone_frames(&self) -> u64 {
        self.zone_frames
    }

    /// Forgets the zones' times kept so far (at the start of what is measured) and marks
    /// any already-in-flight frames as excluded so pre-window frames cannot leak in.
    pub fn reset_zone_stats(&mut self) {
        if let Some(stats) = &mut self.zone_stats {
            stats.clear();
        }
        self.zone_frames = 0;
        for slot in &mut self.slots {
            slot.stat_collect = false;
        }
    }

    /// Ends a zone started with [`Self::zone_begin`] in the same frame.
    pub fn zone_end(&mut self, ctx: &FrameCtx, zone: GpuZone) {
        #[cfg(feature = "tracy")]
        if let (Some(t), Some(local_q)) = (&self.tracy, zone.query) {
            let slot = &mut self.slots[ctx.slot];
            let tracy_id = (QUERIES_PER_SLOT * ctx.slot as u32 + local_q + 1) as u16;
            // SAFETY: as in zone_begin.
            unsafe {
                self.gpu.cmd_write_timestamp2(
                    ctx.cmd,
                    vk::PipelineStageFlags2::ALL_COMMANDS,
                    slot.query_pool,
                    local_q + 1,
                )
            };
            t.end_span(tracy_id);
            slot.events[slot.event_count] = tracy_id;
            slot.event_count += 1;
        }
        if let Some(q) = zone.stat {
            let qp = self.slots[ctx.slot].query_pool;
            // SAFETY: as in zone_begin.
            unsafe {
                self.gpu.cmd_write_timestamp2(
                    ctx.cmd,
                    vk::PipelineStageFlags2::ALL_COMMANDS,
                    qp,
                    q + 1,
                )
            };
        }
        let _ = ctx;
    }

    /// Sends the slot's finished frame's timestamps to Tracy, in GPU-time order (as it
    /// requires; recording order breaks ties, so an outer zone starts first and ends last).
    #[cfg(feature = "tracy")]
    fn upload_zones(&mut self, slot_index: usize) {
        let Some(t) = &self.tracy else {
            return;
        };
        let slot = &self.slots[slot_index];
        let n = slot.event_count;
        if n == 0 {
            return;
        }
        let base = QUERIES_PER_SLOT * slot_index as u32;
        let used = 2 + 2 * slot.zones as usize;
        let mut ticks = [0u64; QUERIES_PER_SLOT as usize];
        // SAFETY: the slot's frame has finished, so every query it wrote is available.
        let read = unsafe {
            self.gpu.device.get_query_pool_results(
                slot.query_pool,
                0,
                &mut ticks[..used],
                vk::QueryResultFlags::TYPE_64,
            )
        };
        if read.is_err() {
            return;
        }
        let bits = self.gpu.caps().timestamp_bits;
        let mask = if bits >= 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        let mut order: [(u64, usize, u16); QUERIES_PER_SLOT as usize] =
            [(0, 0, 0); QUERIES_PER_SLOT as usize];
        for (i, &id) in slot.events[..n].iter().enumerate() {
            order[i] = (ticks[(u32::from(id) - base) as usize] & mask, i, id);
        }
        order[..n].sort_unstable();
        for &(ts, _, id) in &order[..n] {
            t.upload_gpu_timestamp(id, ts as i64);
        }
    }

    /// Creates the Tracy GPU context, calibrated with one timestamp read back right away.
    #[cfg(feature = "tracy")]
    fn tracy_context(&mut self) -> Result<Option<tracy_client::GpuContext>, Error> {
        let Some(client) = tracy_client::Client::running() else {
            return Ok(None);
        };
        let d = &self.gpu.device;
        let slot = &self.slots[0];
        // SAFETY: nothing has been submitted yet; the queue is idle after the wait, and the
        // slot's pool is reset again by its first frame.
        let ticks = unsafe {
            d.reset_command_pool(slot.pool, vk::CommandPoolResetFlags::empty())
                .ctx("vkResetCommandPool")?;
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            d.begin_command_buffer(slot.cmd, &begin)
                .ctx("vkBeginCommandBuffer")?;
            d.cmd_reset_query_pool(slot.cmd, slot.query_pool, 0, 1);
            self.gpu.cmd_write_timestamp2(
                slot.cmd,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                slot.query_pool,
                0,
            );
            d.end_command_buffer(slot.cmd).ctx("vkEndCommandBuffer")?;
            let cmds = [vk::CommandBufferSubmitInfo::default().command_buffer(slot.cmd)];
            let submit = vk::SubmitInfo2::default().command_buffer_infos(&cmds);
            self.gpu.queue_submit2(std::slice::from_ref(&submit))?;
            d.queue_wait_idle(self.gpu.queue).ctx("vkQueueWaitIdle")?;
            let mut ticks = [0u64; 1];
            d.get_query_pool_results(
                slot.query_pool,
                0,
                &mut ticks,
                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
            )
            .ctx("vkGetQueryPoolResults")?;
            ticks[0]
        };
        let name = format!("{} graphics", self.gpu.caps().name);
        match client.new_gpu_context(
            Some(&name),
            tracy_client::GpuContextType::Vulkan,
            ticks as i64,
            self.gpu.caps().timestamp_period_ns,
        ) {
            Ok(c) => Ok(Some(c)),
            Err(e) => {
                eprintln!("[gpu] no Tracy GPU context: {e}");
                Ok(None)
            }
        }
    }

    fn retire_vulkan_swapchain(&mut self, swapchain: Swapchain) {
        // Frames and presents may still use the old one: see reap(). Its presents
        // without a fence get none now that no image of it is acquired again.
        let generation = swapchain.generation;
        let mut chained = false;
        self.presents.retain(|p| {
            let orphan = p.generation == generation && p.fence.is_null();
            chained |= orphan;
            !orphan
        });
        self.retired.push(Retired {
            swapchain,
            last_frame: self.drawn_frame,
            chained,
        });
        self.counters.retired_peak = self.counters.retired_peak.max(self.retired.len() as u32);
    }

    /// Synchronously waits for GPU idle and destroys any live or retired Vulkan swapchain
    /// (and its pending present fences) so a Windows DXGI/Composition presenter can attach
    /// cleanly to the same `HWND` (e.g. when toggling fullscreen -> windowed).
    #[cfg(windows)]
    fn destroy_vulkan_swapchains_now(&mut self) {
        if !matches!(self.presenter, SurfacePresenter::Vulkan(_)) && self.retired.is_empty() {
            return;
        }
        let d = &self.gpu.device;
        // SAFETY: waits for device idle before destroying swapchains and waiting/returning
        // their present fences (identical lifecycle to `FrameLoop::drop`).
        unsafe {
            let _ = d.device_wait_idle();
            let out: Vec<vk::Fence> = self
                .presents
                .drain(..)
                .map(|p| p.fence)
                .filter(|f| !f.is_null())
                .collect();
            if !out.is_empty() {
                if d.wait_for_fences(&out, true, DROP_PRESENT_WAIT.as_nanos() as u64)
                    .is_ok()
                    && d.reset_fences(&out).is_ok()
                {
                    self.fences.extend(out);
                } else {
                    self.stuck_fences.extend(out);
                }
            }
            for mut r in self.retired.drain(..) {
                r.swapchain.destroy(&self.gpu);
                self.counters.swapchains_destroyed += 1;
            }
            if let SurfacePresenter::Vulkan(mut sc) =
                std::mem::replace(&mut self.presenter, SurfacePresenter::None)
            {
                sc.destroy(&self.gpu);
                self.counters.swapchains_destroyed += 1;
            }
        }
    }

    fn reset_handover_for_backend(&mut self, backend: PresentBackend) {
        self.last_gpu_end = (0, None);
        self.pacer.reset();
        if self.handover_locked {
            return;
        }
        self.adaptive_handover = AdaptiveHandover::new(INTEL_WIN_AHEAD);
        self.handover = Handover::for_driver_and_backend(self.gpu.caps().driver_id, backend);
    }

    fn recreate_swapchain(&mut self) -> Result<(), Error> {
        profiling::scope!("recreate_swapchain");
        let next_gen = self.counters.swapchains + 1;

        #[cfg(windows)]
        {
            let vulkan_only_overrides = self.gpu.pretend_srgb != PretendSrgb::Never
                || self.present_mode_override.is_some()
                || self.min_images.is_some();
            let want_win = use_windows_presenter(
                self.backend_choice,
                self.gpu.caps().driver_id,
                self.fullscreen,
                vulkan_only_overrides,
            );
            if want_win && let Some(hwnd) = self.window_hwnd {
                if self.pixel_size.0 == 0 || self.pixel_size.1 == 0 {
                    if self.drawn_frame > 0 {
                        let _ = self.wait_timeline(self.drawn_frame);
                    }
                    if let SurfacePresenter::Vulkan(sc) =
                        std::mem::replace(&mut self.presenter, SurfacePresenter::None)
                    {
                        self.retire_vulkan_swapchain(*sc);
                    }
                    self.stale = false;
                    self.pending_present_mode = None;
                    return Ok(());
                }
                if self.drawn_frame > 0 {
                    self.wait_timeline(self.drawn_frame)?;
                }
                let want_readable = self.screenshot_usage;
                // As in `wait_for_gpu`, so a resize doesn't change the frame latency.
                let ahead = self.frames_ahead_hint;
                let mut resized_existing = false;
                if let SurfacePresenter::Windows(w) = &mut self.presenter
                    && !w.is_lost()
                {
                    match w.resize(self.pixel_size, self.policy, ahead, want_readable, next_gen) {
                        Ok(()) => resized_existing = true,
                        Err(e) => {
                            eprintln!("[gpu] Windows presenter resize failed ({e}); recreating");
                        }
                    }
                }
                if !resized_existing {
                    // Detach any live or retired VkSwapchainKHR from `hwnd` before
                    // `CreateSwapChainForHwnd` attaches a DXGI swapchain to the same window.
                    self.destroy_vulkan_swapchains_now();
                    // Also drop any failed/lost Windows presenter before creating a new one
                    // on the same HWND.
                    self.presenter = SurfacePresenter::None;
                    match crate::win_present::WinPresenter::create(
                        self.gpu.clone(),
                        hwnd,
                        self.pixel_size,
                        self.policy,
                        ahead,
                        want_readable,
                        self.backend_choice,
                        next_gen,
                    ) {
                        Ok(w) => {
                            self.presenter = SurfacePresenter::Windows(w);
                        }
                        Err(why) => {
                            if self.backend_choice != PresentBackendChoice::Auto {
                                return Err(Error::Unsupported(format!(
                                    "--present-backend {} unavailable: {why}",
                                    self.backend_choice.name()
                                )));
                            }
                            eprintln!(
                                "[gpu] Windows flip presenter unavailable ({why}); falling back to Vulkan WSI"
                            );
                        }
                    }
                }
                if let SurfacePresenter::Windows(w) = &self.presenter {
                    let backend = w.backend();
                    let ext = w.extent();
                    let fmt = w.format();
                    let mode = w.present_mode(self.policy, self.tearing);
                    let images = w.images();
                    let note = w.detail_note();
                    self.pending_present_mode = None;
                    self.stale = false;
                    self.present_id = 0;
                    self.known_presented.set(0);
                    self.wait_wall.set(WallWaitEstimator::default());
                    self.counters.swapchains += 1;
                    self.drawn_frame = 0;
                    self.acquired_images = 0;
                    self.reset_handover_for_backend(backend);
                    eprintln!(
                        "[gpu] presenter {}x{} {:?} {:?}, {} images ({note})",
                        ext.width, ext.height, fmt, mode, images
                    );
                    return Ok(());
                }
            }
        }

        #[cfg(not(windows))]
        if matches!(
            self.backend_choice,
            PresentBackendChoice::Composition | PresentBackendChoice::Dxgi
        ) {
            return Err(Error::Unsupported(format!(
                "--present-backend {} is only available on Windows",
                self.backend_choice.name()
            )));
        }

        #[cfg(windows)]
        if matches!(self.presenter, SurfacePresenter::Windows(_)) && self.drawn_frame > 0 {
            let _ = self.wait_timeline(self.drawn_frame);
        }
        let old = match std::mem::replace(&mut self.presenter, SurfacePresenter::None) {
            SurfacePresenter::Vulkan(sc) => Some(*sc),
            _ => None,
        };
        let old_raw = old.as_ref().map_or(vk::SwapchainKHR::null(), |s| s.raw);
        let srgb_only = match self.gpu.pretend_srgb {
            PretendSrgb::Never => false,
            PretendSrgb::Always => true,
            PretendSrgb::OnRecreation => self.counters.swapchains > 0,
        };
        let new = Swapchain::create(
            &self.gpu,
            self.pixel_size,
            self.policy,
            self.tearing,
            old_raw,
            next_gen,
            srgb_only,
            self.min_images,
            self.present_mode_override,
            self.image_ring_ahead(),
            self.screenshot_usage,
            self.present_timing_enabled,
        );
        if let Some(swapchain) = old {
            self.retire_vulkan_swapchain(swapchain);
        }
        self.presenter = match new? {
            Some(sc) => SurfacePresenter::Vulkan(Box::new(sc)),
            None => SurfacePresenter::None,
        };
        self.pending_present_mode = None;
        self.stale = false;
        self.present_id = 0;
        self.known_presented.set(0);
        self.wait_wall.set(WallWaitEstimator::default());
        self.reset_handover_for_backend(PresentBackend::Vulkan);
        if let SurfacePresenter::Vulkan(sc) = &self.presenter {
            if let Some(ll) = &self.gpu.low_latency2_fn {
                let mode = vk::LatencySleepModeInfoNV::default()
                    .low_latency_mode(false)
                    .low_latency_boost(true);
                // SAFETY: live swapchain and VK_NV_low_latency2 enabled on device.
                let _ = unsafe { (ll.fp().set_latency_sleep_mode_nv)(ll.device(), sc.raw, &mode) };
            }
            self.counters.swapchains += 1;
            self.drawn_frame = 0;
            self.acquired_images = 0;
            eprintln!(
                "[gpu] swapchain {}x{} {:?} {:?}, {} images{}",
                sc.extent.width,
                sc.extent.height,
                sc.format,
                sc.present_mode,
                sc.images.len(),
                match &sc.present_timing {
                    Some(pt) if pt.timing_ready && pt.display_timing.refresh_duration_ns > 0 => {
                        format!(
                            ", present_timing ({:.2} Hz{})",
                            pt.display_timing.refresh_hz().unwrap_or(0.0),
                            if pt.display_timing.vrr { ", VRR" } else { "" }
                        )
                    }
                    Some(_) => ", present_timing".to_owned(),
                    None => String::new(),
                }
            );
        }
        Ok(())
    }

    /// Takes back the fences of presents that are over, and destroys the replaced
    /// swapchains nothing uses any more: the frames that drew to it have finished, and its
    /// presents are over, which their fences say or, for those without one, a finished
    /// present to a later swapchain.
    fn reap(&mut self) -> Result<(), Error> {
        if self.presents.is_empty() && self.retired.is_empty() {
            return Ok(());
        }
        let d = &self.gpu.device;
        let reset_start = self.fences.len();
        if self.gpu.caps().swapchain_maintenance != SwapchainMaintenance::None
            && self.retired.is_empty()
        {
            // Fast FIFO path: with swapchain maintenance every present carries its own
            // fence and completes in submission order, so stop at the first unsignalled
            // entry (O(1-2) instead of polling 12-15 fences/frame at 3,000+ FPS).
            while let Some(&op) = self.presents.front() {
                if op.fence.is_null() || op.rejected {
                    break;
                }
                // SAFETY: a live fence.
                let over = unsafe { d.get_fence_status(op.fence) }.ctx("vkGetFenceStatus")?;
                if !over {
                    break;
                }
                if op.present {
                    self.completed_generation = self.completed_generation.max(op.generation);
                }
                self.fences.push(op.fence);
                self.presents.pop_front();
            }
        } else {
            let mut i = 0;
            while i < self.presents.len() {
                let op = self.presents[i];
                // SAFETY: a live fence.
                let over = !op.fence.is_null()
                    && unsafe { d.get_fence_status(op.fence) }.ctx("vkGetFenceStatus")?;
                if !over {
                    i += 1;
                    continue;
                }
                if op.present && !op.rejected {
                    self.completed_generation = self.completed_generation.max(op.generation);
                }
                self.fences.push(op.fence);
                self.presents.remove(i);
            }
        }
        if self.fences.len() > reset_start {
            // SAFETY: every fence pushed above is signalled, so its operation is over.
            unsafe { d.reset_fences(&self.fences[reset_start..]) }.ctx("vkResetFences")?;
        }
        if self.retired.is_empty() {
            return Ok(());
        }
        let done = self.completed()?;
        let mut i = 0;
        while i < self.retired.len() {
            let r = &self.retired[i];
            let generation = r.swapchain.generation;
            let succeeded = self.completed_generation > generation;
            // A refused present's fence may never signal; a later present being over
            // covers it too.
            let presenting = self
                .presents
                .iter()
                .any(|p| p.generation == generation && !(p.rejected && succeeded));
            if done < r.last_frame || presenting || (r.chained && !succeeded) {
                i += 1;
                continue;
            }
            let mut r = self.retired.swap_remove(i);
            // SAFETY: the frames that drew to it have finished and its presents are over.
            unsafe { r.swapchain.destroy(&self.gpu) };
            self.counters.swapchains_destroyed += 1;
            let stuck = &mut self.stuck_fences;
            self.presents.retain(|p| {
                if p.generation == generation {
                    stuck.push(p.fence);
                }
                p.generation != generation
            });
        }
        Ok(())
    }
}

/// A fence from `pool`, or a new one: unsignalled and in no pending operation.
fn take_fence(gpu: &Gpu, pool: &mut Vec<vk::Fence>) -> Result<vk::Fence, Error> {
    match pool.pop() {
        Some(f) => Ok(f),
        // SAFETY: plain object creation; the frame loop destroys it in Drop.
        None => unsafe {
            gpu.device
                .create_fence(&vk::FenceCreateInfo::default(), None)
        }
        .ctx("vkCreateFence"),
    }
}

/// Ticks from `start` to `end`, two timestamps of which only the low `valid_bits` count
/// (`timestampValidBits`): the counter may have wrapped in between.
fn elapsed_ticks(start: u64, end: u64, valid_bits: u32) -> u64 {
    let mask = if valid_bits >= 64 {
        u64::MAX
    } else {
        (1u64 << valid_bits) - 1
    };
    end.wrapping_sub(start) & mask
}

impl Drop for FrameLoop {
    fn drop(&mut self) {
        self.anti_lag_off();
        let d = &self.gpu.device;
        // SAFETY: after the idle wait no queue uses any of these objects. Presents still
        // out get a moment to finish; then the swapchains go first, which ends them, and
        // the fences after.
        unsafe {
            let _ = d.device_wait_idle();
            let out: Vec<vk::Fence> = self
                .presents
                .iter()
                .map(|p| p.fence)
                .filter(|f| !f.is_null())
                .collect();
            if !out.is_empty() {
                let _ = d.wait_for_fences(&out, true, DROP_PRESENT_WAIT.as_nanos() as u64);
            }
            for mut r in self.retired.drain(..) {
                r.swapchain.destroy(&self.gpu);
            }
            if let SurfacePresenter::Vulkan(mut sc) =
                std::mem::replace(&mut self.presenter, SurfacePresenter::None)
            {
                sc.destroy(&self.gpu);
            }
            for f in out
                .into_iter()
                .chain(self.fences.drain(..))
                .chain(self.stuck_fences.drain(..))
            {
                d.destroy_fence(f, None);
            }
            for s in &self.slots {
                if !s.acquire.is_null() {
                    d.destroy_semaphore(s.acquire, None);
                }
                if !s.pool.is_null() {
                    d.destroy_command_pool(s.pool, None);
                }
                if !s.query_pool.is_null() {
                    d.destroy_query_pool(s.query_pool, None);
                }
            }
            d.destroy_semaphore(self.timeline, None);
        }
    }
}

/// Merges one completed frame's recorded zones into `stats`, summing repeated zones of
/// the same name within the frame before updating `max_ns` so `max_ns` is the longest
/// single-frame total (consistent with per-frame `mean_ms = total_ns / zone_frames`).
fn accumulate_frame_zones(stats: &mut Vec<ZoneStat>, frame_zones: &[(&'static str, u64)]) {
    let mut merged: [(&'static str, u64, u64); MAX_GPU_ZONES] = [("", 0, 0); MAX_GPU_ZONES];
    let mut count = 0usize;
    for &(name, ns) in frame_zones {
        if let Some(entry) = merged[..count].iter_mut().find(|e| e.0 == name) {
            entry.1 += 1;
            entry.2 += ns;
        } else if count < MAX_GPU_ZONES {
            merged[count] = (name, 1, ns);
            count += 1;
        }
    }
    for &(name, zones, frame_ns) in &merged[..count] {
        match stats.iter_mut().find(|s| s.name == name) {
            Some(s) => {
                s.zones += zones;
                s.total_ns += frame_ns;
                s.max_ns = s.max_ns.max(frame_ns);
            }
            None => stats.push(ZoneStat {
                name,
                zones,
                total_ns: frame_ns,
                max_ns: frame_ns,
            }),
        }
    }
}

/// Extracts the highest-priority display timestamp and optional `QUEUE_OPERATIONS_END`
/// timestamp from a `VkPastPresentationTimingEXT`'s stage results.
fn extract_stage_times(stages: &[vk::PresentStageTimeEXT]) -> (Option<u64>, Option<u64>) {
    let mut visible = None;
    let mut pixel_out = None;
    let mut dequeued = None;
    let mut queue_end = None;
    for s in stages {
        // Per VK_EXT_present_timing, 0 or UINT64_MAX signals an unavailable stage timestamp.
        if s.time == 0 || s.time == u64::MAX {
            continue;
        }
        if s.stage == vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE {
            visible = Some(s.time);
        } else if s.stage == vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT {
            pixel_out = Some(s.time);
        } else if s.stage == vk::PresentStageFlagsEXT::REQUEST_DEQUEUED {
            dequeued = Some(s.time);
        } else if s.stage == vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END {
            queue_end = Some(s.time);
        }
    }
    let display = visible.or(pixel_out).or(dequeued).or(queue_end);
    (display, queue_end)
}

/// Counts missed display refreshes when a fixed-rate VSync interval exceeds 1.5 refresh cycles.
pub(crate) fn missed_refresh_count(delta_ns: u64, refresh_ns: u64) -> u64 {
    if refresh_ns == 0 || delta_ns <= refresh_ns.saturating_add(refresh_ns / 2) {
        0
    } else {
        delta_ns
            .saturating_add(refresh_ns / 2)
            .checked_div(refresh_ns)
            .unwrap_or(1)
            .saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_wrap_at_their_valid_bits() {
        assert_eq!(elapsed_ticks(10, 25, 64), 15);
        assert_eq!(elapsed_ticks(u64::MAX - 1, 3, 64), 5);
        // A 36-bit counter that wrapped: the bits above it are not part of the value.
        let top = (1u64 << 36) - 1;
        assert_eq!(elapsed_ticks(top - 1, 3, 36), 5);
        assert_eq!(elapsed_ticks(7, 9, 36), 2);
    }

    #[test]
    fn frame_zone_accumulation_keeps_per_frame_mean_at_most_max() {
        let mut stats = Vec::new();
        // Frame 1: draw_terrain runs twice (1.0 ms + 1.2 ms = 2.2 ms), window pass once.
        accumulate_frame_zones(
            &mut stats,
            &[
                ("window pass", 3_000_000),
                ("draw_terrain", 1_000_000),
                ("draw_terrain", 1_200_000),
            ],
        );
        // Frame 2: draw_terrain runs twice (0.8 ms + 0.9 ms = 1.7 ms), window pass once.
        accumulate_frame_zones(
            &mut stats,
            &[
                ("window pass", 2_000_000),
                ("draw_terrain", 800_000),
                ("draw_terrain", 900_000),
            ],
        );
        let frames = 2u64;
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[0].name, "window pass");
        assert_eq!(stats[0].zones, 2);
        assert_eq!(stats[0].total_ns, 5_000_000);
        assert_eq!(stats[0].max_ns, 3_000_000);
        assert!(stats[0].total_ns / frames <= stats[0].max_ns);

        assert_eq!(stats[1].name, "draw_terrain");
        assert_eq!(stats[1].zones, 4);
        assert_eq!(stats[1].total_ns, 3_900_000);
        assert_eq!(stats[1].max_ns, 2_200_000);
        assert!(stats[1].total_ns / frames <= stats[1].max_ns);
    }

    #[test]
    fn a_frame_starts_its_lead_before_the_end_but_not_before_the_submit() {
        let us = Duration::from_micros;
        let submitted = Instant::now();
        // The GPU needs 230 µs and the main thread 150: the frame starts 80 µs in.
        assert_eq!(
            start_before(submitted + us(230), us(150), submitted),
            submitted + us(80)
        );
        // The main thread needs longer than the GPU: at once, and the GPU will idle.
        assert_eq!(
            start_before(submitted + us(100), us(150), submitted),
            submitted
        );
        assert_eq!(
            start_before(submitted + us(150), us(150), submitted),
            submitted
        );
    }

    #[test]
    fn a_frame_found_done_only_lowers_what_is_assumed_beyond_the_gpu() {
        let us = Duration::from_micros;
        // Its end was watched: that is what it took, more or less than assumed.
        assert!(counts_for_beyond(us(130), true, us(10)));
        assert!(counts_for_beyond(us(5), true, us(10)));
        // Found done later: no more than 110 µs, which corrects an assumed 130 and says
        // nothing against an assumed 10 (or against the same).
        assert!(counts_for_beyond(us(110), false, us(130)));
        assert!(!counts_for_beyond(us(110), false, us(10)));
        assert!(!counts_for_beyond(us(110), false, us(110)));
    }

    #[test]
    fn the_handover_is_the_drivers() {
        assert_eq!(
            Handover::for_driver(vk::DriverId::NVIDIA_PROPRIETARY),
            Handover::AfterEnd
        );
        assert_eq!(
            Handover::for_driver(vk::DriverId::MESA_RADV),
            Handover::BeforeEnd(RADV_AHEAD)
        );
        // Not measured: the hand-over that was no slower than none on both that were.
        assert_eq!(
            Handover::for_driver(vk::DriverId::INTEL_OPEN_SOURCE_MESA),
            Handover::AfterEnd
        );
        assert_eq!(
            Handover::for_driver_and_backend(
                vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
                PresentBackend::Vulkan
            ),
            Handover::BeforeEnd(INTEL_WIN_AHEAD)
        );
        assert_eq!(
            Handover::for_driver_and_backend(
                vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
                PresentBackend::Composition
            ),
            Handover::BeforeEnd(INTEL_WIN_AHEAD)
        );
        assert_eq!(
            Handover::for_driver_and_backend(
                vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
                PresentBackend::Dxgi
            ),
            Handover::AfterEnd
        );
        // Linux NVIDIA stays AfterEnd; Windows NVIDIA uses BeforeEnd on zero-copy backends
        // and AfterEnd on DXGI.
        assert_eq!(
            Handover::for_driver_and_backend_on(
                vk::DriverId::NVIDIA_PROPRIETARY,
                PresentBackend::Vulkan,
                false,
            ),
            Handover::AfterEnd
        );
        assert_eq!(
            Handover::for_driver_and_backend_on(
                vk::DriverId::NVIDIA_PROPRIETARY,
                PresentBackend::Vulkan,
                true,
            ),
            Handover::BeforeEnd(NVIDIA_WIN_AHEAD)
        );
        assert_eq!(
            Handover::for_driver_and_backend_on(
                vk::DriverId::NVIDIA_PROPRIETARY,
                PresentBackend::Composition,
                true,
            ),
            Handover::BeforeEnd(NVIDIA_WIN_AHEAD)
        );
        assert_eq!(
            Handover::for_driver_and_backend_on(
                vk::DriverId::NVIDIA_PROPRIETARY,
                PresentBackend::Dxgi,
                true,
            ),
            Handover::AfterEnd
        );
    }

    #[test]
    fn timeline_sleep_budget_escapes_windows_wake_latency_trap() {
        let us = Duration::from_micros;
        let spin = us(300);
        let mut late = SleepLate::default();

        // Sub-100 us sleeps are skipped so we don't enter a kernel wait for 50 us.
        assert_eq!(late.sleep_before_spin(us(350), spin), None);
        // Genuine GPU-bound frame (5 ms) sleeps through the bulk of the frame.
        assert_eq!(late.sleep_before_spin(us(5000), spin), Some(us(4700)));

        // Simulate a preemption burst leaving wall_est = 450 us where vkWaitSemaphores
        // wakes in ~450 us (overshooting asked = 150 us by 300 us).
        let asked = late.sleep_before_spin(us(450), spin).unwrap();
        assert_eq!(asked, us(150));
        late.record(asked, us(450));
        // On the very next frame, margin = spin (300) + late (300) = 600 us > 450 us:
        // sleeping is skipped so polling immediately observes true completion (~210 us).
        assert_eq!(late.sleep_before_spin(us(450), spin), None);
        // Longer GPU-bound frames still sleep cleanly, waking `spin` before completion.
        assert_eq!(late.sleep_before_spin(us(5000), spin), Some(us(4400)));
    }

    #[test]
    fn windows_auto_presenter_uses_dxgi_windowed_and_vulkan_fullscreen() {
        // Intel windowed -> DXGI Independent Flip; fullscreen -> zero-copy Vulkan WSI.
        assert!(use_windows_presenter(
            PresentBackendChoice::Auto,
            vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
            false,
            false,
        ));
        assert!(!use_windows_presenter(
            PresentBackendChoice::Auto,
            vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
            true,
            false,
        ));
        // DXGI is untried on AMD, whose driver keeps Vulkan WSI unless asked.
        assert!(!use_windows_presenter(
            PresentBackendChoice::Auto,
            vk::DriverId::AMD_PROPRIETARY,
            false,
            false,
        ));
        assert!(use_windows_presenter(
            PresentBackendChoice::Dxgi,
            vk::DriverId::AMD_PROPRIETARY,
            false,
            false,
        ));
        // NVIDIA already layers windowed Vulkan onto zero-copy DXGI natively.
        assert!(!use_windows_presenter(
            PresentBackendChoice::Auto,
            vk::DriverId::NVIDIA_PROPRIETARY,
            false,
            false,
        ));
        // Explicit backend overrides always win regardless of fullscreen/vendor.
        assert!(use_windows_presenter(
            PresentBackendChoice::Dxgi,
            vk::DriverId::NVIDIA_PROPRIETARY,
            true,
            true,
        ));
        assert!(use_windows_presenter(
            PresentBackendChoice::Composition,
            vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
            true,
            true,
        ));
        assert!(!use_windows_presenter(
            PresentBackendChoice::Vulkan,
            vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
            false,
            false,
        ));
    }

    #[test]
    fn adaptive_handover_tracks_intel_windows_flip_vs_gdi() {
        let mut adapt = AdaptiveHandover::new(INTEL_WIN_AHEAD);
        // Post-recreate warmup frames (e.g. 15 ms fullscreen transition stalls) never flip it.
        for _ in 0..AdaptiveHandover::WARMUP {
            assert_eq!(adapt.observe(15_000_000), None);
        }
        assert_eq!(adapt.mode, Handover::BeforeEnd(INTEL_WIN_AHEAD));

        // Fullscreen Hardware: Legacy Flip (~43 us gap) with isolated >3 ms hitches stays on BeforeEnd.
        for i in 0..48 {
            let sample = if i % 8 == 0 { 12_000_000 } else { 43_000 };
            assert_eq!(adapt.observe(sample), None);
        }
        assert_eq!(adapt.mode, Handover::BeforeEnd(INTEL_WIN_AHEAD));

        // Bimodal wakeup jitter on heavy fullscreen frames (alternating 55 us / 650 us)
        // keeps p25 low and never false-triggers AfterEnd.
        for i in 0..64 {
            let sample = if i % 2 == 0 { 55_000 } else { 650_000 };
            assert_eq!(adapt.observe(sample), None);
        }
        assert_eq!(adapt.mode, Handover::BeforeEnd(INTEL_WIN_AHEAD));

        // Small windowed GDI (~340 us p25 / ~420 us median) also stays on BeforeEnd.
        for i in 0..64 {
            let sample = if i % 3 == 0 { 1_100_000 } else { 350_000 };
            assert_eq!(adapt.observe(sample), None);
        }
        assert_eq!(adapt.mode, Handover::BeforeEnd(INTEL_WIN_AHEAD));

        // Maximised Composed: Copy with GPU GDI (~950 us gap on every frame) switches to
        // AfterEnd after two consecutive high-p25 & high-median windows.
        let mut switched = None;
        for _ in 0..32 {
            if let Some(m) = adapt.observe(950_000) {
                switched = Some(m);
            }
        }
        assert_eq!(switched, Some(Handover::AfterEnd));
        assert_eq!(adapt.mode, Handover::AfterEnd);

        // Cooldown suppresses oscillation right after a switch.
        for _ in 0..32 {
            assert_eq!(adapt.observe(350_000), None);
        }
        // Sustained flip-like gap (e.g. focus returning to fullscreen) re-enables BeforeEnd.
        let mut back = None;
        for _ in 0..64 {
            if let Some(m) = adapt.observe(350_000) {
                back = Some(m);
            }
        }
        assert_eq!(back, Some(Handover::BeforeEnd(INTEL_WIN_AHEAD)));
        assert_eq!(adapt.mode, Handover::BeforeEnd(INTEL_WIN_AHEAD));
    }

    #[test]
    fn resolve_before_end_cancels_wddm_lag_and_bounds_drift() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        // Normal WDDM lag (2 ms): trust timestamp-propagated estimate.
        let done = now + ms(10);
        let est = done - ms(2);
        assert_eq!(resolve_before_end(Some(done), Some(est)), Some(est));
        // Estimate ahead of CPU observation is clamped to `done`.
        assert_eq!(
            resolve_before_end(Some(done), Some(done + ms(1))),
            Some(done)
        );
        // Drift further than MAX_TIMELINE_NOTIFY_LAG is bounded at `done - MAX_TIMELINE_NOTIFY_LAG`.
        assert_eq!(
            resolve_before_end(Some(done), Some(done - ms(6))),
            Some(done - MAX_TIMELINE_NOTIFY_LAG)
        );
        // Without timestamps, falls back to `done`; without `done`, uses `est`.
        assert_eq!(resolve_before_end(Some(done), None), Some(done));
        assert_eq!(resolve_before_end(None, Some(est)), Some(est));
        assert_eq!(resolve_before_end(None, None), None);
    }

    #[test]
    fn a_sleep_leaves_room_for_how_late_the_system_wakes() {
        let us = Duration::from_micros;
        let spin = us(300);
        let mut late = SleepLate::default();
        // Woken on time (Linux): only the time polled in any case is left.
        assert_eq!(late.sleep(us(1000), spin, true), Some(us(700)));
        late.record(us(700), us(705));
        late.record(us(700), us(708));
        assert_eq!(late.sleep(us(1000), spin, true), Some(us(700)));
        assert_eq!(late.sleep(us(300), spin, true), None);
        // Woken up to half a millisecond late (Windows): that much sooner.
        late.record(us(700), us(1190));
        late.record(us(700), us(1200));
        assert_eq!(late.sleep(us(1000), spin, true), Some(us(510)));
        assert_eq!(late.sleep(us(400), spin, true), None);
        // Two hitches don't take the sleep away for good.
        late.record(us(700), us(9000));
        late.record(us(700), us(9000));
        assert_eq!(late.sleep(us(1001), spin, true), Some(us(1)));
        for _ in 0..SleepLate::FORGET {
            assert_eq!(late.sleep(us(900), spin, false), None);
            assert_eq!(late.sleep(us(900), spin, true), None);
        }
        assert_eq!(late.sleep(us(900), spin, true), Some(us(600)));
    }

    #[test]
    fn the_gap_between_frames_survives_the_counters_wrap() {
        assert_eq!(gap_ticks(100, 130, 64), 30);
        assert_eq!(gap_ticks((1 << 36) - 10, 20, 36), 30);
        // The next frame began before this one had ended.
        assert_eq!(gap_ticks(130, 100, 64), 0);
        assert_eq!(gap_ticks(20, (1 << 36) - 10, 36), 0);
    }

    #[test]
    fn lead_is_the_second_longest_recent_frame() {
        let us = Duration::from_micros;
        let mut lead = LeadEstimator::default();
        assert_eq!(lead.estimate(), Duration::ZERO);
        lead.record(us(60));
        assert_eq!(lead.estimate(), us(60));
        lead.record(us(80));
        assert_eq!(lead.estimate(), us(60));
        // One hitch among ordinary frames is left out; a second long frame counts.
        for v in [62, 61, 3000, 64, 63, 60] {
            lead.record(us(v));
        }
        assert_eq!(lead.estimate(), us(80));
        lead.record(us(90));
        lead.record(us(2000));
        assert_eq!(lead.estimate(), us(2000));
        // The window forgets: eight ordinary frames later the hitches are gone.
        for _ in 0..LEAD_WINDOW {
            lead.record(us(70));
        }
        assert_eq!(lead.estimate(), us(70));
    }

    #[test]
    fn wait_wall_ignores_isolated_spikes_and_tracks_sustained_floor() {
        let us = Duration::from_micros;
        let ms = Duration::from_millis;
        let mut est = WallWaitEstimator::default();
        assert_eq!(est.estimate(), Duration::ZERO);
        // Discrete GPU at 130 us with an isolated 1.5 ms PRIME spike stays at 130 us.
        est.record(us(130));
        est.record(us(135));
        est.record(us(130));
        est.record(us(1500));
        assert_eq!(est.estimate(), us(130));
        // Sustained 4 ms iGPU/compositor floor raises the discrete windowed min once 4 fill.
        for _ in 0..WALL_WAIT_WINDOW {
            est.record(ms(4));
        }
        assert_eq!(est.estimate(), ms(4));
        // A faster frame lowers the discrete floor immediately so we don't oversleep.
        est.record(ms(2));
        assert_eq!(est.estimate(), ms(2));
    }

    #[test]
    fn wait_wall_igpu_second_smallest_of_four_rejects_single_dip_and_spikes() {
        let ms = Duration::from_millis;
        let us = Duration::from_micros;
        let mut est = WallWaitEstimator::default();
        assert_eq!(est.estimate_igpu(), Duration::ZERO);
        // 1 lo (3.0 ms) + 3 hi (4.3 ms) frames in window of 4: 2nd-smallest picks 4.3 ms.
        est.record(ms(3));
        for _ in 0..3 {
            est.record(us(4300));
        }
        assert_eq!(est.estimate_igpu(), us(4300));
        // Alternating 2 lo + 2 hi frames: 2nd-smallest picks lo (3.0 ms) to keep core hot.
        est.record(ms(3));
        est.record(ms(3));
        assert_eq!(est.estimate_igpu(), ms(3));
        // Unimodal hi jitter [6.4..6.7 ms] picks 2nd-smallest (6.5 ms) so gpu_spin wakes early.
        let mut jitter = WallWaitEstimator::default();
        for v in [6400, 6500, 6600, 6700] {
            jitter.record(us(v));
        }
        assert_eq!(jitter.estimate_igpu(), us(6500));
    }

    #[test]
    fn stage_time_extraction_prefers_visible_over_earlier_stages() {
        let stages = [
            vk::PresentStageTimeEXT::default()
                .stage(vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END)
                .time(1_000),
            vk::PresentStageTimeEXT::default()
                .stage(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT)
                .time(3_000),
            vk::PresentStageTimeEXT::default()
                .stage(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE)
                .time(4_000),
        ];
        assert_eq!(extract_stage_times(&stages), (Some(4_000), Some(1_000)));
        assert_eq!(
            extract_stage_times(&stages[..2]),
            (Some(3_000), Some(1_000))
        );
        assert_eq!(
            extract_stage_times(&stages[..1]),
            (Some(1_000), Some(1_000))
        );
        assert_eq!(extract_stage_times(&[]), (None, None));
        // UINT64_MAX signals an unavailable stage timestamp and must be ignored.
        let unavail = [
            vk::PresentStageTimeEXT::default()
                .stage(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE)
                .time(u64::MAX),
            vk::PresentStageTimeEXT::default()
                .stage(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT)
                .time(2_500),
        ];
        assert_eq!(extract_stage_times(&unavail), (Some(2_500), None));
    }

    #[test]
    fn missed_refresh_counter_tolerates_jitter_and_counts_dropped_cycles() {
        let r = 16_666_667; // 60 Hz
        assert_eq!(missed_refresh_count(r, r), 0);
        assert_eq!(missed_refresh_count(r + r / 3, r), 0);
        assert_eq!(missed_refresh_count(2 * r, r), 1);
        assert_eq!(missed_refresh_count(3 * r, r), 2);
        assert_eq!(missed_refresh_count(2 * r, 0), 0);
    }
}
