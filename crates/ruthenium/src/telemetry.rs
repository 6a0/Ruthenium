//! What a run measures about itself: where each frame's main-thread time went, an optional
//! line per frame, and the summary `cargo xtask bench` reads.
//!
//! A frame is known by its number in the frame loop. The time input was sampled, the
//! phases, the acquire and the GPU time read back a frame or two later all carry it.

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use ruthenium_gpu::{
    Acquired, DeviceCaps, FrameCounters, FrameTimings, GpuTime, MemoryReport, PoolStats,
    PresentPolicy, StreamCheckReport, SwapchainInfo, UploadStats,
};
use ruthenium_render::{FrameTimes, Summary, WorldTimes};
use serde_json::{Value, json};

/// The parts of a frame on the main thread, in the order they happen.
pub const LIMITER: usize = 0;
pub const GOVERNOR: usize = 1;
pub const EVENTS: usize = 2;
pub const GAME: usize = 3;
pub const GUI: usize = 4;
pub const RECORD: usize = 5;
pub const BEGIN_WAIT: usize = 6;
pub const RECREATE: usize = 7;
pub const ACQUIRE: usize = 8;
pub const SUBMIT: usize = 9;
pub const PRESENT: usize = 10;
pub const WORK: usize = 11;
pub const WORLD_STAGE: usize = 12;
pub const WORLD_DRAW: usize = 13;
/// The first of the world's parts (`ruthenium_render::part`), which follow in its order.
pub const WORLD_PARTS: usize = 14;
pub const PHASE_COUNT: usize = WORLD_PARTS + ruthenium_render::part::COUNT;

/// Their names in the summary and the frame log:
/// - `limiter`: sleeping to the frame limiter's deadline;
/// - `governor`: waiting for the GPU to finish earlier frames, before input is sampled;
/// - `events`: draining events and handing input on;
/// - `game`: the game's frame (packets, ticks, settings);
/// - `gui`: building the GUI's draw list;
/// - `record`: the render call, less the five calls that follow;
/// - `begin_wait`, `recreate`, `acquire`, `submit`, `present`: waiting for the frame
///   slot, rebuilding the swapchain, and the three Vulkan calls;
/// - `work`: events, game, GUI, record and submit: the thread's own work, without waits;
/// - `world_stage`, `world_draw`: the terrain's part of `record`: taking in what
///   changed and the finished meshes and staging their uploads; and choosing the
///   sections in view and recording their draws;
/// - `stage_…`, `gather_…`, `draw_…`: those two by what they were spent on
///   (`ruthenium_render::part`), with `--frame-parts on`; zeros without.
pub const PHASE_NAMES: [&str; PHASE_COUNT] = {
    let mut names = [""; PHASE_COUNT];
    let mut i = 0;
    while i < WORLD_PARTS {
        names[i] = MAIN_PHASES[i];
        i += 1;
    }
    while i < PHASE_COUNT {
        names[i] = ruthenium_render::part::NAMES[i - WORLD_PARTS];
        i += 1;
    }
    names
};
const MAIN_PHASES: [&str; WORLD_PARTS] = [
    "limiter",
    "governor",
    "events",
    "game",
    "gui",
    "record",
    "begin_wait",
    "recreate",
    "acquire",
    "submit",
    "present",
    "work",
    "world_stage",
    "world_draw",
];

/// Frame intervals kept one by one for a route's summary before the list has to grow:
/// two minutes at 2,000 frames a second.
const INTERVALS: usize = 1 << 18;

/// Frames the log holds: allocated at once, so logging never allocates in a frame.
const LOG_FRAMES: usize = 1 << 20;

/// When each part of one frame started on the main thread.
#[derive(Clone, Copy, Debug)]
pub struct Marks {
    /// The process's start: the log's time zero.
    pub started: Instant,
    pub limiter: Instant,
    pub governor: Instant,
    /// Input was sampled here: the frame shows nothing newer.
    pub input: Instant,
    pub game: Instant,
    pub gui: Instant,
    pub render: Instant,
    /// The present call has returned.
    pub end: Instant,
}

/// One frame.
#[derive(Clone, Copy, Debug)]
pub struct FrameSample {
    pub frame: u64,
    /// When input was sampled, since the process started.
    pub input_ns: u64,
    /// From sampling input to the present call returning.
    pub cpu_ns: u64,
    /// Since the frame presented before this one (0: none, or this one was not presented).
    pub interval_ns: u64,
    /// GPU time, once it has been read back (0 until then).
    pub gpu_ns: u64,
    pub phases: [u64; PHASE_COUNT],
    pub acquired: Acquired,
    pub presented: bool,
    pub swapchains: u32,
}

