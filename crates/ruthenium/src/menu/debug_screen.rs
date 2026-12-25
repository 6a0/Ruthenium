//! The debug screen (F3): which of its entries and charts show, the lines the entries
//! make of the game's state (vanilla's `DebugEntry*` classes), and the screen that
//! chooses the entries (F3 + F6, `DebugOptionsScreen`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ruthenium_gpu::vk;
use ruthenium_protocol::text::{Lang, WithKeys, key_name};
use ruthenium_render::clouds::CloudMode;
use ruthenium_render::{Renderer, TerrainShader};
use ruthenium_sim::debug_screen::{
    CHUNK_BORDERS, CROSSHAIR, DebugDisplay, DebugEntries, DebugReadings, DebugWants, ENTRIES,
    HITBOXES, LookedAt, Samples,
};
use ruthenium_sim::scene::Frame;
use ruthenium_ui::hud::debug_screen::{DebugCharts, DebugScreenView};
use ruthenium_ui::modern::{DebugOptionsEvent, DebugOptionsKey, DebugOptionsScreen};

use super::*;

/// How often the memory is read again.
const MEMORY_EVERY: Duration = Duration::from_millis(500);
const MIB: u64 = 1 << 20;

/// The chart that is up, of those the keys F3 + 2, 3 and 4 toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Chart {
    Fps,
    Network,
    Lightmap,
}

/// What the lines last put together were of.
#[derive(Debug, Clone, PartialEq)]
struct Made {
    epoch: u64,
    ticks: u64,
    settings: u64,
    chart: Option<Chart>,
    size: (u32, u32),
}

/// The debug screen's state.
#[derive(Debug, Default)]
pub(super) struct DebugScreenState {
    chart: Option<Chart>,
    /// The last frames' times in nanoseconds.
    frames: Samples<i64>,
    fps: f32,
    /// The GPU's share of the frames' time, in percent.
    gpu_share: f64,
    refresh_hz: Option<f32>,
    /// The processor's threads and name.
    cpu: Option<(usize, String)>,
    /// The memory of the process and on the GPU, in bytes, and when it was read.
    memory: Option<(Instant, u64, u64)>,
    made: Option<Made>,
}

/// What the entries read besides the frame.
struct Sources<'a> {
    readings: &'a DebugReadings,
    settings: &'a Settings,
    state: &'a DebugScreenState,
    renderer: &'a Renderer,
    /// The sounds playing, static and streaming.
    voices: (usize, usize),
    pixel_size: (u32, u32),
    window_size: (u32, u32),
}

/// The type's name in `system_specs` (`GpuInfo`'s).
fn gpu_kind(kind: vk::PhysicalDeviceType) -> &'static str {
    match kind {
        vk::PhysicalDeviceType::INTEGRATED_GPU => " (iGPU)",
        vk::PhysicalDeviceType::DISCRETE_GPU => " (dGPU)",
        vk::PhysicalDeviceType::VIRTUAL_GPU => " (vGPU)",
        vk::PhysicalDeviceType::CPU => " (software)",
        _ => "",
    }
}

/// `part` of `whole` in percent, rounded. (The game cuts the fraction off, of a heap of a
/// few GiB; of all the machine's memory that would often read 0%.)
fn percent(part: u64, whole: u64) -> u64 {
    let whole = whole.max(1);
    (part * 100 + whole / 2) / whole
}

/// `Mth.wrapDegrees`.
fn wrap_degrees(angle: f32) -> f32 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

fn vendor(id: u32) -> String {
    match id {
        0x1002 => "AMD".to_owned(),
        0x106B => "Apple".to_owned(),
        0x10DE => "NVIDIA".to_owned(),
        0x13B5 => "ARM".to_owned(),
        0x5143 => "Qualcomm".to_owned(),
        0x8086 => "Intel".to_owned(),
        0x1_0005 => "Mesa".to_owned(),
        _ => format!("{id:#x}"),
    }
}

fn present_mode(mode: Option<vk::PresentModeKHR>) -> &'static str {
    match mode {
        Some(vk::PresentModeKHR::IMMEDIATE) => " (immediate)",
        Some(vk::PresentModeKHR::MAILBOX) => " (mailbox)",
        Some(vk::PresentModeKHR::FIFO) => " (fifo)",
        Some(vk::PresentModeKHR::FIFO_RELAXED) => " (fifo relaxed)",
        _ => "",
    }
}