impl Default for FrameSample {
    fn default() -> FrameSample {
        FrameSample {
            frame: 0,
            input_ns: 0,
            cpu_ns: 0,
            interval_ns: 0,
            gpu_ns: 0,
            phases: [0; PHASE_COUNT],
            acquired: Acquired::default(),
            presented: false,
            swapchains: 0,
        }
    }
}

fn ns(d: Duration) -> u64 {
    d.as_nanos() as u64
}

impl FrameSample {
    pub fn new(
        m: &Marks,
        t: &FrameTimings,
        world: WorldTimes,
        presented: bool,
        interval_ns: u64,
    ) -> FrameSample {
        let mut phases = [0u64; PHASE_COUNT];
        phases[WORLD_STAGE] = world.stage_ns;
        phases[WORLD_DRAW] = world.draw_ns;
        phases[WORLD_PARTS..].copy_from_slice(&world.parts);
        phases[LIMITER] = ns(m.governor - m.limiter);
        phases[GOVERNOR] = ns(m.input - m.governor);
        phases[EVENTS] = ns(m.game - m.input);
        phases[GAME] = ns(m.gui - m.game);
        phases[GUI] = ns(m.render - m.gui);
        phases[BEGIN_WAIT] = t.begin_wait_ns;
        phases[RECREATE] = t.recreate_ns;
        phases[ACQUIRE] = t.acquire_ns;
        phases[SUBMIT] = t.submit_ns;
        phases[PRESENT] = t.present_ns;
        let calls = t.begin_wait_ns + t.recreate_ns + t.acquire_ns + t.submit_ns + t.present_ns;
        phases[RECORD] = ns(m.end - m.render).saturating_sub(calls);
        phases[WORK] =
            phases[EVENTS] + phases[GAME] + phases[GUI] + phases[RECORD] + phases[SUBMIT];
        FrameSample {
            frame: t.frame,
            input_ns: ns(m.input - m.started),
            cpu_ns: ns(m.end - m.input),
            interval_ns,
            gpu_ns: 0,
            phases,
            acquired: t.acquired,
            presented,
            swapchains: t.swapchains,
        }
    }
}

/// A run's statistics after warm-up, and its frame log if one was asked for.
#[derive(Debug)]
pub struct Telemetry {
    pub interval: FrameTimes,
    pub cpu: FrameTimes,
    pub gpu: FrameTimes,
    pub phases: [FrameTimes; PHASE_COUNT],
    /// Time from one frame sampling its input to the next doing so (frames of a hidden or
    /// covered window, which are throttled, left out): how promptly events are handled.
    pub event_gap: FrameTimes,
    /// Frames rendered, those of them that presented nothing, and the time those took,
    /// warm-up included.
    pub frames: u64,
    pub skipped: u64,
    pub skipped_ns: u64,
    log: Option<Vec<FrameSample>>,
    /// Frames the log had no room for.
    unlogged: u64,
    /// Every measured frame interval in nanoseconds, in order, if they are kept: what a
    /// route's summary carries, as the vanilla bench client's does.
    intervals: Option<Vec<u64>>,
}

impl Telemetry {
    /// `log`: keep a line per frame for [`Self::write_log`]. `intervals`: keep every
    /// measured frame interval for the summary.
    pub fn new(log: bool, intervals: bool) -> Telemetry {
        Telemetry {
            intervals: intervals.then(|| Vec::with_capacity(INTERVALS)),
            interval: FrameTimes::unbounded(),
            cpu: FrameTimes::unbounded(),
            gpu: FrameTimes::unbounded(),
            phases: std::array::from_fn(|_| FrameTimes::unbounded()),
            event_gap: FrameTimes::unbounded(),
            frames: 0,
            skipped: 0,
            skipped_ns: 0,
            log: log.then(|| Vec::with_capacity(LOG_FRAMES)),
            unlogged: 0,
        }
    }

    /// Adds a frame: to the log always, to the statistics once `measuring`.
    pub fn frame(&mut self, s: &FrameSample, measuring: bool) {
        self.frames += 1;
        if !s.presented {
            self.skipped += 1;
            self.skipped_ns += s.phases[LIMITER] + s.phases[GOVERNOR] + s.cpu_ns;
        }
        if let Some(log) = &mut self.log {
            if log.len() < log.capacity() {
                log.push(*s);
            } else {
                self.unlogged += 1;
            }
        }
        if !measuring {
            return;
        }
        if s.interval_ns > 0 {
            self.interval.push(s.interval_ns);
            if let Some(list) = &mut self.intervals {
                list.push(s.interval_ns);
            }
        }
        self.cpu.push(s.cpu_ns);
        for (series, &v) in self.phases.iter_mut().zip(&s.phases) {
            series.push(v);
        }
    }