/// Where the camera's entity is and how it is turned (y, x).
fn camera_entity(frame: &Frame) -> ([f64; 3], f32, f32) {
    let other = frame
        .camera_entity
        .and_then(|id| frame.entities.iter().find(|e| e.id == id));
    match other {
        Some(e) => (e.position, e.y_rot, e.x_rot),
        None => {
            let p = &frame.player;
            (p.position, p.y_rot, p.x_rot)
        }
    }
}

/// `DebugEntryPosition`.
fn position_lines([x, y, z]: [f64; 3], y_rot: f32, x_rot: f32, dimension: &str) -> [String; 5] {
    let [bx, by, bz] = [x, y, z].map(|v| v.floor() as i32);
    let (cx, cz) = (bx >> 4, bz >> 4);
    let (direction, towards) = match (f64::from(y_rot) / 90.0 + 0.5).floor() as i64 & 3 {
        0 => ("south", "Towards positive Z"),
        1 => ("west", "Towards negative X"),
        2 => ("north", "Towards negative Z"),
        _ => ("east", "Towards positive X"),
    };
    [
        format!("XYZ: {x:.3} / {y:.5} / {z:.3}"),
        format!("Block: {bx} {by} {bz}"),
        format!(
            "Chunk: {cx} {} {cz} [{} {} in r.{}.{}.mca]",
            by >> 4,
            cx & 31,
            cz & 31,
            cx >> 5,
            cz >> 5
        ),
        format!(
            "Facing: {direction} ({towards}) ({:.1} / {:.1})",
            wrap_degrees(y_rot),
            wrap_degrees(x_rot)
        ),
        format!("{dimension} FC: 0"),
    ]
}

/// `DebugEntryLookingAt`'s lines: where, what, and its properties.
fn looked_at(what: &str, l: &LookedAt) -> Vec<String> {
    let [x, y, z] = l.pos;
    let mut lines = vec![
        format!("\u{a7}nTargeted {what}: {x}, {y}, {z}"),
        l.id.to_owned(),
    ];
    lines.extend(l.properties.iter().map(|(name, value)| {
        let colour = match value.as_str() {
            "true" => "\u{a7}a",
            "false" => "\u{a7}c",
            _ => "",
        };
        format!("{name}: {colour}{value}")
    }));
    lines
}

fn tag_lines(tags: &[String]) -> impl Iterator<Item = String> + '_ {
    tags.iter().map(|t| format!("#{t}"))
}

/// `ParticleEngine.countParticles`: each group there is, and all of them.
fn particle_line(p: &ruthenium_sim::particle::ParticleSnapshot) -> String {
    let groups = [
        ("SQ", p.records.len()),
        ("IP", p.pickups.len()),
        ("EG", p.guardians.len()),
        ("NR", p.unseen as usize),
    ];
    let mut line = "P: ".to_owned();
    for (name, n) in groups.iter().filter(|(_, n)| *n > 0) {
        line += &format!("{name} {n} ");
    }
    line + &format!("T {}", groups.iter().map(|(_, n)| n).sum::<usize>())
}

/// The days gone by on the overworld's clock (`Timeline.getPeriodCount` of
/// `minecraft:day`).
fn day_count(frame: &Frame) -> Option<i64> {
    let env = &frame.environment;
    let clock = env
        .clocks
        .iter()
        .position(|c| c.trim_start_matches("minecraft:") == "overworld")? as i32;
    let period = env
        .timelines
        .iter()
        .find(|t| t.id.trim_start_matches("minecraft:") == "day")
        .and_then(|t| t.definition.get("period_ticks")?.as_i64())
        .filter(|p| *p > 0)
        .unwrap_or(24_000);
    let clock = frame.clocks.iter().find(|c| c.clock == clock)?;
    Some(clock.total_ticks / period)
}

/// An entry's lines (`DebugScreenEntry.display`).
fn display(id: &str, out: &mut DebugDisplay, frame: &Frame, s: &Sources<'_>) {
    let r = s.readings;
    let caps = s.renderer.gpu().caps();
    let game = &s.settings.game;
    match id {
        "game_version" => out.priority(format!(
            "Minecraft 26.3 ({}/Ruthenium)",
            crate::install::VERSION
        )),
        "fps" => {
            let limit = s
                .settings
                .max_fps
                .map_or_else(|| "inf".to_owned(), |l| l.to_string());
            out.priority(format!(
                "{} fps T: {limit}{} @{}Hz",
                s.state.fps.round() as i32,
                present_mode(s.renderer.frames().present_mode()),
                s.state.refresh_hz.map_or(0, |hz| hz.round() as i32)
            ));
        }
        "tps" => {
            let status = match (frame.hud.tps.frozen, frame.hud.tps.stepping) {
                (true, true) => " (frozen - stepping)",
                (true, false) => " (frozen)",
                _ => "",
            };
            out.line(format!(
                "\"{}\" server{status}, {:.0} tx, {:.0} rx",
                r.brand.as_deref().unwrap_or("unknown"),
                r.sent,
                r.received
            ));
        }
        "memory" => {
            let Some((_, resident, video)) = s.state.memory else {
                return;
            };
            let system = ruthenium_platform::system_ram_bytes().unwrap_or(0);
            out.group(
                "memory",
                [
                    format!(
                        "Mem: {:2}% {:03}/{:03}MiB",
                        percent(resident, system),
                        resident / MIB,
                        system / MIB
                    ),
                    format!("Video: {:03}MiB", video / MIB),
                ],
            );
        }
        "system_specs" => {
            let (w, h) = s.pixel_size;
            let (ww, wh) = s.window_size;
            let cpu = s.state.cpu.as_ref();
            out.group(
                "system",
                [
                    format!(
                        "CPU: {}x {}",
                        cpu.map_or(0, |c| c.0),
                        cpu.map_or("unknown", |c| c.1.as_str())
                    ),
                    format!("Display: {w}x{h} ({})", vendor(caps.vendor_id)),
                    format!(
                        "Window: {ww}x{wh} ({:.2}x pixel density)",
                        f64::from(w) / f64::from(ww.max(1))
                    ),
                    format!("{}{}", caps.name, gpu_kind(caps.device_type)),
                    format!(
                        "Vulkan {}.{}.{} {}",
                        vk::api_version_major(caps.api_version),
                        vk::api_version_minor(caps.api_version),
                        vk::api_version_patch(caps.api_version),
                        caps.driver.lines().next().unwrap_or_default()
                    ),
                ],
            );
        }
        // (Looking at nothing, their groups are there all the same, without lines, and
        // count as the sides are shared out.)
        "looking_at_block_state" => {
            let lines = r.block.as_ref().map(|b| looked_at("Block", b));
            out.group("looking_at_block", lines.unwrap_or_default());
        }
        "looking_at_block_tags" => {
            let tags = r.block.as_ref().map_or(&[][..], |b| &b.tags);
            out.group("looking_at_block", tag_lines(tags));
        }
        "looking_at_fluid_state" => {
            let lines = r.fluid.as_ref().map(|f| looked_at("Fluid", f));
            out.group("looking_at_fluid", lines.unwrap_or_default());
        }
        "looking_at_fluid_tags" => {
            let tags = r.fluid.as_ref().map_or(&[][..], |f| &f.tags);
            out.group("looking_at_fluid", tag_lines(tags));
        }
        "looking_at_entity" => {
            let lines = r
                .entity
                .as_ref()
                .map(|(id, _)| vec!["\u{a7}nTargeted Entity".to_owned(), (*id).to_owned()]);
            out.group("looking_at_entity", lines.unwrap_or_default());
        }
        "looking_at_entity_tags" => {
            let tags = r.entity.as_ref().map_or(&[][..], |(_, tags)| tags);
            out.group("looking_at_entity", tag_lines(tags));
        }
        "player_position" => {
            let (at, y_rot, x_rot) = camera_entity(frame);
            out.group(
                "position",
                position_lines(at, y_rot, x_rot, &frame.dimension),
            );
        }
        "player_section_position" => {
            let [x, y, z] = camera_entity(frame).0.map(|v| v.floor() as i32 & 15);
            out.group(
                "position",
                [format!("Section-relative: {x:02} {y:02} {z:02}")],
            );
        }
        "player_speed" => out.group("position", [format!("Speed: {:.3} blocks/tick", r.speed)]),
        "light_levels" => {
            let (sky, block) = r.light;
            out.group(
                "light",
                [format!(
                    "Client Light: {} ({sky} sky, {block} block)",
                    sky.max(block)
                )],
            );
        }
        "heightmap" => {
            if let Some([surface, motion, leaves]) = r.heights {
                out.group(
                    "heightmaps",
                    [
                        format!("CH S: {surface} M: {motion} ML: {leaves}"),
                        "SH S: ?? O: ?? M: ?? ML: ??".to_owned(),
                    ],
                );
            }
        }
        "biome" => {
            let biome = frame.hud.biome;
            if let Some(b) = biome.and_then(|b| frame.environment.biomes.get(usize::from(b))) {
                out.line(format!("Biome: {}", b.id));
            }
        }
        "day_count" => {
            if let Some(day) = day_count(frame) {
                out.line(format!("Day #{day}"));
            }
        }
        "sound_mood" => {
            let (fixed, streaming) = s.voices;
            out.line(format!("Sounds: {fixed}/247 + {streaming}/8"));
        }
        "post_effects" => {
            if !frame.post_effects.is_empty() {
                out.line(format!("Post: {}", frame.post_effects.join(", ")));
            }
        }
        "gpu_utilization" => out.line(if s.state.gpu_share > 100.0 {
            "GPU: \u{a7}c100%".to_owned()
        } else {
            format!("GPU: {}%", s.state.gpu_share.round() as i32)
        }),
        "particle_render_stats" => {
            out.line(particle_line(&frame.particles));
        }
        "chunk_render_stats" => {
            if let Some(w) = s.renderer.world_stats() {
                out.line(format!(
                    "C: {}/{} {}D: {}, pC: {:03}, aB: {:02}",
                    w.visible,
                    w.sections,
                    if w.occluding { "(s) " } else { "" },
                    game.render_distance,
                    w.dirty,
                    w.pending
                ));
            }
        }
        "entity_render_stats" => {
            if let Some(w) = s.renderer.world_stats() {
                let e = w.block_entities;
                out.line(format!(
                    "E: {}/{}, SD: {}",
                    e.players + e.entities,
                    r.entities,
                    r.simulation_distance
                ));
            }
        }
        "chunk_source_stats" => {
            // (`ClientChunkCache.Storage`: a square of chunks a few past the distance.)
            let across = 2 * (game.render_distance.max(2) + 3) + 1;
            out.line(format!(
                "Chunks[C] W: {}, {} E: {},{},{}",
                across * across,
                r.chunks,
                r.entities,
                r.entity_sections,
                r.chunks
            ));
        }
        "simple_performance_impactors" => {
            let clouds = match game.clouds {
                CloudMode::Off => "",
                CloudMode::Fast => "fast-clouds ",
                CloudMode::Fancy => "fancy-clouds ",
            };
            out.line(format!("{clouds}B: {}", game.biome_blend));
            out.line(
                match s.renderer.terrain_shader() {
                    TerrainShader::Rgss | TerrainShader::RgssReference => "Filtering: RGSS",
                    TerrainShader::Nearest | TerrainShader::Plain => "Filtering: None",
                }
                .to_owned(),
            );
            out.line(format!(
                "Terrain Rendering: {}",
                if s.renderer.terrain_multi_draws() {
                    "multidrawindirect"
                } else {
                    "naive"
                }
            ));
        }
        _ => {}
    }
}