    /// Adds the time since the frame before this one sampled its input.
    pub fn event_gap(&mut self, ns: u64, measuring: bool) {
        if measuring {
            self.event_gap.push(ns);
        }
    }

    /// Adds the GPU time of an earlier frame, to that frame's line in the log.
    pub fn gpu_time(&mut self, g: GpuTime, measuring: bool) {
        if measuring {
            self.gpu.push(g.nanos);
        }
        // Frame numbers run without gaps, so the frame's place follows from the first.
        if let Some(log) = &mut self.log
            && let Some(first) = log.first().map(|s| s.frame)
            && let Some(s) = g
                .frame
                .checked_sub(first)
                .and_then(|i| log.get_mut(i as usize))
            && s.frame == g.frame
        {
            s.gpu_ns = g.nanos;
        }
    }

    /// Writes the log as CSV: a line per frame, times in nanoseconds.
    pub fn write_log(&self, path: &Path) -> std::io::Result<()> {
        let Some(log) = &self.log else {
            return Ok(());
        };
        let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
        write!(out, "frame,input_ns,interval_ns,cpu_ns,gpu_ns")?;
        for name in PHASE_NAMES {
            write!(out, ",{name}_ns")?;
        }
        writeln!(out, ",acquired,presented,swapchains")?;
        for s in log {
            write!(
                out,
                "{},{},{},{},{}",
                s.frame, s.input_ns, s.interval_ns, s.cpu_ns, s.gpu_ns
            )?;
            for v in s.phases {
                write!(out, ",{v}")?;
            }
            writeln!(
                out,
                ",{},{},{}",
                s.acquired.name(),
                u8::from(s.presented),
                s.swapchains
            )?;
        }
        if self.unlogged > 0 {
            eprintln!(
                "[ruthenium] the frame log is full: {} later frames are not in it",
                self.unlogged
            );
        }
        out.flush()
    }

    /// One line on where the main thread's time went.
    pub fn main_thread_line(&self, c: &FrameCounters) -> String {
        let p = |i: usize| self.phases[i].summary();
        let (work, governor, acquire, present) = (p(WORK), p(GOVERNOR), p(ACQUIRE), p(PRESENT));
        let events = self.event_gap.summary();
        format!(
            "main thread: work p50 {:.3} ms, p99 {:.3} ms; governor p50 {:.3} ms; acquire p50 {:.3} ms, p99 {:.3} ms, max {:.2} ms; present p50 {:.3} ms, p99 {:.3} ms; events every {:.3} ms, p99 {:.2} ms, max {:.2} ms; {} of {} frames without a present ({:.0} ms); {} images ({} suboptimal), {} timeouts, {} not ready, {} out of date, {} frames without a surface, {} swapchains",
            work.p50_ms,
            work.p99_ms,
            governor.p50_ms,
            acquire.p50_ms,
            acquire.p99_ms,
            acquire.max_ms,
            present.p50_ms,
            present.p99_ms,
            events.p50_ms,
            events.p99_ms,
            events.max_ms,
            self.skipped,
            self.frames,
            self.skipped_ns as f64 / 1e6,
            c.images,
            c.suboptimal,
            c.timeouts,
            c.not_ready,
            c.out_of_date + c.present_out_of_date,
            c.no_surface,
            c.swapchains
        )
    }