/// The lines under the left side that name the keys, with the player's.
fn footer(chart: Option<Chart>, lang: &dyn Lang) -> [String; 3] {
    let key = |binding: &str| {
        let bound = |b: &str| {
            lang.bound_key(b)
                .is_none_or(|k| k.name != "key.keyboard.unknown")
        };
        let own = key_name(binding, lang);
        if bound("key.debug.modifier") {
            format!("[{}+{own}]", key_name("key.debug.modifier", lang))
        } else {
            format!("[{own}]")
        }
    };
    let shown = |c: Chart| {
        if chart == Some(c) {
            "visible"
        } else {
            "hidden"
        }
    };
    [
        format!(
            "Debug charts: {} fps {};",
            key("key.debug.fpsCharts"),
            shown(Chart::Fps)
        ),
        format!(
            "{} Bandwidth + Ping {}; {} Lightmap {}",
            key("key.debug.networkCharts"),
            shown(Chart::Network),
            key("key.debug.lightmapTexture"),
            shown(Chart::Lightmap)
        ),
        format!("To edit: press {}", key("key.debug.debugOptions")),
    ]
}

impl Menu {
    pub(super) fn debug_entries(&self) -> &DebugEntries {
        &self.settings.settings.debug_entries
    }

    /// Changes the entries; the settings keep them.
    pub(super) fn debug_entries_mut(&mut self) -> &mut DebugEntries {
        self.mark_settings_changed();
        &mut self.settings.settings.debug_entries
    }

    /// F3: the debug screen up or down (`toggleDebugOverlay`).
    pub fn debug_toggle_overlay(&mut self) {
        let on = !self.debug_entries().overlay();
        // (Whether it is up is not kept: nothing to save.)
        self.settings.bump_revision();
        self.settings.settings.debug_entries.set_overlay(on);
    }

    /// F3 + 2, 3 and 4 (`toggleFpsCharts` and the others): with the debug screen down it
    /// comes up with the chart; else the chart is toggled. One shows at a time.
    pub(super) fn debug_toggle_chart(&mut self, chart: Chart) {
        let up = self.debug_entries().overlay();
        let on = !up || self.debug_screen.chart != Some(chart);
        if on {
            self.debug_screen.chart = Some(chart);
            if !up {
                self.debug_toggle_overlay();
            }
        } else {
            self.debug_screen.chart = None;
        }
    }

    /// Whether the statistics the debug screen shows (`fps`, `gpu_utilization`) are read.
    pub fn debug_wants_stats(&self) -> bool {
        let e = self.debug_entries();
        self.session.is_some() && (e.enabled("fps", true) || e.enabled("gpu_utilization", true))
    }

    /// The last second's frames a second and the GPU's share of their time, in percent.
    pub fn debug_set_stats(&mut self, fps: f32, gpu_share: f64) {
        self.debug_screen.fps = fps;
        self.debug_screen.gpu_share = gpu_share;
    }

    /// A frame came `nanos` after the one before (`logFrameDuration`).
    pub fn debug_frame_time(&mut self, nanos: i64) {
        self.debug_screen.frames.push(nanos);
    }

    pub fn debug_set_refresh(&mut self, hz: Option<f32>) {
        self.debug_screen.refresh_hz = hz;
    }