    /// The run summary `cargo xtask bench` reads (times in milliseconds, sizes in bytes).
    pub fn bench_json(&self, run: &RunInfo<'_>) -> String {
        let phases: serde_json::Map<String, Value> = PHASE_NAMES
            .iter()
            .zip(&self.phases)
            .map(|(name, s)| ((*name).to_owned(), series(&s.summary())))
            .collect();
        let c = &run.counters;
        let (rss, peak) = process_rss_kib();
        let mut v = json!({
            "version": 3,
            "scene": run.scene,
            "gpu": run.caps.name,
            "device": {
                "type": format!("{:?}", run.caps.device_type),
                "vendor_id": run.caps.vendor_id,
                "device_id": run.caps.device_id,
                "driver": run.caps.driver,
                "api": ruthenium_gpu::version_string(run.caps.api_version),
                "unified_memory": run.caps.unified_memory,
                "texture_slots": run.caps.texture_slots,
                "texture_table": run.caps.texture_table.name(),
                "texture_table_limits": {
                    "ordinary": run.caps.texture_table_limits.ordinary,
                    "update_after_bind": run.caps.texture_table_limits.update_after_bind,
                },
                "texture_slots_peak": {
                    "taken": run.textures.peak_taken,
                    "live": run.textures.peak_live,
                    "retiring": run.textures.peak_retiring,
                    "refused": run.textures.refused,
                },
                "optional_features": run.caps.optional.named().iter()
                    .filter(|(_, on)| *on)
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>(),
                "portability_subset": run.caps.portability_subset,
                "transfer_queue": run.transfer_queue,
                "swapchain_maintenance": run.caps.swapchain_maintenance.name(),
                "swapchain_maintenance_khr": run.caps.swapchain_maintenance_khr,
                "swapchain_maintenance_ext": run.caps.swapchain_maintenance_ext,
            },
            "policy": format!("{:?}", run.policy),
            "present_mode": format!("{:?}", run.swapchain.map(|s| s.present_mode).unwrap_or_default()),
            "frames_ahead": run.frames_ahead,
            "acquire_wait": run.acquire_wait,
            "fps_cap": run.fps_cap,
            "swapchain": run.swapchain.map(|s| json!({
                "width": s.extent.width,
                "height": s.extent.height,
                "format": format!("{:?}", s.format),
                "images": s.images,
            })),
            "window": {
                "points": [run.window_points.0, run.window_points.1],
                "pixels": [run.window_pixels.0, run.window_pixels.1],
            },
            "pipeline_cache": {
                "state": match run.pipeline_cache {
                    (_, _, false) => "off",
                    (_, 0, true) => "cold",
                    _ => "warm",
                },
                "interface": format!("{:016x}", run.pipeline_cache.0),
                "loaded_bytes": run.pipeline_cache.1,
            },
            "startup": {
                "window_ms": run.startup.window_ms,
                "gpu_ms": run.startup.gpu_ms,
                "renderer_ms": run.startup.renderer_ms,
                "first_frame_ms": run.startup.first_frame_ms,
                "text_ready_ms": run.startup.text_ready_ms,
            },
            "frames": self.frames,
            "skipped": self.skipped,
            "skipped_ms": self.skipped_ns as f64 / 1e6,
            "event_gap": series(&self.event_gap.summary()),
            "frame": series(&self.interval.summary()),
            "cpu": series(&self.cpu.summary()),
            "gpu_time": series(&self.gpu.summary()),
            "phases": phases,
            // A frame's mean: a zone drawn twice in a frame counts both times.
            "gpu_zones": run.gpu_zones.iter().map(|z| {
                let frames = self.interval.summary().samples.max(1) as f64;
                json!({
                    "name": z.name,
                    "zones": z.zones,
                    "mean_ms": z.total_ns as f64 / 1e6 / frames,
                    "max_ms": z.max_ns as f64 / 1e6,
                })
            }).collect::<Vec<_>>(),
            "acquire": {
                "images": c.images,
                "suboptimal": c.suboptimal,
                "timeouts": c.timeouts,
                "not_ready": c.not_ready,
                "out_of_date": c.out_of_date,
                "no_surface": c.no_surface,
            },
            "present": {
                "suboptimal": c.present_suboptimal,
                "out_of_date": c.present_out_of_date,
            },
            "swapchains": c.swapchains,
            "swapchains_destroyed": c.swapchains_destroyed,
            "retired_peak": c.retired_peak,
            "memory": {
                "rss_kib": rss,
                "rss_peak_kib": peak,
                "allocations": run.memory.allocations,
                "gpu_only": run.memory.gpu_only,
                "upload": run.memory.upload,
                "readback": run.memory.readback,
                "dynamic": run.memory.dynamic,
                // The driver's: four bytes a pixel is the least they take.
                "swapchain_estimate": run.swapchain.map(|s| {
                    u64::from(s.extent.width) * u64::from(s.extent.height) * 4 * u64::from(s.images)
                }),
                "heaps": run.memory.heaps.iter().map(|h| json!({
                    "size": h.size,
                    "device_local": h.device_local,
                    "usage": h.usage,
                    "budget": h.budget,
                })).collect::<Vec<_>>(),
            },
        });
        v["started_epoch_ms"] = json!(run.started_epoch_ms);
        v["world"] = json!(run.world);
        v["route_run"] = json!(run.route_run);
        v["throttled_frames"] = json!(run.throttled_frames);
        v["frame_intervals_ns"] = json!(self.intervals);
        format!("{v}\n")
    }
}