    /// The frame's part: what the game thread is to read, and the lines and charts for
    /// the renderer, made again as a tick or a choice changes them.
    pub(super) fn debug_screen_frame(
        &mut self,
        renderer: &mut Renderer,
        frame: Option<&Frame>,
        pixel_size: (u32, u32),
        window_size: (u32, u32),
    ) {
        let entries = &self.settings.settings.debug_entries;
        // (`Gui`: hidden with the HUD, unless a screen is open.)
        let shown = self.hud || !matches!(self.screen, Screen::Game);
        let reduced = frame.is_none_or(|f| f.hud.reduced_debug_info);
        let texts = |id: &&str| ENTRIES.iter().any(|e| e.id == *id && !e.renderer);
        let frame = frame.filter(|_| {
            shown && (entries.overlay() || entries.current(reduced).any(|id| texts(&id)))
        });
        let chart = self.debug_screen.chart.filter(|_| entries.overlay());
        let (Some(frame), Some(session)) = (frame, &self.session) else {
            if let Some(s) = &self.session {
                s.debug_screen().set_wants(DebugWants::default());
            }
            if self.debug_screen.made.take().is_some() {
                renderer.set_debug_screen(None);
            }
            return;
        };
        let shared = session.debug_screen();
        shared.set_wants(DebugWants {
            readings: true,
            ticks: chart == Some(Chart::Fps),
            ping: chart == Some(Chart::Network),
        });
        let made = Made {
            epoch: frame.epoch,
            ticks: frame.ticks,
            settings: self.settings.revision(),
            chart,
            size: pixel_size,
        };
        // (The charts move with every frame.)
        let moving = matches!(chart, Some(Chart::Fps | Chart::Network));
        if !moving && self.debug_screen.made.as_ref() == Some(&made) {
            return;
        }
        self.debug_screen.made = Some(made);
        let state = &mut self.debug_screen;
        let now = Instant::now();
        if state
            .memory
            .is_none_or(|(at, ..)| now.saturating_duration_since(at) >= MEMORY_EVERY)
        {
            let resident = ruthenium_platform::resident_bytes().unwrap_or(0);
            let video = renderer.gpu().memory_report().allocated();
            state.memory = Some((now, resident, video));
        }
        state.cpu.get_or_insert_with(|| {
            (
                std::thread::available_parallelism().map_or(0, usize::from),
                ruthenium_platform::cpu_name().unwrap_or_else(|| std::env::consts::ARCH.to_owned()),
            )
        });
        let joiner = self.joiner.as_mut();
        let voices = joiner
            .as_ref()
            .filter(|_| entries.enabled("sound_mood", reduced))
            .and_then(|j| Some(j.sound().lock()?.voices_in_use()))
            .unwrap_or_default();
        let lang = joiner.and_then(|j| j.lang_if_ready());
        let none = std::collections::HashMap::new();
        let keys = self.keys.bound();
        let lang = WithKeys {
            lang: lang.as_deref().unwrap_or(&none),
            keys: &keys,
        };
        let readings: Arc<DebugReadings> = shared.readings();
        let sources = Sources {
            readings: &readings,
            settings: &self.settings.settings,
            state: &self.debug_screen,
            renderer,
            voices,
            pixel_size,
            window_size,
        };
        let mut out = DebugDisplay::default();
        for id in entries.current(reduced) {
            display(id, &mut out, frame, &sources);
        }
        let lines = out.finish(entries.overlay().then(|| footer(chart, &lang)));
        let charts = match chart {
            None => DebugCharts::None,
            Some(Chart::Fps) => DebugCharts::Fps {
                frames: self.debug_screen.frames.to_vec(),
                limit: self.settings.settings.max_fps,
                ticks: shared.samples().ticks.to_vec(),
                tick_ms: 1000.0 / frame.hud.tick_rate.max(1.0),
            },
            Some(Chart::Network) => {
                let samples = shared.samples();
                DebugCharts::Network {
                    bandwidth: samples.bandwidth.to_vec(),
                    ping: samples.ping.to_vec(),
                }
            }
            Some(Chart::Lightmap) => DebugCharts::Lightmap,
        };
        renderer.set_debug_screen(Some(DebugScreenView {
            lines,
            charts,
            scale: self.settings.settings.debug_gui_scale,
        }));
    }

    /// F3 + F6: the screen that chooses the entries, from the world; from it, back.
    pub(super) fn debug_options_key(&mut self) {
        match (&self.screen, self.scale) {
            (Screen::DebugOptions, _) => self.enter_game(),
            (Screen::Game, Some(scale)) => {
                let reduced = self
                    .session
                    .as_ref()
                    .and_then(|s| s.scene().frame())
                    .is_none_or(|f| f.hud.reduced_debug_info);
                let mut screen = DebugOptionsScreen::new(
                    scale,
                    &self.fonts,
                    self.debug_entries(),
                    reduced,
                    self.debug_scale_value(),
                );
                let still = self.settings.settings.reduce_motion;
                screen.states.set_reduce_motion(still);
                screen.list.set_reduce_motion(still);
                self.game.release(self.session.as_ref());
                self.debug_options = Some(Box::new(screen));
                self.screen = Screen::DebugOptions;
            }
            _ => {}
        }
    }

    /// How the debug screen's scale reads (`options.debugGuiScale`).
    fn debug_scale_value(&self) -> String {
        use ruthenium_ui::lang::tr;
        match self.settings.settings.debug_gui_scale {
            -1 => tr("options.debugGuiScale.unchanged", "Unchanged").into_owned(),
            0 => tr("options.guiScale.auto", "Auto").into_owned(),
            n => n.to_string(),
        }
    }