/// What `--exercise-streaming` saw, as the lines printed at exit: the streamed texture,
/// the worker-written blocks and their pool, and the upload ring's counters (bytes, not
/// times: the check runs under validation).
pub fn stream_check_lines(
    c: &StreamCheckReport,
    ring: &UploadStats,
    pool: &PoolStats,
    limit_hits: u64,
) -> String {
    const MIB: f64 = (1u64 << 20) as f64;
    format!(
        "[ruthenium] streaming check: {} rounds; {} texture read-backs ({:.1} MiB) compared, {} mismatched, {} frames showed an unpublished stream; first, middle and final batch deferred {}, {} and {} times; {} frames with two submissions around a deferred batch; {} replacements, the old generation read {} times meanwhile, {} replacements cancelled; cancelled before the first submit {}, during streaming {}, between release and acquire {}; {} survivors of a cancelled batch; {} rules broken\n\
         [ruthenium] streaming check, workers: {} blocks ({:.1} MiB) compared, {} mismatched; {} copied on both queues, {} slices abandoned, {} let go under their writer, {} stale handles checked, {} blocks waited for room, {} bursts refused with room kept for an urgent slice; pool: {} pages added, {} released, at most {:.1} MiB of pages and {:.1} MiB of payload, {} allocations failed ({} with enough free bytes)\n\
         [ruthenium] streaming check, ring: {:.1} MiB copied in by the render thread, {:.1} MiB written by workers, {} GPU copies ({:.1} MiB); {} copy submissions (sequence {} of {} finished), {} batches deferred ({} forced); at most {:.1} MiB of the ring in use, {} wraps ({} made by the check); {} streams begun, {} published, {} cancelled; {} tiles, {:.1} MiB submitted, {:.1} MiB dropped; {} slices granted, {} refused, at most {} out; {} frames under a paced budget, {} uploads refused by the budget",
        c.rounds,
        c.readbacks,
        c.readback_bytes as f64 / MIB,
        c.mismatches,
        c.early_publications,
        c.deferred_first,
        c.deferred_middle,
        c.deferred_final,
        c.double_submits,
        c.replacements,
        c.old_generation_reads,
        c.cancelled_replacements,
        c.cancelled_before,
        c.cancelled_during,
        c.cancelled_released,
        c.survivors,
        c.violations,
        c.blocks,
        c.block_bytes as f64 / MIB,
        c.block_mismatches,
        c.dual_blocks,
        c.abandoned,
        c.held_writers,
        c.stale_handles,
        c.refused,
        limit_hits,
        pool.pages_added,
        pool.pages_released,
        pool.peak_reserved_bytes as f64 / MIB,
        pool.peak_payload_bytes as f64 / MIB,
        pool.failures,
        pool.failures_with_space,
        ring.render_memcpy_bytes as f64 / MIB,
        ring.worker_write_bytes as f64 / MIB,
        ring.gpu_copies,
        ring.gpu_copy_bytes as f64 / MIB,
        ring.copy_submissions,
        ring.copy_completed,
        ring.copy_submitted,
        ring.deferred,
        ring.forced_deferrals,
        ring.ring_peak as f64 / MIB,
        ring.ring_wraps,
        c.wraps,
        ring.streams_begun,
        ring.streams_published,
        ring.streams_cancelled,
        ring.tiles,
        ring.tile_bytes_submitted as f64 / MIB,
        ring.tile_bytes_dropped as f64 / MIB,
        ring.reservations,
        ring.reservations_refused,
        ring.reservations_peak,
        c.paced_frames,
        ring.budget_refusals,
    )
}

/// What a run was, for its summary.
#[derive(Debug)]
pub struct RunInfo<'a> {
    /// `menu`, or `empty` for a window with only the background.
    pub scene: &'a str,
    pub caps: &'a DeviceCaps,
    pub transfer_queue: bool,
    pub policy: PresentPolicy,
    pub frames_ahead: u64,
    /// `pace`, or the longest an acquire may block.
    pub acquire_wait: &'a str,
    pub fps_cap: Option<f64>,
    pub swapchain: Option<SwapchainInfo>,
    pub window_points: (u32, u32),
    pub window_pixels: (u32, u32),
    pub startup: Startup,
    pub counters: FrameCounters,
    pub memory: MemoryReport,
    pub textures: ruthenium_gpu::TextureTableStats,
    /// The pipeline cache: its interface hash, bytes loaded at start-up, kept in a file.
    pub pipeline_cache: (u64, usize, bool),
    /// When the process started, in milliseconds since the epoch.
    pub started_epoch_ms: u64,
    /// What the terrain, its memory, the uploads and the handoff to the game thread
    /// did, for a run that drew a world.
    pub world: Option<Value>,
    /// The record of the route that was played ([`crate::route`]), if one was.
    pub route_run: Option<Value>,
    /// Measured frames that were held back because the window was hidden or covered.
    pub throttled_frames: u64,
    /// The GPU's time by zone over the measured frames, with `--frame-parts on`.
    pub gpu_zones: &'a [ruthenium_gpu::ZoneStat],
}

/// What `--adapter-report` writes: everything Ruthenium asked the GPU and what it chose
/// from the answers, for comparing devices and drivers. `vertex_layouts` are the terrain
/// vertex candidates as this device can draw them.
pub fn adapter_report(
    caps: &DeviceCaps,
    transfer_queue: bool,
    swapchain: Option<SwapchainInfo>,
    vertex_layouts: &[(&str, ruthenium_gpu::VertexLayoutCheck)],
) -> String {
    let named = |features: &[(&'static str, bool)]| -> serde_json::Map<String, Value> {
        features
            .iter()
            .map(|(name, on)| ((*name).to_owned(), json!(on)))
            .collect()
    };
    let l = &caps.descriptor_limits;
    let env = |name: &str| std::env::var(name).ok();
    let v = json!({
        "version": 1,
        "gpu": caps.name,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "device": {
            "type": format!("{:?}", caps.device_type),
            "vendor_id": caps.vendor_id,
            "device_id": caps.device_id,
            "driver_id": format!("{:?}", caps.driver_id),
            "driver": caps.driver,
            "api": ruthenium_gpu::version_string(caps.api_version),
            "unified_memory": caps.unified_memory,
            "max_image_dimension_2d": caps.max_image_dimension_2d,
            "max_memory_allocations": caps.max_memory_allocations,
            "timestamp_bits": caps.timestamp_bits,
            "transfer_family": caps.transfer_family,
            // minImageTransferGranularity of that family: what tiles of a streamed
            // image are cut to.
            "transfer_granularity": caps.transfer_family.map(|_| {
                let g = caps.transfer_granularity;
                [g.width, g.height, g.depth]
            }),
            "transfer_queue": transfer_queue,
        },
        "texture_table": {
            "slots": caps.texture_slots,
            "path": caps.texture_table.name(),
            "ordinary_limit": caps.texture_table_limits.ordinary,
            "update_after_bind_limit": caps.texture_table_limits.update_after_bind,
            "maxPerStageDescriptorSampledImages": l.per_stage_sampled_images,
            "maxDescriptorSetSampledImages": l.set_sampled_images,
            "maxPerStageResources": l.per_stage_resources,
            "maxPerStageDescriptorUpdateAfterBindSampledImages":
                l.update_after_bind_per_stage_sampled_images,
            "maxDescriptorSetUpdateAfterBindSampledImages":
                l.update_after_bind_set_sampled_images,
            "maxPerStageUpdateAfterBindResources": l.update_after_bind_per_stage_resources,
            "maxUpdateAfterBindDescriptorsInAllPools":
                l.update_after_bind_descriptors_in_all_pools,
        },
        "optional_features": named(&caps.optional.named()),
        "max_sampler_anisotropy": caps.max_sampler_anisotropy,
        "portability_subset": caps.portability.map(|p| json!({
            "features": named(&p.named()),
            "minVertexInputBindingStrideAlignment": p.min_vertex_stride_alignment,
        })),
        "vertex_layouts": vertex_layouts.iter().map(|(name, c)| json!({
            "name": name,
            "bytes": c.bytes,
            "stride": c.stride,
            "usable": c.usable(),
            "unsupported_formats": c.unsupported.iter().map(|f| format!("{f:?}")).collect::<Vec<_>>(),
            "beyond_stride": c.beyond_stride,
        })).collect::<Vec<_>>(),
        "extensions": {
            "swapchain_maintenance": caps.swapchain_maintenance.name(),
            "swapchain_maintenance_khr": caps.swapchain_maintenance_khr,
            "swapchain_maintenance_ext": caps.swapchain_maintenance_ext,
            "present_id": caps.present_id,
            "present_wait": caps.present_wait,
            "present_id2": caps.present_id2,
            "present_wait2": caps.present_wait2,
            "present_timing": caps.present_timing,
            "memory_budget": caps.memory_budget,
            "calibrated_timestamps": caps.calibrated_timestamps,
            "low_latency2": caps.low_latency2,
            "anti_lag": caps.anti_lag,
        },
        "swapchain": swapchain.map(|s| json!({
            "width": s.extent.width,
            "height": s.extent.height,
            "format": format!("{:?}", s.format),
            "present_mode": format!("{:?}", s.present_mode),
            "images": s.images,
        })),
        // What shapes the answers from outside: a driver filter for the Vulkan loader,
        // and whether MoltenVK was told to use Metal argument buffers (which is what
        // raises its sampled-image limits).
        "environment": {
            "VK_LOADER_DRIVERS_SELECT": env("VK_LOADER_DRIVERS_SELECT"),
            "VK_DRIVER_FILES": env("VK_DRIVER_FILES"),
            "MVK_CONFIG_USE_METAL_ARGUMENT_BUFFERS": env("MVK_CONFIG_USE_METAL_ARGUMENT_BUFFERS"),
        },
    });
    serde_json::to_string_pretty(&v).expect("a JSON value serialises")
}

/// Milliseconds from the process's start to each start-up milestone.
#[derive(Clone, Copy, Debug, Default)]
pub struct Startup {
    pub window_ms: f64,
    /// The Vulkan device exists.
    pub gpu_ms: f64,
    /// The renderer exists: swapchain made, pipelines built.
    pub renderer_ms: f64,
    pub first_frame_ms: Option<f64>,
    /// The menus have faded in.
    pub text_ready_ms: Option<f64>,
}

fn series(s: &Summary) -> Value {
    json!({
        "samples": s.samples,
        "mean": s.mean_ms,
        "p50": s.p50_ms,
        "p99": s.p99_ms,
        "p999": s.p999_ms,
        "max": s.max_ms,
    })
}

/// This process's resident memory now and at its peak, in KiB (Linux; elsewhere none).
fn process_rss_kib() -> (Option<u64>, Option<u64>) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    (status_kib(&status, "VmRSS:"), status_kib(&status, "VmHWM:"))
}