    fn debug_options_event(&mut self, e: DebugOptionsEvent) {
        self.clicks += 1;
        match e {
            DebugOptionsEvent::Done => return self.enter_game(),
            DebugOptionsEvent::Status(id, status) => {
                self.debug_entries_mut().set_status(id, status);
            }
            DebugOptionsEvent::Profile(p) => self.debug_entries_mut().set_profile(p),
            DebugOptionsEvent::Scale { back } => {
                // -1 (the GUI's), 0 (half the largest) and the scales, round.
                let n = crate::settings::GUI_SCALE_MAX as i32 + 2;
                let by = if back { n - 1 } else { 1 };
                let scale = self.settings.settings.debug_gui_scale;
                self.settings.settings.debug_gui_scale = (scale + 1 + by) % n - 1;
                self.mark_settings_changed();
            }
        }
        let scale = self.debug_scale_value();
        if let Some(ui) = &mut self.debug_options {
            ui.set(&self.fonts, &self.settings.settings.debug_entries, scale);
        }
    }

    /// A key on the debug options.
    pub(super) fn debug_options_screen_key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        (shift, shortcut): (bool, bool),
        clipboard: &dyn Clipboard,
    ) {
        let Some(ui) = &mut self.debug_options else {
            return;
        };
        if ui.searching() && down {
            let fonts = &self.fonts;
            match scancode {
                SCANCODE_BACKSPACE => ui.edit_search(fonts, |f| f.backspace(shortcut)),
                SCANCODE_DELETE => ui.edit_search(fonts, |f| f.delete(shortcut)),
                SCANCODE_LEFT => ui.edit_search(fonts, |f| f.step(false, shortcut, shift)),
                SCANCODE_RIGHT => ui.edit_search(fonts, |f| f.step(true, shortcut, shift)),
                SCANCODE_HOME => ui.edit_search(fonts, |f| f.home(shift)),
                SCANCODE_END => ui.edit_search(fonts, |f| f.end(shift)),
                SCANCODE_A if shortcut => ui.edit_search(fonts, |f| f.select_all()),
                SCANCODE_V if shortcut => {
                    let line = clipboard.get().unwrap_or_default();
                    let line = line.lines().next().unwrap_or_default().to_owned();
                    ui.edit_search(fonts, |f| f.insert(&line));
                }
                // (Space types a space: its text comes on its own.)
                SCANCODE_SPACE => {}
                _ => self.debug_options_nav_key(scancode, down, repeat, shift),
            }
            return;
        }
        self.debug_options_nav_key(scancode, down, repeat, shift);
    }

    fn debug_options_nav_key(&mut self, scancode: u32, down: bool, repeat: bool, shift: bool) {
        let key = match scancode {
            SCANCODE_ESCAPE if !repeat => DebugOptionsKey::Back,
            SCANCODE_TAB if shift => DebugOptionsKey::Previous,
            SCANCODE_TAB => DebugOptionsKey::Next,
            SCANCODE_UP => DebugOptionsKey::Up,
            SCANCODE_DOWN => DebugOptionsKey::Down,
            SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                DebugOptionsKey::Activate
            }
            _ => return,
        };
        if let Some(e) = self.debug_options.as_mut().and_then(|ui| ui.key(key, down)) {
            self.debug_options_event(e);
        }
    }

    /// The left button went down or up at `(ux, uy)` (UI units).
    pub(super) fn debug_options_button(&mut self, down: bool, ux: f32, uy: f32, shift: bool) {
        let event = self
            .debug_options
            .as_mut()
            .and_then(|ui| ui.mouse(down, ux, uy, shift, &self.fonts));
        if let Some(e) = event {
            self.debug_options_event(e);
        }
    }

    pub(super) fn debug_options_wheel(&mut self, notches: f32) {
        if let Some(ui) = &mut self.debug_options {
            ui.wheel(notches);
        }
    }

    pub(super) fn debug_options_text(&mut self, text: &str) {
        if let Some(ui) = &mut self.debug_options {
            ui.text_input(text, &self.fonts);
        }
    }

    pub(super) fn debug_options_wants_text(&self) -> bool {
        matches!(self.screen, Screen::DebugOptions)
            && self.debug_options.as_ref().is_some_and(|s| s.searching())
    }

    /// Whether entities' hitboxes show (F3 + B's entry).
    pub(super) fn debug_hitboxes_shown(&self, reduced_debug_info: bool) -> bool {
        self.debug_entries().enabled(HITBOXES, reduced_debug_info)
    }

    pub(super) fn debug_chunk_borders_shown(&self, reduced_debug_info: bool) -> bool {
        self.debug_entries()
            .enabled(CHUNK_BORDERS, reduced_debug_info)
    }

    pub(super) fn debug_crosshair_enabled(&self, reduced_debug_info: bool) -> bool {
        self.debug_entries().enabled(CROSSHAIR, reduced_debug_info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_position_is_told_as_vanilla_tells_it() {
        assert_eq!(
            position_lines([-0.5, 64.0, 530.25], 540.0, -12.34, "minecraft:overworld"),
            [
                "XYZ: -0.500 / 64.00000 / 530.250",
                "Block: -1 64 530",
                "Chunk: -1 4 33 [31 1 in r.-1.1.mca]",
                "Facing: north (Towards negative Z) (-180.0 / -12.3)",
                "minecraft:overworld FC: 0",
            ]
        );
        let facing = |y: f32| position_lines([0.0; 3], y, 0.0, "")[3].clone();
        assert!(facing(44.0).starts_with("Facing: south"));
        assert!(facing(46.0).starts_with("Facing: west"));
        assert!(facing(-46.0).starts_with("Facing: east"));
    }

    #[test]
    fn a_share_of_the_memory_is_rounded() {
        assert_eq!(percent(474, 63_389), 1);
        assert_eq!(percent(300, 63_389), 0);
        assert_eq!(percent(1736, 4096), 42);
        assert_eq!(percent(1, 0), 100);
    }

    #[test]
    fn a_blocks_true_and_false_are_coloured() {
        let l = LookedAt {
            pos: [1, -2, 3],
            id: "minecraft:oak_door",
            properties: vec![("half", "lower".into()), ("open", "true".into())],
            tags: vec!["minecraft:doors".into()],
        };
        assert_eq!(
            looked_at("Block", &l),
            [
                "\u{a7}nTargeted Block: 1, -2, 3",
                "minecraft:oak_door",
                "half: lower",
                "open: \u{a7}atrue"
            ]
        );
        assert_eq!(tag_lines(&l.tags).collect::<Vec<_>>(), ["#minecraft:doors"]);
    }

    fn menu() -> Menu {
        Menu::new(
            None,
            crate::account::Accounts::disabled(),
            crate::settings::SettingsFile::transient(),
        )
    }

    #[test]
    fn one_chart_shows_at_a_time_and_brings_the_debug_screen_up() {
        let mut m = menu();
        m.debug_toggle_chart(Chart::Fps);
        assert!(m.debug_entries().overlay());
        m.debug_toggle_chart(Chart::Network);
        assert_eq!(m.debug_screen.chart, Some(Chart::Network));
        // Down, and its key again: up with it still.
        m.debug_toggle_overlay();
        m.debug_toggle_chart(Chart::Network);
        assert!(m.debug_entries().overlay());
        assert_eq!(m.debug_screen.chart, Some(Chart::Network));
        m.debug_toggle_chart(Chart::Network);
        assert!(m.debug_entries().overlay());
        assert_eq!(m.debug_screen.chart, None);
    }

    #[test]
    fn the_footer_names_the_keys() {
        let mut keys = ruthenium_protocol::text::BoundKeys::default();
        for (binding, key) in [
            ("modifier", "f3"),
            ("fpsCharts", "2"),
            ("networkCharts", "3"),
            ("lightmapTexture", "4"),
            ("debugOptions", "f6"),
        ] {
            keys.push(
                &format!("key.debug.{binding}"),
                &format!("key.keyboard.{key}"),
                0,
                false,
                (key.len() == 1).then(|| key.to_owned()),
            );
        }
        let names: std::collections::HashMap<String, String> = ["f3", "f6"]
            .map(|k| (format!("key.keyboard.{k}"), k.to_uppercase()))
            .into();
        let lang = WithKeys {
            lang: &names,
            keys: &keys,
        };
        assert_eq!(
            footer(Some(Chart::Network), &lang),
            [
                "Debug charts: [F3+2] fps hidden;",
                "[F3+3] Bandwidth + Ping visible; [F3+4] Lightmap hidden",
                "To edit: press [F3+F6]",
            ]
        );
    }
}