fn status_kib(status: &str, key: &str) -> Option<u64> {
    let line = status.lines().find(|l| l.starts_with(key))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(started: Instant) -> Marks {
        let at = |us: u64| started + Duration::from_micros(us);
        Marks {
            started,
            limiter: at(1000),
            governor: at(1100),
            input: at(1400),
            game: at(1450),
            gui: at(1470),
            render: at(1500),
            end: at(2000),
        }
    }

    fn timings() -> FrameTimings {
        FrameTimings {
            frame: 7,
            begin_wait_ns: 10_000,
            recreate_ns: 0,
            acquire_ns: 100_000,
            acquired: Acquired::Image,
            submit_ns: 40_000,
            present_ns: 50_000,
            swapchains: 1,
        }
    }

    #[test]
    fn a_frame_splits_into_its_phases() {
        let mut world = WorldTimes {
            stage_ns: 7_000,
            draw_ns: 90_000,
            ..WorldTimes::default()
        };
        world.parts[ruthenium_render::part::DRAW_MODELS] = 1_234;
        let s = FrameSample::new(&marks(Instant::now()), &timings(), world, true, 600_000);
        assert_eq!(
            (s.phases[WORLD_STAGE], s.phases[WORLD_DRAW]),
            (7_000, 90_000)
        );
        let models = PHASE_NAMES
            .iter()
            .position(|n| *n == "draw_models")
            .unwrap();
        assert_eq!(s.phases[models], 1_234);
        assert_eq!(PHASE_NAMES[WORLD_DRAW], "world_draw");
        assert_eq!(s.frame, 7);
        assert_eq!(s.input_ns, 1_400_000);
        assert_eq!(s.cpu_ns, 600_000);
        assert_eq!(s.phases[LIMITER], 100_000);
        assert_eq!(s.phases[GOVERNOR], 300_000);
        assert_eq!(s.phases[EVENTS], 50_000);
        assert_eq!(s.phases[GAME], 20_000);
        assert_eq!(s.phases[GUI], 30_000);
        // The render call took 500 µs, 200 µs of it in the five calls.
        assert_eq!(s.phases[RECORD], 300_000);
        assert_eq!(s.phases[WORK], 50_000 + 20_000 + 30_000 + 300_000 + 40_000);
        // What follows input adds up to the frame's CPU time.
        let after_input: u64 = s.phases[EVENTS..=PRESENT].iter().sum();
        assert_eq!(after_input, s.cpu_ns);
    }

    #[test]
    fn statistics_start_after_warm_up_and_the_log_takes_gpu_times() {
        let started = Instant::now();
        let mut t = Telemetry::new(true, true);
        for frame in 5..9 {
            let mut timing = timings();
            timing.frame = frame;
            let s = FrameSample::new(
                &marks(started),
                &timing,
                WorldTimes::default(),
                frame != 6,
                600_000 + frame,
            );
            t.frame(&s, frame >= 7);
        }
        // Only measured intervals are kept, in order.
        assert_eq!(t.intervals.as_deref(), Some(&[600_007, 600_008][..]));
        assert_eq!((t.frames, t.skipped), (4, 1));
        // The skipped frame's whole turn of the loop: limiter, governor and the rest.
        assert_eq!(t.skipped_ns, 100_000 + 300_000 + 600_000);
        assert_eq!(t.cpu.len(), 2);
        assert_eq!(t.phases[ACQUIRE].len(), 2);
        t.gpu_time(
            GpuTime {
                frame: 6,
                nanos: 123,
            },
            false,
        );
        t.gpu_time(
            GpuTime {
                frame: 8,
                nanos: 456,
            },
            true,
        );
        // Frames the log never saw change nothing.
        t.gpu_time(GpuTime { frame: 4, nanos: 1 }, true);
        t.gpu_time(
            GpuTime {
                frame: 99,
                nanos: 1,
            },
            true,
        );
        let log = t.log.as_ref().unwrap();
        let gpu: Vec<u64> = log.iter().map(|s| s.gpu_ns).collect();
        assert_eq!(gpu, [0, 123, 0, 456]);
        assert_eq!(t.gpu.len(), 3);
    }

    #[test]
    fn the_summary_is_json_with_every_phase() {
        let mut t = Telemetry::new(false, false);
        let s = FrameSample::new(
            &marks(Instant::now()),
            &timings(),
            WorldTimes::default(),
            true,
            600_000,
        );
        t.frame(&s, true);
        let caps = DeviceCaps {
            name: "A \"quoted\" GPU".into(),
            ..DeviceCaps::default()
        };
        let text = t.bench_json(&RunInfo {
            scene: "menu",
            caps: &caps,
            transfer_queue: false,
            policy: PresentPolicy::NoVSync,
            frames_ahead: 1,
            acquire_wait: "100 ms",
            fps_cap: None,
            swapchain: None,
            window_points: (854, 480),
            window_pixels: (1708, 960),
            startup: Startup::default(),
            counters: FrameCounters::default(),
            memory: MemoryReport::default(),
            textures: ruthenium_gpu::TextureTableStats::default(),
            pipeline_cache: (0xABCD, 0, true),
            started_epoch_ms: 1_795_000_000_000,
            world: Some(json!({ "draws": "mdi" })),
            route_run: None,
            throttled_frames: 0,
            gpu_zones: &[],
        });
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["device"]["texture_table"], "ordinary");
        assert_eq!(v["pipeline_cache"]["state"], "cold");
        let report = adapter_report(
            &caps,
            false,
            None,
            &[(
                "terrain 16 B",
                ruthenium_gpu::VertexLayoutCheck {
                    bytes: 16,
                    stride: 16,
                    unsupported: Vec::new(),
                    beyond_stride: false,
                },
            )],
        );
        let r: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(r["gpu"], "A \"quoted\" GPU");
        assert_eq!(r["texture_table"]["path"], "ordinary");
        assert_eq!(r["optional_features"]["multiDrawIndirect"], false);
        assert_eq!(r["portability_subset"], Value::Null);
        assert_eq!(r["vertex_layouts"][0]["stride"], 16);
        assert_eq!(r["vertex_layouts"][0]["usable"], true);
        assert_eq!(v["pipeline_cache"]["interface"], "000000000000abcd");
        assert_eq!(v["gpu"], "A \"quoted\" GPU");
        assert_eq!(v["frames_ahead"], 1);
        assert_eq!(v["world"]["draws"], "mdi");
        assert_eq!(v["route_run"], Value::Null);
        assert_eq!(v["frame_intervals_ns"], Value::Null);
        assert_eq!(v["frame"]["samples"], 1);
        for name in PHASE_NAMES {
            assert_eq!(v["phases"][name]["samples"], 1, "{name}");
        }
        assert!((v["phases"]["acquire"]["p50"].as_f64().unwrap() - 0.1).abs() < 0.001);
        assert_eq!(
            status_kib("VmHWM:\t  2048 kB\nVmRSS:\t  1024 kB\n", "VmRSS:"),
            Some(1024)
        );
    }
}
