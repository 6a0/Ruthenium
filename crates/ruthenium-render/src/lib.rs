//! Ruthenium's renderer: GPU start-up for a window, the pipeline set, the upload ring and
//! texture table, and a frame that draws the world's terrain or the menu background, and
//! the GUI's draw list over it, recorded and presented through
//! [`ruthenium_gpu::FrameLoop`].

mod atmosphere;
mod backdrop;
pub mod block_entity;
mod block_marks;
mod camera_overlays;
mod check_pass;
pub mod chunk_borders;
pub mod clouds;
#[cfg(test)]
mod clouds_golden;
mod colour_check;
mod gui;
pub mod hitboxes;
mod hud;
pub mod occlusion_probe;
mod overlay;
mod particles;
mod pipelines;
mod post;
mod post_check;
#[cfg(test)]
mod reflect;
mod sky;
mod sky_check;
mod starfield;
mod stats;
mod table_check;
pub mod terrain;
mod terrain_check;
mod terrain_vertex;
pub mod weather;
#[cfg(test)]
mod weather_golden;

pub use atmosphere::{
    AtmosphereOptions, Fog, FogInputs, LookOverrides, Medium, fog, rain_fog_target,
};
pub use backdrop::Veil;
pub use block_entity::cape::CapePhysics;
pub use block_entity::nametag::NametagStyle;
pub use block_entity::renderer::{OverlayTweaks, ViewOptions};
pub use block_marks::{BlockOverlay, MarkStats, STAGES as CRACK_STAGES};
pub use camera_overlays::OverlayImage;
pub use colour_check::ColourCheckReport;
pub use gui::GuiFrame;
pub use hitboxes::HitboxStyle;
pub use hud::{HudCacheStats, HudParams, HudStats, MenuItem};

/// Frames a picture that can be made again goes undrawn before it may be let go of.
pub(crate) const UNUSED_FRAMES: u64 = 600;

/// How long the images a menu is drawn with are kept once no frame wants them: a menu that
/// is soon back needs none made.
const MENU_IMAGES_KEPT: std::time::Duration = std::time::Duration::from_secs(10);

/// When images a menu is drawn with were last wanted.
#[derive(Debug, Default)]
struct LastWanted(Option<std::time::Instant>);

impl LastWanted {
    /// Whether this frame has them: `wanted`, or kept for a frame that will want them. On
    /// a table short of slots they make way at once for what needs those.
    fn keeps(&mut self, wanted: bool, textures: &TextureTable) -> bool {
        let short = textures.few_slots() || textures.spare() < block_entity::renderer::KEPT_BACK;
        self.keeps_at(wanted, short, std::time::Instant::now())
    }

    fn keeps_at(&mut self, wanted: bool, short: bool, now: std::time::Instant) -> bool {
        if wanted {
            self.0 = Some(now);
        }
        let lately = |at| now.duration_since(at) < MENU_IMAGES_KEPT;
        wanted || (!short && self.0.is_some_and(lately))
    }
}

/// Which screen [`Renderer::dialog_frame`] lays out: what it shows is made for it alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Dialog,
    Book,
    Advancements,
    /// The toasts, drawn from the GUI's sprites alone.
    Toasts,
}

impl DialogKind {
    /// Whether the in-world menu background lies behind it.
    fn has_background(self) -> bool {
        matches!(self, DialogKind::Dialog | DialogKind::Advancements)
    }
}

/// What a dialog's or book's screen is laid out and drawn with ([`Renderer::dialog_frame`]).
#[allow(missing_debug_implementations)]
pub struct DialogFrame<'a> {
    pub sprites: &'a ruthenium_ui::hud::HudSprites,
    pub font: &'a ruthenium_assets::Font,
    pub lang: &'a dyn ruthenium_protocol::text::Lang,
    /// The in-world menu background's texture, once it is there.
    pub background: Option<u32>,
    /// `textures/gui/book.png`, once it is there.
    pub book_texture: Option<u32>,
    /// Active Nick Hider swap, if any.
    pub nick: Option<&'a ruthenium_protocol::text::nick::NickSwap>,
    pub layers: &'a mut ruthenium_ui::hud::dialog::DialogLayers,
    /// The advancements screen's window and backgrounds, those there are.
    pub advancement_textures: ruthenium_ui::hud::advancements::AdvancementTextures,
}
pub use overlay::{LINES as OVERLAY_LINES, Overlay, OverlayStats};
pub use particles::ParticleStats;
pub use pipelines::PipelineId;
pub use post_check::PostCheckReport;
pub use sky::{MOON_PHASES, SkyImage, SkyImages, SkyOrder};
pub use sky_check::SkyCheckReport;
pub use stats::{FrameTimes, Summary};
pub use table_check::TableCheckReport;
pub use terrain::{
    CameraPose, LatencySummary, TerrainBands, TerrainDraws, TerrainOcclusion, TerrainShader,
    WorldAssets, WorldLatencies, WorldStats,
};
pub use terrain_check::TerrainCheckReport;
pub use terrain_vertex::{TERRAIN_VERTEX_CANDIDATES, VertexCandidate};

use std::path::Path;
use std::sync::Arc;

use ruthenium_gpu::{
    Arrival, DepthTarget, Encoder, FrameData, FrameLoop, Gpu, GpuOptions, GpuTime, Instance,
    InstanceDesc, Occlusion, PipelineCache, PipelineLayout, Pipelines, PoolStats,
    PresentBackendChoice, PresentPolicy, Presented, Screenshot, StreamCheck, StreamCheckReport,
    SwapchainInfo, TextureDesc, TextureId, TextureTable, TextureTableStats, UploadCheck,
    UploadCheckReport, UploadPhase, UploadRing, UploadStats, Validation, vk,
};
use ruthenium_platform::{Platform, Window};
use ruthenium_sim::avatar::SkinSource;
use ruthenium_sim::scene::{Frame, OthersTick, Scene};

use atmosphere::{Atmosphere, Look, WaterOverlay};
use block_entity::affine::Affine;
use block_entity::renderer::{BlockEntityRenderer, Pictures, PlayerView};
use block_entity::skins::LoadedSkin;
use block_marks::{BlockMarks, When};
use clouds::{CloudCells, CloudOptions, CloudRenderer};
use ruthenium_sim::environment::CardinalLight;
use ruthenium_ui::Quad;
use sky::{Sky, SkyPictures, SkyRenderer};
use terrain::View;
use terrain::world::WorldRenderer;
use weather::WeatherRenderer;

/// Creates the Vulkan instance, the window's surface and the device.
///
/// `window` must outlive the returned Gpu (and everything created from it).
pub fn create_gpu(
    platform: &Platform,
    window: &Window,
    validation: Validation,
    options: &GpuOptions,
) -> Result<Arc<Gpu>, Box<dyn std::error::Error>> {
    let surface_extensions = platform.vulkan_instance_extensions();
    let instance = Instance::new(&InstanceDesc {
        get_instance_proc_addr: platform.vk_get_instance_proc_addr()?,
        surface_extensions: &surface_extensions,
        validation,
    })?;
    // SAFETY: the instance was created with SDL's surface extensions; Gpu takes ownership
    // of the surface and destroys it before the instance; the caller keeps the window alive.
    let surface = unsafe { window.create_surface(instance.handle())? };
    Ok(Arc::new(Gpu::new(instance, surface, options)?))
}

/// What one rendered frame reports back to the loop.
#[derive(Clone, Copy, Debug)]
pub struct FrameReport {
    /// The frame's number: the one its GPU time is reported under later, and
    /// [`ruthenium_gpu::FrameTimings::frame`].
    pub frame: u64,
    pub presented: Presented,
    /// GPU time of an earlier frame that has just been read back.
    pub gpu_time: Option<GpuTime>,
}

/// The menu background: a vertical gradient between two display-encoded RGBA colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Background {
    pub top: [f32; 4],
    pub bottom: [f32; 4],
}

impl Background {
    /// `background.frag`'s push constants: the two colours, the starfield texture, and
    /// which part of it to draw.
    fn push_constants(&self, stars: TextureId, part: BackgroundPart) -> [u8; 44] {
        let mut b = [0u8; 44];
        for (i, v) in self.top.iter().chain(&self.bottom).enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
        }
        let (nebula, mode) = match part {
            BackgroundPart::Whole => (TextureId::MISSING, 0u32),
            BackgroundPart::Nebula => (TextureId::MISSING, 1),
            BackgroundPart::Over(nebula) => (nebula, 2),
        };
        b[32..36].copy_from_slice(&stars.index().to_ne_bytes());
        b[36..40].copy_from_slice(&nebula.index().to_ne_bytes());
        b[40..].copy_from_slice(&mode.to_ne_bytes());
        b
    }
}

/// What a draw of the menu background makes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum BackgroundPart {
    /// All of it: slow on an integrated GPU, whose every pixel computes the nebula.
    Whole,
    /// The nebula alone, for a small image.
    Nebula,
    /// All of it, with the nebula from that image.
    Over(TextureId),
}

/// Per-frame renderer event counters captured at negligible cost for slow-frame diagnosis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameDiagnostics {
    /// Terrain meshes accepted/installed into GPU buffer pages during this frame.
    pub meshes_accepted: u32,
    /// Bytes uploaded to the GPU during this frame (staged copies + unified-memory direct writes).
    pub bytes_uploaded: u64,
    /// Terrain visibility cache invalidations during this frame.
    pub visibility_invalidations: u32,
    /// Translucent section resorts installed during this frame.
    pub translucent_resorts: u32,
    /// Total model part instances drawn during this frame (world + hand + GUI).
    pub model_instances: u32,
    /// `vkAllocateMemory` calls that completed since the previous frame.
    pub gpu_allocations: u32,
    /// Terrain and translucent-sort buffer pool pages added since the previous frame.
    pub pool_pages_added: u32,
    /// Pipelines compiled/created since the previous frame.
    pub pipelines_created: u32,
}

/// The render thread's time for the terrain in one frame, in nanoseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorldTimes {
    /// Taking in what changed in the level and the finished meshes, staging their
    /// uploads, handing out jobs and putting arrived meshes in place.
    pub stage_ns: u64,
    /// Choosing the sections in view, writing their records and recording their draws.
    pub draw_ns: u64,
    /// The two above by what they were spent on (see [`part`]), if the renderer was
    /// asked to keep that ([`Renderer::set_frame_parts`]); zeros otherwise.
    pub parts: [u64; part::COUNT],
}

/// The parts [`WorldTimes::parts`] splits the world's time on the render thread into.
/// Those that record draws are GPU zones of the same names too (see
/// [`ruthenium_gpu::FrameLoop::zone_stats`]).
pub mod part {
    /// The sky's look, the clouds' and the weather's meshes.
    pub const STAGE_SKY: usize = 0;
    /// The terrain: animated textures, what changed in the level, finished meshes, jobs.
    pub const STAGE_TERRAIN: usize = 1;
    /// The particles: taking the game's, placing and lighting them.
    pub const STAGE_PARTICLES: usize = 2;
    /// Models', the HUD's and maps' uploads, and putting arrived meshes in place.
    pub const STAGE_OTHER: usize = 3;
    /// The block outline, hit boxes, chunk borders.
    pub const GATHER_MARKS: usize = 4;
    pub const GATHER_BLOCK_ENTITIES: usize = 5;
    pub const GATHER_PLAYERS: usize = 6;
    pub const GATHER_ENTITIES: usize = 7;
    pub const GATHER_HAND: usize = 8;
    pub const GATHER_HUD: usize = 9;
    pub const DRAW_SKY: usize = 10;
    /// The solid and the cutout terrain.
    pub const DRAW_TERRAIN: usize = 11;
    /// Block entities, players, entities: sorting and writing their parts, their draws.
    pub const DRAW_MODELS: usize = 12;
    pub const DRAW_PARTICLES: usize = 13;
    /// The translucent terrain.
    pub const DRAW_TRANSLUCENT: usize = 14;
    /// The clouds and the weather.
    pub const DRAW_CLOUDS: usize = 15;
    /// What is seen through everything: names over heads, see-through text.
    pub const DRAW_NAMES: usize = 16;
    /// The player's own hands and what is in front of the world.
    pub const DRAW_HAND: usize = 17;
    pub const DRAW_HUD: usize = 18;
    /// The steps that test which of the terrain's sections are hidden behind others.
    pub const DRAW_CULL: usize = 19;
    pub const COUNT: usize = 20;
    /// The first of the parts that record draws.
    pub const FIRST_DRAW: usize = DRAW_SKY;
    pub const NAMES: [&str; COUNT] = [
        "stage_sky",
        "stage_terrain",
        "stage_particles",
        "stage_other",
        "gather_marks",
        "gather_block_entities",
        "gather_players",
        "gather_entities",
        "gather_hand",
        "gather_hud",
        "draw_sky",
        "draw_terrain",
        "draw_models",
        "draw_particles",
        "draw_translucent",
        "draw_clouds",
        "draw_names",
        "draw_hand",
        "draw_hud",
        "draw_cull",
    ];
}

/// Splits a stretch of the render thread's time into [`part`]s as it goes, if asked to.
struct Lap(Option<std::time::Instant>);

impl Lap {
    fn start(on: bool) -> Lap {
        Lap(on.then(std::time::Instant::now))
    }

    /// The time since the start, or since the last call, was `part`'s.
    fn was(&mut self, times: &mut WorldTimes, part: usize) {
        if let Some(last) = &mut self.0 {
            let now = std::time::Instant::now();
            times.parts[part] += (now - *last).as_nanos() as u64;
            *last = now;
        }
    }
}

/// Measures the parts of the world's draws, if asked to: the render thread's time for
/// each into [`WorldTimes::parts`], and a GPU zone around its commands.
struct Probe<'a> {
    on: bool,
    frames: &'a mut FrameLoop,
    ctx: &'a ruthenium_gpu::FrameCtx,
    times: &'a mut WorldTimes,
}

impl Probe<'_> {
    fn begin(&mut self, part: usize) -> Option<(std::time::Instant, ruthenium_gpu::GpuZone)> {
        self.on.then(|| {
            (
                std::time::Instant::now(),
                self.frames.zone_begin(self.ctx, part::NAMES[part]),
            )
        })
    }

    fn end(&mut self, part: usize, begun: Option<(std::time::Instant, ruthenium_gpu::GpuZone)>) {
        if let Some((started, zone)) = begun {
            self.frames.zone_end(self.ctx, zone);
            self.times.parts[part] += started.elapsed().as_nanos() as u64;
        }
    }
}

/// The world as one frame draws it.
#[derive(Debug, Clone, Copy)]
pub struct WorldFrame<'a> {
    /// What the game thread publishes: the level, to mesh from.
    pub scene: &'a Scene,
    pub camera: CameraPose,
    /// The FOV option's degrees, before sprinting, flying, items and fluids widen or
    /// narrow the camera's: what vanilla measures the near plane with when it asks
    /// what the camera is in and where the fishing line leaves the rod.
    pub fov_option: f32,
    /// How many chunks far the world is drawn: the render distance the server was
    /// told.
    pub view_distance: i32,
    /// The game thread's frame the camera is of: its clocks, its weather and the
    /// dimension's own look (how faces are shaded, its light, its fog and its sky),
    /// and how far its tick has come.
    pub frame: &'a Frame,
    pub partial_tick: f32,
    /// The same while the level is frozen too (`getGameTimeDeltaPartialTick(true)`): what
    /// players, what carries one, and the local player's hands and view bob go by.
    pub unfrozen_partial_tick: f32,
    /// The same going on for a little past 1 while the next tick is late
    /// ([`Frame::motion_tick_unfrozen`]): where what moves is, and how it is turned.
    pub motion_tick: f32,
    /// Where the other entities are drawn ([`Frame::others_tick`]).
    pub others_tick: OthersTick,
    /// The HUD over it, unless it is hidden.
    pub hud: Option<HudParams>,
    /// A screen stands for the world until it has loaded (the level loading screen):
    /// the world is taken in and meshed, and not drawn.
    pub covered: bool,
}

/// The colour the world's pass is cleared to: the fog's, as in vanilla. Where no sky is
/// drawn over it, that is what is seen behind the world.
fn clear_colour(look: &Look) -> [f32; 4] {
    let [r, g, b, _] = look.fog.colour;
    [r, g, b, 1.0]
}

/// How often the picture of water repeats from one side of its quad to the other.
const WATER_REPEATS: f32 = 4.0;
/// The field of view the hand and the picture of water are seen with, in degrees.
const HAND_FOV: f32 = 70.0;

/// The quad of the picture of water on a target of `size` pixels: a square two blocks
/// wide, half a block before the eyes, seen with the field of view `fov`.
fn water_quad(overlay: &WaterOverlay, texture: TextureId, size: [f32; 2], fov: f32) -> Quad {
    let half_height = 0.5 * (fov.to_radians() / 2.0).tan();
    let [w, h] = size;
    let dy = h / 2.0 / half_height;
    // The target's pixels are square: as many of them to a block sideways.
    let dx = dy;
    let [u, v] = overlay.offset;
    Quad {
        rect: [w / 2.0 - dx, h / 2.0 - dy, w / 2.0 + dx, h / 2.0 + dy],
        // Mirrored sideways, as the game has it.
        uv: [u + WATER_REPEATS, v, u, v + WATER_REPEATS],
        color: overlay.colour,
        texture: texture.index(),
        slant: [0.0; 2],
    }
}

/// The world as a frame sees it: through the camera, the player's own hands with the
/// field of view they are always seen with, in the air's look, with what is in front of
/// it all, on a target of `size` pixels.
#[derive(Debug)]
struct Seen {
    view: View,
    hand: View,
    /// The eye's own space, with the hands' field of view: what a totem's pop is seen
    /// with.
    eye: View,
    look: Look,
    front: Option<Front>,
    size: [f32; 2],
    /// The camera as the particles face it.
    particles: particles::ParticleCamera,
}

/// What is in front of the world in a frame: the quad of the picture of water, and the
/// size of the target it is laid out for.
#[derive(Debug, Clone, Copy)]
struct Front {
    quad: Quad,
    size: [f32; 2],
    fused_vignette: Option<(u32, f32, [f32; 2])>,
}

/// What is drawn over the world in the air: the clouds, with where they fade out, in the
/// frame numbered `frame`.
struct Overhead<'a> {
    clouds: Option<&'a mut CloudRenderer>,
    cloud_fog_end: f32,
    frame: u64,
    weather: Option<&'a mut WeatherRenderer>,
    /// The particles, and the camera they face.
    particles: Option<(
        &'a mut particles::ParticleRenderer,
        particles::ParticleCamera,
    )>,
}

/// The outline's picture to lay over the world: the push constants that copy it, and
/// where it is anything (rectangles of pixels), if not anywhere.
type OutlineOver<'a> = (&'a [u8; post::PUSH], Option<&'a [[i32; 4]]>);

/// Draws the world and its sky into `pass`, which has a depth attachment, in the order
/// asked for, and `front` over them.
///
/// # Safety
/// As [`WorldRenderer::draw`] and [`SkyRenderer::draw`].
#[allow(clippy::too_many_arguments)]
unsafe fn draw_world(
    world: &mut WorldRenderer,
    sky: Option<&mut SkyRenderer>,
    order: SkyOrder,
    pass: &mut ruthenium_gpu::Pass<'_>,
    frame_data: &mut FrameData,
    textures: &TextureTable,
    view: &View,
    look: &Look,
    front: Option<Front>,
    models: Option<(&mut BlockEntityRenderer, CardinalLight)>,
    mut marks: Option<&mut BlockMarks>,
    hand: Option<&View>,
    size: [f32; 2],
    overhead: Overhead<'_>,
    outline: Option<OutlineOver<'_>>,
    probe: &mut Probe<'_>,
    // Development: the solid and cutout terrain and nothing after it (the occlusion
    // probe's frame).
    terrain_alone: bool,
    // What the frame may test with which of the terrain's sections are hidden behind
    // others, to leave them out.
    cull: Option<terrain::world::Cull<'_>>,
) {
    // Partition the reversed-Z D32_SFLOAT depth range across world ([0.0, 0.5]),
    // hand ([0.5, 0.75]), and HUD items ([0.75, 0.875]...) so later layers pass
    // GREATER_OR_EQUAL over earlier ones without mid-pass full-screen depth clears.
    // (`terrain_alone` is the occlusion-probe readback path, which expects [0.0, 1.0].)
    if !terrain_alone {
        pass.set_depth_range(0.0, 0.5);
    }
    let mut sky = sky.filter(|_| order != SkyOrder::Off && look.sky != Sky::None);
    let mut draw_sky = |pass: &mut ruthenium_gpu::Pass<'_>, frame_data: &mut FrameData, behind| {
        if let Some(s) = &mut sky {
            // SAFETY: the caller's.
            unsafe {
                s.draw(
                    pass,
                    frame_data,
                    textures,
                    view,
                    &look.sky,
                    look.fog.colour,
                    look.fog.sky_end,
                    behind,
                );
            }
        }
    };
    if order == SkyOrder::First {
        let begun = probe.begin(part::DRAW_SKY);
        draw_sky(pass, frame_data, false);
        probe.end(part::DRAW_SKY, begun);
    }
    let begun = probe.begin(part::DRAW_TERRAIN);
    // SAFETY: the caller's.
    unsafe { world.draw(pass, frame_data, view, &look.fog, cull) };
    probe.end(part::DRAW_TERRAIN, begun);
    // A frame that tests which sections are hidden drew those last known to be seen:
    // now the steps that test, then the rest that may be seen.
    if let Some(steps) = world.cull_steps() {
        let begun = probe.begin(part::DRAW_CULL);
        // SAFETY: the caller's: the steps can be used (there are none otherwise),
        // and `draw` wrote what they work on: the boxes, the results as they are
        // before the boxes are drawn, and the commands that get them.
        unsafe {
            pass.bind_index_buffer(steps.cube_indices.0, steps.cube_indices.1);
            pass.draw_indexed_instances(
                PipelineId::CullBox.index(),
                &steps.push,
                ruthenium_gpu::CULL_BOX_VERTICES,
                0,
                0,
                0,
                steps.boxes,
            );
            // Draw commands wait for what the boxes say: one point per command in an
            // attachment-less rasterizer-discard pass writes the visibility results.
            if steps.commands > 0 {
                pass.run_cull_write_final(
                    PipelineId::CullWrite.index(),
                    &steps.push,
                    steps.commands * ruthenium_gpu::CULL_WRITE_VERTICES,
                    terrain_alone,
                );
            }
        }
        probe.end(part::DRAW_CULL, begun);
        let begun = probe.begin(part::DRAW_TERRAIN);
        // SAFETY: the caller's; the steps have run.
        unsafe { world.draw_rest(pass, frame_data) };
        probe.end(part::DRAW_TERRAIN, begun);
    }
    if terrain_alone {
        return;
    }
    let mut models = models.zip(world.shared());
    if let Some(((models, cardinal), (lightmap, indices))) = &mut models {
        let begun = probe.begin(part::DRAW_MODELS);
        // SAFETY: the caller's; the world is ready, and with it what it shares.
        unsafe {
            models.draw(
                pass, frame_data, view, &look.fog, *cardinal, *lightmap, *indices, size,
            );
        }
        probe.end(part::DRAW_MODELS, begun);
    }
    let mut draw_marks = |pass: &mut ruthenium_gpu::Pass<'_>, frame_data: &mut FrameData, when| {
        if let Some(m) = &mut marks {
            // SAFETY: the caller's; the pass has a depth attachment.
            unsafe { m.draw(pass, frame_data, textures, view, &look.fog, size, when) };
        }
    };
    // The particles that are not blended, with the world's solid things.
    let mut particles = overhead
        .particles
        .filter(|(p, _)| p.has_any())
        .zip(world.shared())
        .and_then(|(p, shared)| {
            let (world_record, matrix) =
                terrain::world::write_world(frame_data, view, [1.0, 1.0], shared.0)?;
            Some((p.0, p.1, (matrix, world_record), shared.1))
        });
    if let Some((p, camera, records, indices)) = &mut particles {
        let begun = probe.begin(part::DRAW_PARTICLES);
        // SAFETY: the caller's; the records were written just above.
        unsafe {
            p.draw(
                pass, frame_data, *records, textures, &look.fog, camera, false, *indices,
            )
        };
        probe.end(part::DRAW_PARTICLES, begun);
    }
    draw_marks(pass, frame_data, When::Solid);
    if order == SkyOrder::Late {
        let begun = probe.begin(part::DRAW_SKY);
        draw_sky(pass, frame_data, true);
        probe.end(part::DRAW_SKY, begun);
    }
    draw_marks(pass, frame_data, When::BeforeTranslucent);
    let begun = probe.begin(part::DRAW_TRANSLUCENT);
    if let Some(((models, _), _)) = &mut models {
        // SAFETY: the caller's; `draw` has run for this frame just above.
        unsafe { models.draw_water_mask(pass) };
    }
    // What is seen through comes last: over the opaque world and the sky.
    // SAFETY: the caller's.
    unsafe { world.draw_translucent(pass, frame_data) };
    probe.end(part::DRAW_TRANSLUCENT, begun);
    draw_marks(pass, frame_data, When::AfterTranslucent);
    // The particles that are blended, after the translucent terrain as vanilla has them.
    if let Some((p, camera, records, indices)) = &mut particles {
        let begun = probe.begin(part::DRAW_PARTICLES);
        // SAFETY: the caller's; the records were written with the solid ones'.
        unsafe {
            p.draw(
                pass, frame_data, *records, textures, &look.fog, camera, true, *indices,
            )
        };
        probe.end(part::DRAW_PARTICLES, begun);
    }
    // Then the clouds and the weather, as vanilla draws them after the translucent
    // terrain.
    let begun = probe.begin(part::DRAW_CLOUDS);
    if let (Some(clouds), Some((_, indices))) = (overhead.clouds, world.shared()) {
        // SAFETY: the caller's.
        unsafe {
            clouds.draw(
                pass,
                frame_data,
                view,
                overhead.cloud_fog_end,
                overhead.frame,
                indices,
            )
        };
    }
    if let (Some(weather), Some((lightmap, _))) = (overhead.weather, world.shared())
        && weather.is_active()
        && let Some((world_record, matrix)) =
            terrain::world::write_world(frame_data, view, [1.0, 1.0], lightmap)
    {
        // SAFETY: the caller's; the records were written just above.
        unsafe {
            weather.draw(
                pass,
                frame_data,
                (matrix, world_record),
                textures,
                &look.fog,
            )
        };
    }
    probe.end(part::DRAW_CLOUDS, begun);
    // What is seen through everything (names over heads, see-through text displays)
    // last, over the clouds and the weather: vanilla's see-through pass comes after its
    // main pass (`LevelRenderer.addMainPass`, `executeSeeThrough` after
    // `executeClassicTransparency`, which draws the clouds and the weather).
    if let Some(((models, _), (_, indices))) = &mut models {
        let begun = probe.begin(part::DRAW_NAMES);
        // SAFETY: the caller's; `draw` has run for this frame just above.
        unsafe { models.draw_over(pass, *indices) };
        probe.end(part::DRAW_NAMES, begun);
    }
    let begun = probe.begin(part::DRAW_HAND);
    // The player's own hands, before everything: drawn in the [0.5, 0.75] depth slice
    // above the world's [0.0, 0.5], avoiding a full-screen mid-pass depth clear.
    if let (Some(hand), Some(((models, cardinal), (lightmap, indices)))) = (hand, &mut models)
        && models.has_hand()
    {
        pass.set_depth_range(0.5, 0.75);
        // The first-person hand stays within ~2 blocks of the camera; whenever both fog
        // starts exceed 3 blocks, fog is mathematically 0 at every hand fragment, so
        // Fog::NONE lets model_fast_frag skip per-fragment fog math across the hand.
        let hand_fog = if look.fog.environmental[0] > 3.0 && look.fog.render_distance[0] > 3.0 {
            &atmosphere::Fog::NONE
        } else {
            &look.fog
        };
        // SAFETY: the caller's; the world is ready, and with it what it shares.
        unsafe {
            models.draw_hand(
                pass, frame_data, hand, hand_fog, *cardinal, *lightmap, *indices,
            );
        }
    }
    // Then what a totem's pop holds up, against the hands' depths, as vanilla's screen
    // effects are drawn after the hands.
    if let Some(((models, _), (lightmap, indices))) = &mut models
        && models.has_item_activation()
    {
        pass.set_depth_range(0.5, 0.75);
        // SAFETY: the caller's; the world is ready, and with it what it shares.
        unsafe {
            models.draw_item_activation(pass, frame_data, &look.fog, *lightmap, *indices);
        }
    }
    if let Some(f) = front {
        if let Some((vig_tex, darkness, hud_size)) = f.fused_vignette {
            let mut push = [0u8; 64];
            for (i, v) in f.quad.rect.iter().enumerate() {
                push[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
            }
            for (i, v) in f.quad.uv.iter().enumerate() {
                push[16 + i * 4..20 + i * 4].copy_from_slice(&v.to_ne_bytes());
            }
            push[32..36].copy_from_slice(&f.size[0].to_ne_bytes());
            push[36..40].copy_from_slice(&f.size[1].to_ne_bytes());
            push[40..44].copy_from_slice(&f.quad.color.to_ne_bytes());
            push[44..48].copy_from_slice(&f.quad.texture.to_ne_bytes());
            push[48..52].copy_from_slice(&hud_size[0].to_ne_bytes());
            push[52..56].copy_from_slice(&hud_size[1].to_ne_bytes());
            push[56..60].copy_from_slice(&vig_tex.to_ne_bytes());
            push[60..64].copy_from_slice(&darkness.to_ne_bytes());
            // SAFETY: WaterVignette's push constants match water_vignette.vert/frag, both
            // underwater and grayscale vignette textures have arrived, and the quad covers
            // the full screen with no intervening overlays.
            unsafe { pass.draw(PipelineId::WaterVignette.index(), &push, 3, 1) };
        } else {
            let mut push = [0u8; 48];
            for (i, v) in f.quad.rect.iter().enumerate() {
                push[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
            }
            for (i, v) in f.quad.uv.iter().enumerate() {
                push[16 + i * 4..20 + i * 4].copy_from_slice(&v.to_ne_bytes());
            }
            push[32..36].copy_from_slice(&f.size[0].to_ne_bytes());
            push[36..40].copy_from_slice(&f.size[1].to_ne_bytes());
            push[40..44].copy_from_slice(&f.quad.color.to_ne_bytes());
            push[44..48].copy_from_slice(&f.quad.texture.to_ne_bytes());
            // SAFETY: WaterOverlay's push constants match water_overlay.vert/frag, its
            // texture is the renderer's own underwater texture and has arrived.
            unsafe { pass.draw(PipelineId::WaterOverlay.index(), &push, 3, 1) };
        }
    }
    probe.end(part::DRAW_HAND, begun);
    // The debug screen's 3D crosshair, last of the world.
    draw_marks(pass, frame_data, When::Last);
    // Glowing: the outline's picture over everything drawn of the world, the hands too
    // (`GameRenderer.render`: `blitEntityOutline` after `renderLevel`).
    if let Some((push, shown)) = outline {
        // SAFETY: post.frag's push constants, copying the outline's target, drawn and
        // put through its chain this frame, the size of the target drawn into.
        unsafe {
            match shown {
                None => pass.draw(PipelineId::OutlineComposite.index(), push, 3, 1),
                Some(rects) => {
                    for &rect in rects {
                        if pass.set_scissor(rect) {
                            pass.draw(PipelineId::OutlineComposite.index(), push, 3, 1);
                        }
                    }
                    pass.reset_scissor();
                }
            }
        };
    }
}

/// `view` (the view's sway, in its own space) with the warp of Nausea or a nether
/// portal after it (`GameRenderer.renderLevel`): the stronger of the two times the
/// square of the Distortion Effects option, `scale`; at that intensity `i` the view is
/// squeezed across by `(5 / (i² + 5) - i / 25)²` along a direction that turns with the
/// spin about the axis between up and back. Unchanged with neither.
pub(crate) fn screen_warp(
    view: Affine,
    warp: &ruthenium_sim::effect::ScreenWarp,
    partial: f32,
    scale: f32,
) -> Affine {
    let (portal, nausea, angle) = warp.at(partial);
    let intensity = portal.max(nausea) * (scale * scale);
    if intensity.is_nan() || intensity <= 0.0 {
        return view;
    }
    let mut skew = 5.0 / (intensity * intensity + 5.0) - intensity * 0.04;
    skew *= skew;
    let axis = [
        0.0,
        std::f32::consts::SQRT_2 / 2.0,
        std::f32::consts::SQRT_2 / 2.0,
    ];
    let angle = angle * (std::f32::consts::PI / 180.0);
    view.rotate_axis(angle, axis)
        .scale([1.0 / skew, 1.0, 1.0])
        .rotate_axis(-angle, axis)
}

/// Bytes of `shape.frag`'s push constants.
pub(crate) const SHAPE_PUSH: usize = 32;

/// Draws a frame's GUI on a target of `size` pixels: quads, shapes, text. The glass of its
/// shapes samples `backdrop`, graded as the window shows it. `over_world`: the pass has a
/// depth attachment.
///
/// # Safety
/// The GUI's textures and the backdrop's images have arrived, and none is the target.
unsafe fn draw_gui(
    pass: &mut ruthenium_gpu::Pass<'_>,
    frame_data: &mut FrameData,
    g: &GuiFrame<'_>,
    size: [f32; 2],
    backdrop: Option<(TextureId, TextureId)>,
    over_world: bool,
) {
    let pipeline = |id: PipelineId| {
        if over_world {
            id.over_world().index()
        } else {
            id.index()
        }
    };
    // What every GUI pipeline's push constants start with: the target's size.
    let mut screen = [0u8; 8];
    screen[0..4].copy_from_slice(&size[0].to_ne_bytes());
    screen[4..8].copy_from_slice(&size[1].to_ne_bytes());
    // SAFETY (every draw): the push constants are laid out as the pipeline's shaders
    // declare them, and the elements they point at were written just before; the rest is
    // the caller's.
    unsafe {
        if !g.quads.is_empty()
            && g.scale > 0
            && let Some((first, bytes)) = frame_data.alloc(g.quads.len() as u32, gui::QUAD_BYTES)
        {
            gui::write_quads(g.quads, bytes);
            let mut push = [0u8; 20];
            push[0..8].copy_from_slice(&screen);
            push[8..12].copy_from_slice(&(g.scale as f32).to_ne_bytes());
            let mut i = 0;
            while i < g.quads.len() {
                let is_flat =
                    g.quads[i].texture == ruthenium_ui::NO_TEXTURE || g.quads[i].is_shape();
                let tex = g.quads[i].texture;
                let mut end = i + 1;
                if is_flat {
                    while end < g.quads.len()
                        && (g.quads[end].texture == ruthenium_ui::NO_TEXTURE
                            || g.quads[end].is_shape())
                    {
                        end += 1;
                    }
                } else {
                    while end < g.quads.len()
                        && !g.quads[end].is_shape()
                        && g.quads[end].texture == tex
                    {
                        end += 1;
                    }
                }
                let run_first = first + i as u32;
                let count = (end - i) as u32;
                push[12..16].copy_from_slice(&run_first.to_ne_bytes());
                if is_flat {
                    pass.draw(pipeline(PipelineId::GuiFlat), &push[..16], 6, count);
                } else {
                    push[16..20].copy_from_slice(&tex.to_ne_bytes());
                    pass.draw(pipeline(PipelineId::GuiUniform), &push, 6, count);
                }
                i = end;
            }
        }
        let grade = g.veil.map_or([1.0; 2], |v| v.grade());
        draw_shapes(
            pass,
            frame_data,
            size,
            g.shapes,
            backdrop,
            grade,
            pipeline(PipelineId::Shape),
        );
        draw_glyphs(
            pass,
            frame_data,
            size,
            g.glyphs,
            g.font_atlas,
            pipeline(PipelineId::Text),
        );
    }
}

/// Draws `shapes` (the menus' rounded rectangles) with `pipeline` (`Shape` or, in a
/// pass with depth, `WorldShape`) on a target of `size` pixels: glass samples
/// `backdrop` (scene, blurred) where there is one, graded by `[saturation, brightness]`.
///
/// # Safety
/// As [`draw_gui`].
pub(crate) unsafe fn draw_shapes(
    pass: &mut ruthenium_gpu::Pass<'_>,
    frame_data: &mut FrameData,
    size: [f32; 2],
    shapes: &[ruthenium_ui::modern::Shape],
    backdrop: Option<(TextureId, TextureId)>,
    [saturation, brightness]: [f32; 2],
    pipeline: usize,
) {
    if shapes.is_empty() {
        return;
    }
    let Some((first, bytes)) = frame_data.alloc(shapes.len() as u32, gui::SHAPE_BYTES) else {
        return;
    };
    gui::write_shapes(shapes, bytes);
    let (scene, blurred) = backdrop.unwrap_or((TextureId::MISSING, TextureId::MISSING));
    let mut push = [0u8; SHAPE_PUSH];
    push[0..4].copy_from_slice(&size[0].to_ne_bytes());
    push[4..8].copy_from_slice(&size[1].to_ne_bytes());
    push[8..12].copy_from_slice(&scene.index().to_ne_bytes());
    push[12..16].copy_from_slice(&blurred.index().to_ne_bytes());
    push[16..20].copy_from_slice(&first.to_ne_bytes());
    push[20..24].copy_from_slice(&u32::from(backdrop.is_some()).to_ne_bytes());
    push[24..28].copy_from_slice(&saturation.to_ne_bytes());
    push[28..32].copy_from_slice(&brightness.to_ne_bytes());
    // SAFETY: the push constants are laid out as shape.vert/frag declare them, and the
    // shapes were just written; the rest is the caller's.
    unsafe { pass.draw(pipeline, &push, 6, shapes.len() as u32) };
}

/// Draws `glyphs` (the menus' distance-field text) from the glyph atlas texture
/// `atlas` with `pipeline` (`Text` or `WorldText`) on a target of `size` pixels.
///
/// # Safety
/// As [`draw_gui`]; `atlas` has arrived.
pub(crate) unsafe fn draw_glyphs(
    pass: &mut ruthenium_gpu::Pass<'_>,
    frame_data: &mut FrameData,
    size: [f32; 2],
    glyphs: &[ruthenium_ui::text::GlyphQuad],
    atlas: u32,
    pipeline: usize,
) {
    if glyphs.is_empty() {
        return;
    }
    let Some((first, bytes)) = frame_data.alloc(glyphs.len() as u32, gui::GLYPH_BYTES) else {
        return;
    };
    gui::write_glyphs(glyphs, bytes);
    let mut push = [0u8; 16];
    push[0..4].copy_from_slice(&size[0].to_ne_bytes());
    push[4..8].copy_from_slice(&size[1].to_ne_bytes());
    push[8..12].copy_from_slice(&atlas.to_ne_bytes());
    push[12..16].copy_from_slice(&first.to_ne_bytes());
    // SAFETY: the push constants are laid out as text.vert/frag declare them, and the
    // glyphs were just written; the rest is the caller's.
    unsafe { pass.draw(pipeline, &push, 6, glyphs.len() as u32) };
}

/// Staging ring size: 8 MiB on both discrete and integrated GPUs now that container
/// backgrounds are loaded lazily (world-join peak dropped from 8.08 MiB to <3 MiB; large
/// atlases stream in 2 MiB tiles).
const UPLOAD_RING_BYTES_DISCRETE: u64 = 8 << 20;
const UPLOAD_RING_BYTES_INTEGRATED: u64 = 8 << 20;
/// The most the ring grows to for a resource pack whose pictures don't fit in it at once
/// (chests, shulker boxes and heads of 64 times 64 texels a block side are 15 MiB alone).
const UPLOAD_RING_BYTES_MOST: u64 = 256 << 20;
/// Bytes one frame may upload: less on integrated GPUs, which share memory bandwidth
/// with the CPU. One larger upload still goes, alone in its frame.
const UPLOAD_BUDGET_DISCRETE: u64 = 4 << 20;
const UPLOAD_BUDGET_INTEGRATED: u64 = 3 << 19;
/// Per-frame data each frame may write: GUI and overlay rectangles, and the records of
/// sections, model parts and glyphs.
const FRAME_DATA_BYTES: u64 = 2 << 20;
/// How many of the terrain's sections a frame can test for being hidden behind others
/// (a frame that draws more tests none).
const CULL_SECTIONS: u32 = 1 << 15;

/// A world's assets the renderer didn't take ([`Renderer::install_world`]), and why.
pub struct WorldRefused {
    pub error: ruthenium_gpu::Error,
    /// The assets, as they were given, when the upload ring or the texture table was
    /// full for now ([`ruthenium_gpu::Error::try_again`]): to try again with in a later
    /// frame. None after any other failure.
    pub assets: Option<Box<WorldAssets>>,
}

impl std::fmt::Debug for WorldRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldRefused")
            .field("error", &self.error)
            .field("assets", &self.assets.is_some())
            .finish()
    }
}

/// The textures an install of a world's assets has made so far
/// ([`Renderer::install_world`]): destroyed again if it can't finish.
#[derive(Default)]
pub(crate) struct Made(Vec<TextureId>);

impl Made {
    /// A whole picture's texture (one whose bytes are its size's), to arrive in the next
    /// frame. `Ok(None)`: no picture, or one the GPU can't take, which is left out.
    /// `Err`: the upload ring or the texture table is full for now
    /// ([`ruthenium_gpu::Error::try_again`]).
    #[track_caller]
    pub(crate) fn picture(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        image: Option<&SkyImage>,
    ) -> Result<Option<TextureId>, ruthenium_gpu::Error> {
        let Some(i) = image else {
            return Ok(None);
        };
        if i.rgba.is_empty() || i.rgba.len() != i.width as usize * i.height as usize * 4 {
            return Ok(None);
        }
        let made = textures.create_with(
            uploads,
            TextureDesc::rgba8(i.width, i.height),
            &[&i.rgba],
            Arrival::NextFrame,
        );
        match made {
            Ok(id) => {
                self.0.push(id);
                Ok(Some(id))
            }
            Err(e) if e.try_again() => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// A texture made otherwise.
    pub(crate) fn keep(&mut self, id: TextureId) {
        self.0.push(id);
    }

    fn destroy(self, textures: &mut TextureTable) {
        for id in self.0 {
            textures.destroy(id);
        }
    }
}

/// The textures an install made before putting anything in place.
struct Fresh {
    sky: SkyPictures,
    rain: Option<TextureId>,
    snow: Option<TextureId>,
    underwater: Option<TextureId>,
    /// The particles' sheet.
    particles: Option<TextureId>,
    block_entities: Option<Pictures>,
    cracks: [Option<TextureId>; block_marks::STAGES],
    atlas: TextureId,
}

/// What a first load takes from the assets beside the terrain's.
struct Rest {
    clouds: Option<CloudCells>,
    particles: Option<ruthenium_assets::particle::ParticleSprites>,
    block_entities: Option<block_entity::renderer::BlockEntityAssets>,
    gui: Option<ruthenium_assets::atlas::Atlas>,
    vignette: Option<SkyImage>,
    containers: Vec<(String, SkyImage)>,
    map_decorations: Option<ruthenium_ui::hud::MapDecorationSprites>,
    resources: Option<Arc<ruthenium_assets::Resources>>,
}

impl Rest {
    fn take(assets: &mut WorldAssets) -> Rest {
        Rest {
            clouds: assets.clouds.take(),
            particles: assets.particles.take(),
            block_entities: assets.block_entities.take(),
            gui: assets.gui.take(),
            vignette: assets.vignette.take(),
            containers: std::mem::take(&mut assets.containers),
            map_decorations: assets.map_decorations.take(),
            resources: assets.resources.take(),
        }
    }
}

/// Draws frames into the window.
#[derive(Debug)]
pub struct Renderer {
    // Fields drop in order: the frame loop first (its Drop waits for the GPU), then what
    // its frames used, then the cache, which saves itself as it goes.
    frames: FrameLoop,
    /// `--exercise-streaming`. Before the upload ring: its worker thread writes into
    /// the ring's staging memory and has to end first.
    stream_check: Option<StreamCheck>,
    pipelines: Pipelines,
    layout: PipelineLayout,
    textures: TextureTable,
    uploads: UploadRing,
    /// The world's terrain, once its assets are loaded. After the upload ring: its
    /// buffer pages go once the ring's copies into them have finished. (Its worker
    /// threads, which write into the ring's staging, are stopped before anything is
    /// dropped: see `Drop`.)
    world: Option<WorldRenderer>,
    /// The depth image of the passes the world is drawn in, the size of the window.
    depth: Option<DepthTarget>,
    /// Replaced depth images waiting for the last frame that used them to finish before
    /// destruction, avoiding `vkDeviceWaitIdle` stalls on window resize.
    retired_depths: Vec<(u64, DepthTarget)>,
    /// The steps that test which of the terrain's sections are hidden behind others,
    /// whether they are ready for the depth image, and whether the terrain is to use
    /// them, for the world once it is loaded.
    occlusion: Occlusion,
    occlusion_ready: bool,
    terrain_occlusion: TerrainOcclusion,
    /// How often the world was cleared ([`Self::worlds_cleared`]).
    worlds_cleared: u64,
    /// How the terrain's sections are to be drawn, for the world once it is loaded.
    terrain_draws: TerrainDraws,
    terrain_bands: TerrainBands,
    terrain_culling: bool,
    smooth_lighting: bool,
    biome_blend: u8,
    /// The Entity Distance option.
    entity_distance: f64,
    terrain_shader: TerrainShader,
    chunk_fade_ms: u32,
    /// Whether the terrain's translucent layer is drawn.
    translucent: bool,
    /// Whether the terrain's groups of quads facing away from the camera are left out.
    face_culling: bool,
    /// Whether animated textures play.
    animate: bool,
    /// The FOV Effects option, 0 to 1.
    fov_effects: f32,
    /// The FOV Changer's share of the narrowing in water and lava, 0 to 1 (1: vanilla's).
    view_fluid_fov_share: f32,
    /// The Distortion Effects option, 0 to 1 (`screenEffectScale`).
    distortion_effects: f32,
    /// The picture of water before a player whose eyes are in it.
    underwater: Option<TextureId>,
    sky_order: SkyOrder,
    atmosphere_options: AtmosphereOptions,
    /// The air of the level being drawn, and the sky's meshes and pictures once the
    /// world's assets are loaded.
    atmosphere: Atmosphere,
    sky: Option<SkyRenderer>,
    /// The clouds, once the world's assets are loaded; the Clouds and Cloud Distance
    /// options, and a game time to draw them at instead of the level's (for pictures).
    clouds: Option<CloudRenderer>,
    cloud_options: CloudOptions,
    cloud_time: Option<i64>,
    /// Rain and snow, once the world's assets are loaded; whether they are drawn, and
    /// the Weather Radius option.
    weather: Option<WeatherRenderer>,
    particles: Option<particles::ParticleRenderer>,
    show_particles: bool,
    show_weather: bool,
    weather_radius: u32,
    /// A game time to scroll rain and snow to instead of the level's (for pictures).
    weather_time: Option<i64>,
    /// The block entities' models and pictures, with them; and whether they are drawn.
    block_entities: Option<BlockEntityRenderer>,
    show_block_entities: bool,
    /// Whether the maps a GUI shows are drawn (`--map-pictures`).
    map_pictures: bool,
    /// Whether players are drawn.
    show_players: bool,
    /// Whether the entities that are neither avatars nor mobs are drawn.
    show_entities: bool,
    /// Whether container screens draw the mount and the smithing table's armour stand.
    show_gui_entities: bool,
    /// Whether entities cast shadows.
    entity_shadows: bool,
    cull_model_backs: bool,
    /// Whether enchanting tables' books are drawn (`--table-book`).
    enchant_book_shown: bool,
    /// The Item Physics module: dropped items tumble and come to rest on a side; and how
    /// strongly they tumble.
    item_physics: bool,
    item_physics_tumble: f32,
    cape_physics: Option<CapePhysics>,
    /// First-person overlay tweaks (low fire, low shield, small totem pop).
    overlay_tweaks: OverlayTweaks,
    /// Entity hurt tint colour (ABGR) and whether worn armour tints too.
    hurt_colour_abgr: u32,
    hurt_armour: bool,
    /// How names over heads are drawn (the Nametags module), and Nick Hider's swap of the
    /// player's own name in what is shown.
    nametag_style: NametagStyle,
    /// The default ground behind text displays ([`Renderer::nametag_set_text_background`]).
    text_background: f32,
    nick: Option<ruthenium_protocol::text::nick::NickSwap>,
    /// The glint's strength and speed, and whether a GUI's items glint.
    gui_glint_options: block_entity::renderer::GlintOptions,
    /// The outline of the block the crosshair is on and the cracks in the blocks being
    /// broken, with the world's assets; and whether the outline is drawn.
    marks: Option<BlockMarks>,
    block_outline: bool,
    /// High Contrast Block Outlines.
    high_contrast_outline: bool,
    /// The Block Overlay module's outline, while it is on.
    block_overlay: Option<BlockOverlay>,
    /// The Hitboxes module's style, while it is on (and allowed by reducedDebugInfo).
    hitbox_style: Option<HitboxStyle>,
    /// F3 + G's chunk borders are drawn.
    chunk_borders: bool,
    /// The debug screen's 3D crosshair is drawn.
    debug_crosshair: bool,
    /// The Block Overlay's fill tints each box alone (`--overlay-fill-each-box`).
    overlay_fill_each_box: bool,
    /// F3 + F4's game mode switcher, while it is open over the world.
    game_mode_switcher: Option<ruthenium_ui::hud::GameModeSwitcherView>,
    debug_screen: Option<ruthenium_ui::hud::debug_screen::DebugScreenView>,
    /// Whether the player's own hands are drawn, and how its view moves with it.
    show_hand: bool,
    /// Whether the hotbar's items that stay as they are get drawn once into a picture
    /// and shown from it ([`hud::Hud::prepare_hotbar_atlas`]). Not on Mesa's driver for
    /// older Intel GPUs: on an HD 4000 (Mesa 26.3.2) those items were missing, while the
    /// ones drawn as models in each frame were there.
    hotbar_picture: bool,
    view_options: ViewOptions,
    /// The HUD, with the world's assets.
    hud: Option<hud::Hud>,
    /// Whether the enchanting table screen's book is drawn (`--gui-book`).
    gui_book_shown: bool,
    /// Whether the camera overlays are drawn (`--camera-overlays`).
    camera_overlays_shown: bool,
    /// The chat screen, while it is open.
    chat_input: Option<ruthenium_ui::hud::ChatInput>,
    /// The container screen drawn over the HUD, and the pointer in GUI units.
    container_screen: Option<(Arc<ruthenium_sim::session::ContainerView>, (f64, f64))>,
    /// The player's key bindings, for the HUD's text that names them.
    key_bindings: Arc<ruthenium_protocol::text::BoundKeys>,
    /// The terrain's part of the last frame.
    world_times: WorldTimes,
    /// Lightweight per-frame event deltas for slow-frame capture.
    /// Frame number of the last pipeline warm-up pass (0: none pending release).
    warm_up_frame: u64,
    frame_diagnostics: FrameDiagnostics,
    prev_gpu_allocations: u64,
    prev_upload_copy_bytes: u64,
    prev_world_counters: Option<(u64, u64, u64, u64, u64)>,
    pipelines_created_pending: u32,
    /// Whether a frame's time is kept by its parts (see [`Self::set_frame_parts`]).
    frame_parts: bool,
    /// The number of the last frame recorded.
    last_frame: u64,
    frame_data: FrameData,
    overlay: Overlay,
    cache: PipelineCache,
    stars: TextureId,
    /// `--exercise-uploads`.
    check: Option<UploadCheck>,
    /// `--exercise-textures`.
    table_check: Option<table_check::TableCheck>,
    /// `--exercise-colour`.
    colour_check: Option<colour_check::ColourCheck>,
    /// `--exercise-terrain`.
    terrain_check: Option<terrain_check::TerrainCheck>,
    /// `--exercise-sky`.
    sky_check: Option<sky_check::SkyCheck>,
    /// `--exercise-post-effects`.
    post_check: Option<post_check::PostCheck>,
    /// The backdrop could not be made in the last frame that wanted it.
    backdrop_failed: bool,
    /// The next presented frame is copied for a screenshot.
    screenshot_requested: bool,
    screenshot: Option<Screenshot>,
    /// The frame, swapchain and "first image of that swapchain" of the last screenshot
    /// recorded.
    screenshot_of: Option<(u64, u32, bool)>,
    /// Development: the next frame that draws the world into the window draws its
    /// terrain alone and keeps its depths; those of the last such frame with what it
    /// drew, until its frame has finished.
    occlusion_probe_requested: bool,
    /// Whether the depth image has to be one whose depths can be copied out: once the
    /// occlusion probe has been asked for.
    depth_read_back: bool,
    occlusion_probe: Option<(
        ruthenium_gpu::DepthShot,
        View,
        Vec<occlusion_probe::DrawnSection>,
        // Whether the frame tested on the GPU which sections are hidden: its results
        // are then checked against the depths.
        bool,
    )>,
    /// The menus' backdrop, while frames draw shapes.
    backdrop: Option<backdrop::Backdrop>,
    /// What a menu over the world is drawn into while it comes or goes.
    layer: Option<backdrop::Layer>,
    /// What the items a menu shows over the world are drawn into, while it shows some
    /// ([`Self::set_menu_items`]).
    icons: Option<backdrop::Icons>,
    menu_icons_wanted: bool,
    backdrop_wanted: LastWanted,
    layer_wanted: LastWanted,
    icons_wanted: LastWanted,
    /// Frames that drew glass shapes into the window without a backdrop to sample.
    glass_fallbacks: u64,
    /// Whether post effects and Glowing outlines are drawn (`--post-effects off`); the
    /// targets they draw into while a frame needs them; the ids asked for that have no
    /// native effect, said once.
    post_effects: bool,
    /// Whether the outline's passes are kept to the tiles of the screen its shapes
    /// reach (`--outline-regions off` gives them the whole screen).
    outline_regions: bool,
    /// Development (`--skin-page-cells`): the cells of a page of skins that are used.
    skin_page_cells: Option<u32>,
    post: Option<post::Targets>,
    post_requests: post::Requests,
    /// A target could not be made: said once until one is.
    post_failed: bool,
    /// `--exercise-swapchain`: every so often a frame replaces its swapchain twice.
    exercise_recreation: bool,
}

impl Renderer {
    /// Creates the frame loop and builds every pipeline through the on-disk pipeline cache
    /// in `cache_dir` (`None`: no cache file).
    pub fn new(
        gpu: Arc<Gpu>,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        cache_dir: Option<&Path>,
    ) -> Result<Renderer, ruthenium_gpu::Error> {
        Self::new_with_window(
            gpu,
            pixel_size,
            policy,
            None,
            PresentBackendChoice::Auto,
            false,
            cache_dir,
        )
    }

    /// Creates the frame loop with an optional native Win32 `HWND`, presentation backend
    /// preference, and initial fullscreen state, then builds every pipeline through the
    /// on-disk pipeline cache.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_window(
        gpu: Arc<Gpu>,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        window_hwnd: Option<isize>,
        present_backend: PresentBackendChoice,
        fullscreen: bool,
        cache_dir: Option<&Path>,
    ) -> Result<Renderer, ruthenium_gpu::Error> {
        let frames = FrameLoop::new_with_window(
            gpu.clone(),
            pixel_size,
            policy,
            window_hwnd,
            present_backend,
            fullscreen,
        )?;
        let ring_bytes = if gpu.caps().unified_memory
            || gpu.caps().device_type == ruthenium_gpu::vk::PhysicalDeviceType::INTEGRATED_GPU
        {
            UPLOAD_RING_BYTES_INTEGRATED
        } else {
            UPLOAD_RING_BYTES_DISCRETE
        };
        let budget = if gpu.caps().unified_memory {
            UPLOAD_BUDGET_INTEGRATED
        } else {
            UPLOAD_BUDGET_DISCRETE
        };
        let mut uploads = UploadRing::new(gpu.clone(), ring_bytes, budget)?;
        let table_started = std::time::Instant::now();
        let mut textures = TextureTable::new(gpu.clone(), &mut uploads)?;
        let table_ms = table_started.elapsed().as_secs_f64() * 1e3;
        let stars = textures.create_with(
            &mut uploads,
            TextureDesc::rgba8(starfield::SIZE, starfield::SIZE),
            &[&starfield::bake(starfield::SEED)],
            // The first frame draws it.
            Arrival::NextFrame,
        )?;
        let limits = gpu.caps().texture_table_limits;
        eprintln!(
            "[render] texture table: {} slots in {} descriptor sets, made in {table_ms:.2} ms (this GPU: up to {} ordinary, {} update-after-bind)",
            textures.capacity(),
            textures.path().name(),
            limits.ordinary,
            match limits.update_after_bind {
                Some(n) => n.to_string(),
                None => "no".to_owned(),
            }
        );
        eprintln!(
            "[render] upload ring {} MiB, {:.1} MiB per frame, buffer copies and background textures on the {}{}",
            uploads.capacity() >> 20,
            uploads.budget() as f64 / f64::from(1 << 20),
            match gpu.transfer_family() {
                Some(f) => format!("transfer queue (family {f})"),
                None => "graphics queue".to_owned(),
            },
            if gpu.caps().split_image_copies {
                ", image copies split"
            } else {
                ""
            }
        );
        let hotbar_picture = !gpu.caps().old_intel_mesa;
        if !hotbar_picture {
            eprintln!(
                "[render] hotbar items drawn as models in every frame, not from a picture of them (Mesa's driver for older Intel GPUs)"
            );
        }
        let frame_data = FrameData::new(gpu.clone(), FRAME_DATA_BYTES)?;
        let occlusion = Occlusion::new(gpu.clone(), &frame_data, CULL_SECTIONS)?;
        let layout = PipelineLayout::new(
            gpu.clone(),
            &[textures.layout(), frame_data.layout(), occlusion.layout()],
        )?;
        let use_terrain_lightmap_lut =
            gpu.caps().device_type != vk::PhysicalDeviceType::INTEGRATED_GPU;
        let descs = pipelines::descs_for(use_terrain_lightmap_lut);
        let interface = ruthenium_gpu::interface_hash(&descs, &textures);
        let mut cache = PipelineCache::open(gpu.clone(), cache_dir, interface)?;
        let occlusion_ready = occlusion.usable();
        let terrain_draws = {
            let opt = gpu.caps().optional;
            if opt.multi_draw_indirect && opt.draw_indirect_first_instance {
                TerrainDraws::Indirect
            } else {
                TerrainDraws::Direct
            }
        };
        let terrain_bands = TerrainBands::for_device(gpu.caps().device_type);
        let pipelines = Pipelines::build_subset(
            gpu,
            &mut cache,
            &layout,
            &descs,
            &PipelineId::STARTUP_INDICES,
            frames.color_format()?,
        )?;
        let prev_gpu_allocations = frames.gpu().total_allocations();
        let prev_upload_copy_bytes = uploads.stats().gpu_copy_bytes;
        Ok(Renderer {
            frames,
            stream_check: None,
            pipelines,
            layout,
            textures,
            uploads,
            world: None,
            depth: None,
            retired_depths: Vec::new(),
            occlusion,
            occlusion_ready,
            terrain_occlusion: TerrainOcclusion::default(),
            worlds_cleared: 0,
            terrain_draws,
            terrain_bands,
            terrain_culling: true,
            smooth_lighting: true,
            biome_blend: 2,
            entity_distance: 1.0,
            terrain_shader: TerrainShader::default(),
            chunk_fade_ms: terrain::DEFAULT_FADE_MS,
            translucent: true,
            face_culling: true,
            animate: true,
            fov_effects: 1.0,
            view_fluid_fov_share: 1.0,
            distortion_effects: 1.0,
            underwater: None,
            sky_order: SkyOrder::default(),
            atmosphere_options: AtmosphereOptions::default(),
            atmosphere: Atmosphere::new(),
            sky: None,
            clouds: None,
            cloud_options: CloudOptions::default(),
            cloud_time: None,
            weather: None,
            particles: None,
            show_particles: true,
            show_weather: true,
            weather_radius: weather::MAX_RADIUS,
            weather_time: None,
            block_entities: None,
            show_block_entities: true,
            map_pictures: true,
            show_players: true,
            show_entities: true,
            show_gui_entities: true,
            entity_shadows: true,
            cull_model_backs: false,
            enchant_book_shown: true,
            item_physics: false,
            item_physics_tumble: 1.0,
            cape_physics: None,
            overlay_tweaks: OverlayTweaks::default(),
            hurt_colour_abgr: terrain::world::VANILLA_HURT_COLOUR,
            hurt_armour: false,
            nametag_style: NametagStyle::default(),
            text_background: 0.25,
            nick: None,
            gui_glint_options: Default::default(),
            marks: None,
            block_outline: true,
            high_contrast_outline: false,
            block_overlay: None,
            hitbox_style: None,
            chunk_borders: false,
            debug_crosshair: false,
            overlay_fill_each_box: false,
            game_mode_switcher: None,
            debug_screen: None,
            show_hand: true,
            hotbar_picture,
            view_options: ViewOptions::default(),
            hud: None,
            gui_book_shown: true,
            camera_overlays_shown: true,
            chat_input: None,
            container_screen: None,
            key_bindings: Arc::default(),
            world_times: WorldTimes::default(),
            warm_up_frame: 0,
            frame_diagnostics: FrameDiagnostics::default(),
            prev_gpu_allocations,
            prev_upload_copy_bytes,
            prev_world_counters: None,
            pipelines_created_pending: 0,
            frame_parts: false,
            last_frame: 0,
            frame_data,
            overlay: Overlay::new(),
            cache,
            stars,
            check: None,
            table_check: None,
            colour_check: None,
            terrain_check: None,
            sky_check: None,
            post_check: None,
            backdrop_failed: false,
            screenshot_requested: false,
            screenshot: None,
            screenshot_of: None,
            occlusion_probe_requested: false,
            depth_read_back: false,
            occlusion_probe: None,
            backdrop: None,
            layer: None,
            icons: None,
            menu_icons_wanted: false,
            backdrop_wanted: LastWanted::default(),
            layer_wanted: LastWanted::default(),
            icons_wanted: LastWanted::default(),
            glass_fallbacks: 0,
            post_effects: true,
            outline_regions: true,
            skin_page_cells: None,
            post: None,
            post_requests: post::Requests::default(),
            post_failed: false,
            exercise_recreation: false,
        })
    }

    /// Takes the world's assets: creates the block atlas's texture (which then streams
    /// to the GPU over the next frames) and the terrain's first buffer page, and starts
    /// `workers` meshing threads. Call it behind a loading screen. A world already
    /// loaded is kept as it is. Nothing is put in place if it fails (see
    /// [`Self::install_world`], which hands the assets back when they can be tried again).
    pub fn load_world(
        &mut self,
        assets: WorldAssets,
        workers: usize,
    ) -> Result<(), ruthenium_gpu::Error> {
        if self.world.is_some() {
            return Ok(());
        }
        self.install_world(assets, workers).map_err(|r| r.error)
    }

    /// Takes a resource reload's assets (a server's packs over vanilla's, or vanilla's
    /// again) in place of the loaded world's: every picture is made anew from them (the
    /// old textures are destroyed once the frames that read them are done), the sky's,
    /// clouds' and weather's pictures, block entities and items, the HUD and the cracks
    /// are replaced in place, and every loaded section is meshed again with the new block
    /// table and atlas. Until the new atlas has arrived the world is not drawn, and the
    /// sections come back as their meshes are made, as when a level loads. Without a
    /// world loaded yet it is [`Self::load_world`]. Nothing is replaced if it fails (see
    /// [`Self::install_world`]).
    pub fn replace_world(
        &mut self,
        assets: WorldAssets,
        workers: usize,
    ) -> Result<(), ruthenium_gpu::Error> {
        self.install_world(assets, workers).map_err(|r| r.error)
    }

    /// [`Self::replace_world`], or [`Self::load_world`] without a world loaded yet, all
    /// or nothing. Every texture the assets need is made first, their uploads staged as
    /// one burst ([`UploadPhase::Loading`]: vanilla reloads behind its `LoadingOverlay`),
    /// and only then is anything put in place. If the upload ring or the texture table is
    /// full for now ([`ruthenium_gpu::Error::try_again`]: a reload right after another
    /// one, say), the textures made are destroyed, their uploads taken back, and the
    /// assets come back with the error, to try again in a later frame; the world is drawn
    /// with what it had meanwhile; but a ring that was idle when the burst began makes no
    /// more room later: it is made larger at once, and only past
    /// [`UPLOAD_RING_BYTES_MOST`] is that refusal final. Any other failure puts nothing in
    /// place either, so a first load that fails leaves no texture behind.
    pub fn install_world(
        &mut self,
        mut assets: WorldAssets,
        workers: usize,
    ) -> Result<(), WorldRefused> {
        let first = self.world.is_none();
        // (A ring that held nothing makes no more room by a later frame.)
        let idle = self.uploads.idle();
        let phase = self.uploads.phase();
        self.uploads.set_phase(UploadPhase::Loading);
        let mark = self.uploads.mark();
        let mut made = Made::default();
        let fresh = self.make_fresh(&mut made, &mut assets, first);
        self.uploads.set_phase(phase);
        let undo = |r: &mut Renderer, made: Made| {
            made.destroy(&mut r.textures);
            r.uploads.rollback(mark);
        };
        let fresh = match fresh {
            Ok(f) => f,
            Err(error) => {
                undo(self, made);
                if idle
                    && matches!(
                        error,
                        ruthenium_gpu::Error::Upload(
                            ruthenium_gpu::UploadError::Full | ruthenium_gpu::UploadError::TooLarge
                        )
                    )
                {
                    // A pack of large pictures: the burst has to fit whole, so the ring
                    // grows until it does, within reason.
                    let larger = self.uploads.capacity() * 2;
                    if larger <= UPLOAD_RING_BYTES_MOST
                        && self.uploads.idle()
                        && self.uploads.grow(larger).is_ok()
                    {
                        return self.install_world(assets, workers);
                    }
                    let error = ruthenium_gpu::Error::Unsupported(format!(
                        "the world's textures are more than the upload ring holds at once ({} MiB)",
                        self.uploads.capacity() >> 20
                    ));
                    return Err(WorldRefused {
                        error,
                        assets: None,
                    });
                }
                // The new textures are made before the old ones go, so on a table of few
                // slots (the fixed one) a world and what is in it can leave no room for
                // a second world's. What is made again when wanted makes room, and the
                // next frames try again. (Whatever is on its way out already: a slot or
                // two being freed are not the room of a world.)
                if let ruthenium_gpu::Error::TextureTableFull { .. } = error {
                    let gone = self.make_room();
                    if gone > 0 {
                        eprintln!(
                            "[render] the texture table is full: {gone} textures let go of to make room for the world's new ones"
                        );
                    }
                }
                let assets = error.try_again().then(|| Box::new(assets));
                return Err(WorldRefused { error, assets });
            }
        };
        if first {
            let gpu = self.frames.gpu().clone();
            let culling = self.terrain_culling;
            let rest = Rest::take(&mut assets);
            match WorldRenderer::new(
                &gpu,
                &mut self.uploads,
                fresh.atlas,
                assets,
                workers,
                culling,
            ) {
                Ok(world) => self.load_rest(world, fresh, rest),
                Err(error) => {
                    undo(self, made);
                    return Err(WorldRefused {
                        error,
                        assets: None,
                    });
                }
            }
        } else {
            self.replace_rest(fresh, assets);
        }
        Ok(())
    }

    /// Lets go of textures that are made again when they are next drawn, to make room in a
    /// full texture table, and says how many. Each cache that has such textures has a line
    /// here.
    fn make_room(&mut self) -> usize {
        let mut gone = 0;
        if let Some(b) = &mut self.block_entities {
            gone += b.make_room(&mut self.textures);
        }
        if let Some(h) = &mut self.hud {
            gone += h.let_go_unused(&mut self.textures);
        }
        gone
    }

    /// Makes every texture of a world's assets, the block atlas last (its levels are taken
    /// only once it is sure to stream), and anything else that can fail; nothing is put
    /// in place. The textures made are in `made`, also when it fails.
    fn make_fresh(
        &mut self,
        made: &mut Made,
        assets: &mut WorldAssets,
        first: bool,
    ) -> Result<Fresh, ruthenium_gpu::Error> {
        let (t, u) = (&mut self.textures, &mut self.uploads);
        let sky = SkyPictures::make(made, t, u, &assets.sky)?;
        let rain = made.picture(t, u, assets.rain.as_ref())?;
        let snow = made.picture(t, u, assets.snow.as_ref())?;
        let underwater = made.picture(t, u, assets.underwater.as_ref())?;
        let particles = match &assets.particles {
            Some(sprites) => match particles::sheet_texture(t, u, sprites) {
                Ok(id) => {
                    made.keep(id);
                    Some(id)
                }
                // A reload whose sheet can't be made fails (the old sheet stays), as
                // does a full ring at any time; a first load goes on without particles.
                Err(e) if e.try_again() || (!first && self.particles.is_some()) => {
                    return Err(e);
                }
                Err(e) => {
                    eprintln!("[render] no particles: {e}");
                    None
                }
            },
            None => None,
        };
        let block_entities = match &assets.block_entities {
            Some(b) => Some(block_entity::renderer::make_pictures(made, t, u, b)?),
            None => None,
        };
        let cracks = BlockMarks::make_stages(made, t, u, &assets.cracks)?;
        if !first
            && let (Some(b), Some(models)) = (&mut self.block_entities, &assets.block_entities)
        {
            b.reserve_items(models)?;
        }
        let atlas = terrain::world::make_atlas(&mut self.textures, &mut self.uploads, assets)?;
        made.keep(atlas);
        Ok(Fresh {
            sky,
            rain,
            snow,
            underwater,
            particles,
            block_entities,
            cracks,
            atlas,
        })
    }

    /// A first load's world renderer is made: the rest of the assets are put in place.
    fn load_rest(&mut self, world: WorldRenderer, fresh: Fresh, rest: Rest) {
        let gpu = self.frames.gpu().clone();
        // A sky that cannot be made is left out: the world is drawn without it.
        self.sky = SkyRenderer::new(&gpu, &mut self.textures, fresh.sky)
            .inspect_err(|e| eprintln!("[render] no sky: {e}"))
            .ok();
        // Without the clouds picture there are no clouds.
        self.clouds = rest.clouds.and_then(|cells| {
            CloudRenderer::new(&gpu, cells)
                .inspect_err(|e| eprintln!("[render] no clouds: {e}"))
                .ok()
        });
        self.weather = Some(WeatherRenderer::new(fresh.rain, fresh.snow));
        self.particles = fresh
            .particles
            .zip(rest.particles)
            .map(|(sheet, sprites)| particles::ParticleRenderer::new(&gpu, sheet, sprites));
        if let Some(p) = &mut self.particles {
            p.set_on(self.show_particles);
        }
        self.block_entities = match (rest.block_entities, fresh.block_entities) {
            (Some(models), Some(pictures)) => {
                BlockEntityRenderer::new(&gpu, &mut self.textures, models, pictures)
                    .inspect_err(|e| eprintln!("[render] no block entities: {e}"))
                    .ok()
            }
            _ => None,
        };
        if let Some(b) = &mut self.block_entities {
            b.map_sprites_set(rest.map_decorations.clone());
            b.set_shadows(self.entity_shadows);
            if let Some(cells) = self.skin_page_cells {
                b.set_skin_page_cells(cells);
            }
            b.set_cull_model_backs(self.cull_model_backs);
            b.enchant_set_book_shown(self.enchant_book_shown);
            b.set_gui_glint_options(self.gui_glint_options);
            b.set_cape_physics(self.cape_physics);
            b.item_physics_set(self.item_physics);
            b.item_physics_tumble_set(self.item_physics_tumble);
            b.set_overlay_tweaks(self.overlay_tweaks);
            b.set_hurt_colour_abgr(self.hurt_colour_abgr);
            b.set_hurt_armour(self.hurt_armour);
            b.nametag_set_style(self.nametag_style);
            b.nametag_set_text_background(self.text_background);
            b.nick_set(self.nick.as_ref());
        }
        // Without the GUI's sprites there is no HUD.
        let hud_resources = rest.resources.clone();
        self.hud = rest.gui.map(|atlas| {
            let mut hud =
                hud::Hud::new(atlas, rest.vignette, rest.containers).with_resources(hud_resources);
            hud.map_decorations_set(rest.map_decorations);
            hud.nick_set(self.nick.as_ref());
            hud.set_gui_book_shown(self.gui_book_shown);
            hud.set_camera_overlays_shown(self.camera_overlays_shown);
            hud
        });
        let mut marks = BlockMarks::new(fresh.cracks);
        marks.set_outline(self.block_outline);
        marks.set_high_contrast(self.high_contrast_outline);
        marks.set_overlay(self.block_overlay);
        marks.fill_each_box_set(self.overlay_fill_each_box);
        self.marks = Some(marks);
        // Without its picture, water is in front of nothing.
        self.underwater = fresh.underwater;
        self.world = Some(world);
        self.prev_world_counters = Some((0, 0, 0, 0, 0));
        self.set_terrain_draws(self.terrain_draws);
        self.set_terrain_bands(self.terrain_bands);
        self.set_terrain_occlusion(self.terrain_occlusion);
        if let Some(w) = &mut self.world {
            w.set_smooth_lighting(self.smooth_lighting);
            w.set_biome_blend(self.biome_blend);
            w.set_shader(self.terrain_shader);
            w.set_fade_ms(self.chunk_fade_ms);
            w.set_translucent(self.translucent);
            w.set_face_culling(self.face_culling);
            w.set_animate(self.animate);
            w.set_hurt_colour_abgr(self.hurt_colour_abgr);
        }
    }

    /// A reload's textures are made: they and the rest of its assets go in place of the
    /// loaded world's.
    fn replace_rest(&mut self, fresh: Fresh, mut assets: WorldAssets) {
        let frame = self.last_frame;
        match &mut self.sky {
            Some(sky) => sky.replace_pictures(&mut self.textures, fresh.sky),
            None => fresh.sky.destroy(&mut self.textures),
        }
        match (&mut self.clouds, assets.clouds.take()) {
            // Replace clouds even if the new pack's clouds.png failed to decode, so a
            // previous server's clouds never persist across sessions.
            (Some(clouds), cells) => {
                if let Some(cells) = cells.or_else(|| CloudCells::from_rgba(1, 1, &[0, 0, 0, 0])) {
                    clouds.set_cells(cells);
                }
            }
            // Clouds missing until now come with the first picture that has them.
            (None, cells) => {
                let gpu = self.frames.gpu().clone();
                self.clouds = cells.and_then(|cells| {
                    CloudRenderer::new(&gpu, cells)
                        .inspect_err(|e| eprintln!("[render] no clouds: {e}"))
                        .ok()
                });
            }
        }
        if let Some(weather) = self.weather.take() {
            for id in weather.textures().into_iter().flatten() {
                self.textures.destroy(id);
            }
        }
        self.weather = Some(WeatherRenderer::new(fresh.rain, fresh.snow));
        if let Some(old) = std::mem::replace(&mut self.underwater, fresh.underwater) {
            self.textures.destroy(old);
        }
        match (
            &mut self.particles,
            fresh.particles.zip(assets.particles.take()),
        ) {
            (Some(p), Some((sheet, sprites))) => p.replace(&mut self.textures, sheet, sprites),
            (old, new) => {
                if let Some(old) = old.take() {
                    old.destroy(&mut self.textures);
                }
                let gpu = self.frames.gpu().clone();
                *old = new
                    .map(|(sheet, sprites)| particles::ParticleRenderer::new(&gpu, sheet, sprites));
                if let Some(p) = old {
                    p.set_on(self.show_particles);
                }
            }
        }
        match (
            &mut self.block_entities,
            assets.block_entities.take(),
            fresh.block_entities,
        ) {
            (Some(b), Some(models), Some(pictures)) => {
                b.replace_assets(
                    &mut self.textures,
                    &mut self.uploads,
                    models,
                    pictures,
                    frame,
                );
            }
            (None, Some(models), Some(pictures)) => {
                let gpu = self.frames.gpu().clone();
                self.block_entities =
                    BlockEntityRenderer::new(&gpu, &mut self.textures, models, pictures)
                        .inspect_err(|e| eprintln!("[render] no block entities: {e}"))
                        .ok();
                if let Some(b) = &mut self.block_entities {
                    b.set_shadows(self.entity_shadows);
                    if let Some(cells) = self.skin_page_cells {
                        b.set_skin_page_cells(cells);
                    }
                    b.set_cull_model_backs(self.cull_model_backs);
                    b.enchant_set_book_shown(self.enchant_book_shown);
                    b.set_gui_glint_options(self.gui_glint_options);
                    b.set_cape_physics(self.cape_physics);
                    b.item_physics_set(self.item_physics);
                    b.item_physics_tumble_set(self.item_physics_tumble);
                    b.set_overlay_tweaks(self.overlay_tweaks);
                    b.set_hurt_colour_abgr(self.hurt_colour_abgr);
                    b.set_hurt_armour(self.hurt_armour);
                    b.nametag_set_style(self.nametag_style);
                    b.nametag_set_text_background(self.text_background);
                    b.nick_set(self.nick.as_ref());
                }
            }
            // (The block entities' models come from the game's exports, not a pack.)
            _ => {}
        }
        let vignette = assets.vignette.take();
        let containers = std::mem::take(&mut assets.containers);
        let map_decorations = assets.map_decorations.take();
        if let Some(b) = &mut self.block_entities {
            b.map_sprites_set(map_decorations.clone());
        }
        let hud_resources = assets.resources.clone();
        let old = self.hud.take();
        self.hud = assets.gui.take().map(|atlas| {
            let mut hud = hud::Hud::new(atlas, vignette, containers).with_resources(hud_resources);
            hud.map_decorations_set(map_decorations);
            if let Some(old) = &old {
                hud.continue_from(old);
            }
            hud.nick_set(self.nick.as_ref());
            hud.set_gui_book_shown(self.gui_book_shown);
            hud.set_camera_overlays_shown(self.camera_overlays_shown);
            hud
        });
        if let Some(old) = old
            && let Some(depth) = old.destroy(&mut self.textures)
        {
            // (Between frames: the last one recorded may have drawn with it.)
            self.retired_depths.push((self.last_frame, depth));
        }
        match &mut self.marks {
            Some(marks) => marks.replace_pictures(&mut self.textures, fresh.cracks),
            None => block_marks::destroy_stages(&mut self.textures, fresh.cracks),
        }
        if let Some(w) = &mut self.world {
            w.replace_assets(
                &mut self.textures,
                &mut self.uploads,
                fresh.atlas,
                assets,
                frame,
            );
        }
    }

    /// Whether the block atlas's animated textures play (they do unless said otherwise).
    /// Stopped, two frames of one place and time are the same picture.
    pub fn set_animate(&mut self, on: bool) {
        self.animate = on;
        if let Some(w) = &mut self.world {
            w.set_animate(on);
        }
    }

    pub fn animate(&self) -> bool {
        self.animate
    }

    /// The Clouds and Cloud Distance options.
    pub fn set_clouds(&mut self, options: CloudOptions) {
        self.cloud_options = options;
        self.atmosphere_options.cloud_range = options.range;
    }

    pub fn clouds(&self) -> CloudOptions {
        self.cloud_options
    }

    /// Whether particles are drawn (they are unless said otherwise: a development
    /// switch).
    pub fn set_particles(&mut self, on: bool) {
        self.show_particles = on;
        if let Some(p) = &mut self.particles {
            p.set_on(on);
        }
    }

    pub fn particles(&self) -> bool {
        self.show_particles
    }

    /// How many particles the last frame drew and left out.
    pub fn particle_stats(&self) -> Option<ParticleStats> {
        self.particles
            .as_ref()
            .map(particles::ParticleRenderer::stats)
    }

    /// Whether rain and snow are drawn (they are unless said otherwise).
    pub fn set_weather(&mut self, on: bool) {
        self.show_weather = on;
    }

    pub fn weather(&self) -> bool {
        self.show_weather
    }

    /// Scrolls rain and snow to the game time `ticks` (and no part of a tick) instead of
    /// the level's: two clients then draw them alike.
    pub fn set_weather_time(&mut self, ticks: Option<i64>) {
        self.weather_time = ticks;
    }

    /// The Weather Radius option: how far from the camera rain and snow fall, in blocks
    /// (3 to 10).
    pub fn set_weather_radius(&mut self, blocks: u32) {
        self.weather_radius = blocks.clamp(weather::MIN_RADIUS, weather::MAX_RADIUS);
    }

    /// Draws the clouds at the game time `ticks` (and no part of a tick) instead of the
    /// level's: two clients then draw them in the same place.
    pub fn set_cloud_time(&mut self, ticks: Option<i64>) {
        self.cloud_time = ticks;
    }

    /// The FOV Effects option, 0 to 1 (1 unless said otherwise): how much of the field
    /// of view's narrowing in water and lava shows.
    pub fn set_fov_effects(&mut self, scale: f32) {
        self.fov_effects = scale.clamp(0.0, 1.0);
    }

    pub fn fov_effects(&self) -> f32 {
        self.fov_effects
    }

    /// The Distortion Effects option (`screenEffectScale`), 0 to 1 (1 unless said
    /// otherwise): how much Nausea and a nether portal warp the view, by its square.
    pub fn set_distortion_effects(&mut self, scale: f32) {
        self.distortion_effects = scale.clamp(0.0, 1.0);
    }

    /// The FOV Changer module's share of the narrowing in water and lava, 0 to 1 (1,
    /// vanilla's, unless said otherwise): the FOV Effects option is multiplied by it
    /// there, so at 1 the field of view is vanilla's to the bit.
    pub fn view_set_fluid_fov_share(&mut self, share: f32) {
        self.view_fluid_fov_share = share.clamp(0.0, 1.0);
    }

    /// Whether the terrain's translucent layer (water, stained glass, ice) is drawn: it
    /// is unless said otherwise. Off, it is meshed and kept all the same, and only
    /// left out of the frame: what drawing and sorting it cost is measured against that.
    pub fn set_translucent(&mut self, on: bool) {
        self.translucent = on;
        if let Some(w) = &mut self.world {
            w.set_translucent(on);
        }
    }

    /// Whether a section's groups of solid and cutout quads that all face away from
    /// the camera are left out of the frame (on, the default): the picture is the same,
    /// what the GPU is given is less.
    pub fn set_face_culling(&mut self, on: bool) {
        self.face_culling = on;
        if let Some(w) = &mut self.world {
            w.set_face_culling(on);
        }
    }

    pub fn translucent(&self) -> bool {
        self.translucent
    }

    /// Whether block entities are drawn (they are unless said otherwise).
    pub fn set_block_entities(&mut self, on: bool) {
        self.show_block_entities = on;
    }

    pub fn block_entities(&self) -> bool {
        self.show_block_entities
    }

    /// Whether maps are drawn, in item frames and in a GUI (the cartography table's): their pictures
    /// made and their decorations laid out (they are unless said otherwise).
    pub fn set_map_pictures(&mut self, on: bool) {
        self.map_pictures = on;
    }

    /// Whether the Block Overlay's fill tints each box of a shape alone, its inner faces
    /// too (a development switch: the shape is tinted once unless said).
    pub fn set_overlay_fill_each_box(&mut self, on: bool) {
        self.overlay_fill_each_box = on;
        if let Some(m) = &mut self.marks {
            m.fill_each_box_set(on);
        }
    }

    /// Whether other players and mannequins are drawn (they are unless said otherwise).
    pub fn set_players(&mut self, on: bool) {
        self.show_players = on;
    }

    pub fn players(&self) -> bool {
        self.show_players
    }

    /// Whether dropped and thrown items, arrows, orbs and the like are drawn (they are
    /// unless said otherwise).
    pub fn set_entities(&mut self, on: bool) {
        self.show_entities = on;
    }

    pub fn entities(&self) -> bool {
        self.show_entities
    }

    /// Whether container screens draw the entities beside their slots, the mount and
    /// the smithing table's armour stand (they do unless said otherwise; the
    /// inventory's player is drawn either way).
    pub fn set_gui_entities(&mut self, on: bool) {
        self.show_gui_entities = on;
    }

    /// Whether the player's own hands and what they hold are drawn (they are unless
    /// said otherwise; the game leaves them out with its HUD).
    pub fn set_hand(&mut self, on: bool) {
        self.show_hand = on;
    }

    pub fn hand(&self) -> bool {
        self.show_hand
    }

    /// Whether the hotbar's unchanging items are shown from a picture of them (by the
    /// driver unless said otherwise; development, for A/B comparisons).
    pub fn set_hotbar_picture(&mut self, on: bool) {
        self.hotbar_picture = on;
    }

    /// Whether the block the crosshair is on is outlined (it is unless said otherwise;
    /// the game leaves the outline out with its HUD).
    pub fn set_block_outline(&mut self, on: bool) {
        self.block_outline = on;
        if let Some(m) = &mut self.marks {
            m.set_outline(on);
        }
    }

    /// High Contrast Block Outlines (`highContrastBlockOutline`): the outline cyan over
    /// a wide black one.
    pub fn set_high_contrast_outline(&mut self, on: bool) {
        self.high_contrast_outline = on;
        if let Some(m) = &mut self.marks {
            m.set_high_contrast(on);
        }
    }

    /// The Block Overlay module's outline in place of the game's (`None`: the game's).
    pub fn set_block_overlay(&mut self, overlay: Option<BlockOverlay>) {
        self.block_overlay = overlay;
        if let Some(m) = &mut self.marks {
            m.set_overlay(overlay);
        }
    }

    /// The Hitboxes module's style (`None`: off or hidden by `reducedDebugInfo`).
    pub fn set_hitbox_style(&mut self, style: Option<HitboxStyle>) {
        self.hitbox_style = style;
    }

    /// Whether F3 + G's chunk borders are drawn (`DebugRenderer`'s `ChunkBorderRenderer`).
    pub fn set_chunk_borders(&mut self, on: bool) {
        self.chunk_borders = on;
    }

    /// The debug screen's 3D crosshair (`DebugScreenEntries.THREE_DIMENSIONAL_CROSSHAIR`
    /// currently enabled, the camera in the eyes): drawn over the world while the HUD is
    /// shown. Off unless said otherwise.
    pub fn set_debug_crosshair(&mut self, on: bool) {
        self.debug_crosshair = on;
    }

    /// What the debug screen shows (`None`: nothing of it).
    pub fn set_debug_screen(
        &mut self,
        view: Option<ruthenium_ui::hud::debug_screen::DebugScreenView>,
    ) {
        self.debug_screen = view;
    }

    /// F3 + F4's game mode switcher, drawn over the HUD while it is open.
    pub fn set_game_mode_switcher(
        &mut self,
        view: Option<ruthenium_ui::hud::GameModeSwitcherView>,
    ) {
        self.game_mode_switcher = view;
    }

    /// First-person overlay tweaks (low fire, low shield, small totem pop).
    pub fn set_overlay_tweaks(&mut self, tweaks: OverlayTweaks) {
        self.overlay_tweaks = tweaks;
        if let Some(b) = &mut self.block_entities {
            b.set_overlay_tweaks(tweaks);
        }
    }

    /// How names over heads are drawn (the Nametags module; the default is the game's).
    pub fn nametag_set_style(&mut self, style: NametagStyle) {
        self.nametag_style = style;
        if let Some(b) = &mut self.block_entities {
            b.nametag_set_style(style);
        }
    }

    /// How dark the ground behind a text display that asks for the default one is, 0 to
    /// 1 (vanilla's `getBackgroundOpacity(0.25F)`, `DisplayRenderer.java:243`: Text
    /// Background Opacity where Text Background is Everywhere).
    pub fn nametag_set_text_background(&mut self, opacity: f32) {
        self.text_background = opacity;
        if let Some(b) = &mut self.block_entities {
            b.nametag_set_text_background(opacity);
        }
    }

    /// Nick Hider: the player's own names (`own.0`: the one it logged in with, and one
    /// the server renamed it to since) shown as `own.1` in the HUD's texts, its screens',
    /// names over heads, text displays and signs; `None`: as they are. Cheap to call every
    /// frame: what is laid out is laid out again only when this changes.
    pub fn nick_set(&mut self, own: Option<(&[&str], &str)>) {
        let same = match (&self.nick, own) {
            (Some(swap), Some((names, with))) => swap.is_of(names, with),
            (None, None) => true,
            // (Names that leave nothing to swap are none.)
            (None, Some((names, with))) => {
                ruthenium_protocol::text::nick::NickSwap::of(names, with).is_none()
            }
            _ => false,
        };
        if same {
            return;
        }
        self.nick =
            own.and_then(|(names, with)| ruthenium_protocol::text::nick::NickSwap::of(names, with));
        if let Some(b) = &mut self.block_entities {
            b.nick_set(self.nick.as_ref());
        }
        if let Some(h) = &mut self.hud {
            h.nick_set(self.nick.as_ref());
        }
    }

    /// Custom entity hurt tint (`argb`, `0xAARRGGBB`) and whether worn armour flashes too.
    pub fn set_hit_colour(&mut self, argb: u32, armour: bool) {
        let abgr = terrain::world::argb_to_abgr(argb);
        self.hurt_colour_abgr = abgr;
        self.hurt_armour = armour;
        if let Some(w) = &mut self.world {
            w.set_hurt_colour_abgr(abgr);
        }
        if let Some(b) = &mut self.block_entities {
            b.set_hurt_colour_abgr(abgr);
            b.set_hurt_armour(armour);
        }
    }

    pub fn block_outline(&self) -> bool {
        self.block_outline
    }

    /// How the view moves with the player: the game's View Bobbing and Damage Tilt
    /// options.
    pub fn set_view_options(&mut self, options: ViewOptions) {
        self.view_options = options;
    }

    pub fn view_options(&self) -> ViewOptions {
        self.view_options
    }

    /// What the last frame drew on single blocks.
    pub fn mark_stats(&self) -> Option<MarkStats> {
        self.marks.as_ref().map(BlockMarks::stats)
    }

    /// Whether entities cast shadows (they do unless said otherwise).
    pub fn set_entity_shadows(&mut self, on: bool) {
        self.entity_shadows = on;
        if let Some(b) = &mut self.block_entities {
            b.set_shadows(on);
        }
    }

    /// Low quality tier: skip second-pass back-faces on worn armour (`ModelCutoutBacks`).
    pub fn set_cull_model_backs(&mut self, cull: bool) {
        self.cull_model_backs = cull;
        if let Some(b) = &mut self.block_entities {
            b.set_cull_model_backs(cull);
        }
    }

    pub fn entity_shadows(&self) -> bool {
        self.entity_shadows
    }

    /// Whether enchanting tables' books are drawn over them (they are unless said
    /// otherwise: `--table-book`).
    pub fn enchant_set_book_shown(&mut self, on: bool) {
        self.enchant_book_shown = on;
        if let Some(b) = &mut self.block_entities {
            b.enchant_set_book_shown(on);
        }
    }

    pub fn enchant_book_shown(&self) -> bool {
        self.enchant_book_shown
    }

    /// Use flexible capes in the world, or the original rigid model when disabled.
    pub fn set_cape_physics(&mut self, physics: Option<CapePhysics>) {
        self.cape_physics = physics;
        if let Some(b) = &mut self.block_entities {
            b.set_cape_physics(physics);
        }
    }

    /// Whether dropped items tumble as they fly and come to rest on a side, drawn only
    /// (the Item Physics module; off unless said otherwise, and then they bob and turn as
    /// in the game).
    pub fn item_physics_set(&mut self, on: bool) {
        self.item_physics = on;
        if let Some(b) = &mut self.block_entities {
            b.item_physics_set(on);
        }
    }

    /// How strongly dropped items tumble with the Item Physics module on (1: as made; 0:
    /// not at all, they lie flat and still).
    pub fn item_physics_tumble_set(&mut self, strength: f32) {
        self.item_physics_tumble = strength;
        if let Some(b) = &mut self.block_entities {
            b.item_physics_tumble_set(strength);
        }
    }

    /// The game's Glint Strength and Glint Speed options, each 0 to 1 (0.75 and 0.5
    /// unless said otherwise), for what glints in the world and in a GUI alike.
    pub fn set_gui_glint(&mut self, strength: f32, speed: f64) {
        self.gui_glint_options.strength = strength.clamp(0.0, 1.0);
        self.gui_glint_options.speed = speed.clamp(0.0, 1.0);
        if let Some(b) = &mut self.block_entities {
            b.set_gui_glint_options(self.gui_glint_options);
        }
    }

    /// Whether the items a GUI shows glint (they do unless said otherwise).
    pub fn set_gui_glint_shown(&mut self, on: bool) {
        self.gui_glint_options.gui = on;
        if let Some(b) = &mut self.block_entities {
            b.set_gui_glint_options(self.gui_glint_options);
        }
    }

    pub fn gui_glint_options(&self) -> block_entity::renderer::GlintOptions {
        self.gui_glint_options
    }

    /// Whether the enchanting table screen's book is drawn (it is unless said otherwise:
    /// a development switch).
    pub fn set_gui_book_shown(&mut self, on: bool) {
        self.gui_book_shown = on;
        if let Some(h) = &mut self.hud {
            h.set_gui_book_shown(on);
        }
    }

    pub fn gui_book_shown(&self) -> bool {
        self.gui_book_shown
    }

    /// Whether vanilla's camera overlays are drawn: the spyglass's scope, a carved
    /// pumpkin's blur, frost, a portal's swirl and Nausea's glow (they are unless said
    /// otherwise: a development switch).
    pub fn set_camera_overlays_shown(&mut self, on: bool) {
        self.camera_overlays_shown = on;
        if let Some(h) = &mut self.hud {
            h.set_camera_overlays_shown(on);
        }
    }

    pub fn camera_overlays_shown(&self) -> bool {
        self.camera_overlays_shown
    }

    /// The camera overlays' files (`minecraft:textures/misc/spyglass_scope.png`) that are
    /// wanted and have not been asked for: each is to be read from the packs in use and
    /// handed back with [`Self::camera_overlay_found`].
    pub fn camera_overlays_wanted(&mut self) -> Vec<String> {
        self.hud
            .as_mut()
            .map_or_else(Vec::new, hud::Hud::camera_overlays_wanted)
    }

    /// The answer to one of [`Self::camera_overlays_wanted`]: its picture, or none.
    pub fn camera_overlay_found(&mut self, path: &str, image: Option<OverlayImage>) {
        if let Some(h) = &mut self.hud {
            h.camera_overlay_found(path, image);
        }
    }

    /// The skins that are wanted for what is in view and have not been asked for.
    pub fn take_skin_requests(&mut self) -> Vec<Arc<SkinSource>> {
        self.block_entities
            .as_mut()
            .map_or_else(Vec::new, BlockEntityRenderer::take_skin_requests)
    }

    /// The answer to one of [`Self::take_skin_requests`].
    pub fn skin_found(&mut self, source: &Arc<SkinSource>, skin: LoadedSkin) {
        if let Some(b) = &mut self.block_entities {
            b.skin_found(source, skin);
        }
    }

    /// Whether the terrain is drawn with multi-draw indirect
    /// (`isChunkRenderingUsingMultiDrawIndirect`).
    pub fn terrain_multi_draws(&self) -> bool {
        self.world.as_ref().is_some_and(WorldRenderer::multi_draws)
    }

    /// How the terrain's texels are filtered (as vanilla's RGSS unless said otherwise).
    pub fn set_terrain_shader(&mut self, shader: TerrainShader) {
        self.terrain_shader = shader;
        if let Some(w) = &mut self.world {
            w.set_shader(shader);
        }
    }

    pub fn terrain_shader(&self) -> TerrainShader {
        self.terrain_shader
    }

    /// Chunk Fade: how long a section takes to come out of the fog's colour once it
    /// has a mesh, in milliseconds (750 unless said otherwise; 0: no fade).
    pub fn set_chunk_fade_ms(&mut self, ms: u32) {
        self.chunk_fade_ms = ms;
        if let Some(w) = &mut self.world {
            w.set_fade_ms(ms);
        }
    }

    pub fn chunk_fade_ms(&self) -> u32 {
        self.chunk_fade_ms
    }

    /// When the sky is drawn: after the world's opaque layers unless said otherwise.
    pub fn set_sky_order(&mut self, order: SkyOrder) {
        self.sky_order = order;
    }

    pub fn sky_order(&self) -> SkyOrder {
        self.sky_order
    }

    /// Whether the terrain is fogged and block light flickers, and how bright the
    /// Brightness option makes things.
    pub fn set_atmosphere_options(&mut self, options: AtmosphereOptions) {
        self.atmosphere_options = options;
    }

    pub fn atmosphere_options(&self) -> AtmosphereOptions {
        self.atmosphere_options
    }

    /// What the Fullbright, Time Changer and Weather Changer modules change about the
    /// world drawn (drawing only; none unless said otherwise).
    pub fn set_look_overrides(&mut self, overrides: LookOverrides) {
        self.atmosphere_options.overrides = overrides;
    }

    /// Whether blocks are lit corner by corner from the blocks around them (Smooth
    /// Lighting, on unless said otherwise) or a face at a time. Takes effect when the
    /// world's assets are loaded ([`Self::load_world`]), and from then on every section
    /// is meshed again when it changes.
    pub fn set_smooth_lighting(&mut self, smooth: bool) {
        self.smooth_lighting = smooth;
        // A change once there is a world meshes it all again (vanilla's `ao` option:
        // `allChanged`).
        if let Some(w) = &mut self.world
            && w.smooth_lighting() != smooth
        {
            w.set_smooth_lighting(smooth);
            w.remesh_all(&mut self.uploads, self.last_frame);
        }
    }

    /// F3 + A (`levelExtractor.allChanged`): every section of the world meshed again
    /// with the same assets. Nothing without a world.
    pub fn debug_reload_chunks(&mut self) {
        if let Some(w) = &mut self.world {
            w.remesh_all(&mut self.uploads, self.last_frame);
        }
    }

    /// Biome Blend: over how many columns each way grass, leaves and water take the mean
    /// of the biomes' colours (0 to 7; 2 unless said otherwise). Takes effect when the
    /// world's assets are loaded ([`Self::load_world`]), and from then on every section
    /// is meshed again when it changes.
    pub fn set_biome_blend(&mut self, radius: u8) {
        self.biome_blend = radius.min(terrain::MAX_BLEND_RADIUS);
        // A change once there is a world meshes it all again (the option's
        // `allChanged`).
        if let Some(w) = &mut self.world
            && w.biome_blend() != self.biome_blend
        {
            w.set_biome_blend(self.biome_blend);
            w.remesh_all(&mut self.uploads, self.last_frame);
        }
    }

    /// Whether Shift is held, which items' definitions may ask (`extended_view`).
    pub fn set_shift(&mut self, held: bool) {
        if let Some(models) = &mut self.block_entities {
            models.set_shift(held);
        }
    }

    /// Entity Distance (`entityDistanceScaling`, 0.5 to 5; 1 unless said otherwise): how
    /// far entities are drawn against the usual.
    pub fn set_entity_distance(&mut self, scale: f64) {
        self.entity_distance = scale;
    }

    pub fn biome_blend(&self) -> u8 {
        self.world
            .as_ref()
            .map_or(self.biome_blend, |w| w.biome_blend())
    }

    /// Whether the terrain is meshed with smooth lighting (what was asked for until a
    /// world is loaded).
    pub fn smooth_lighting(&self) -> bool {
        self.world
            .as_ref()
            .map_or(self.smooth_lighting, |w| w.smooth_lighting())
    }

    /// Whether only what can be seen from the camera through the sections' open faces
    /// is meshed and drawn (cave culling, on unless said otherwise), or everything
    /// loaded that is inside the view. Takes effect when the world's assets are loaded
    /// ([`Self::load_world`]).
    pub fn set_terrain_culling(&mut self, culling: bool) {
        self.terrain_culling = culling;
    }

    /// Whether the terrain is drawn with cave culling (what was asked for until a
    /// world is loaded).
    pub fn terrain_culling(&self) -> bool {
        self.world
            .as_ref()
            .map_or(self.terrain_culling, |w| w.stats().culling)
    }

    /// Asks for the terrain's sections to be drawn this way. A GPU that cannot draw
    /// several commands in one call draws a page at a time instead, and says so once.
    pub fn set_terrain_draws(&mut self, draws: TerrainDraws) {
        self.terrain_draws = draws;
        if let Some(w) = &mut self.world {
            let actual = w.set_draws(draws);
            if actual != draws {
                eprintln!(
                    "[render] this GPU has no multi-draw indirect with a first instance: the terrain is drawn {} instead",
                    actual.name()
                );
            }
        }
    }

    /// Sets the distance band schedule used by paged/MDI solid terrain draws.
    pub fn set_terrain_bands(&mut self, bands: TerrainBands) {
        self.terrain_bands = bands;
        if let Some(w) = &mut self.world {
            w.set_bands(bands);
        }
    }

    pub fn terrain_bands(&self) -> TerrainBands {
        self.world
            .as_ref()
            .map_or(self.terrain_bands, WorldRenderer::bands)
    }

    /// Asks for the terrain's sections that are hidden behind others to be left out,
    /// or not. The picture is the same; a GPU that cannot draw several commands in one
    /// call, or cannot read its depth image in a shader, leaves none out.
    pub fn set_terrain_occlusion(&mut self, occlusion: TerrainOcclusion) {
        self.terrain_occlusion = occlusion;
        if let Some(w) = &mut self.world {
            w.set_occlusion(occlusion);
        }
    }

    pub fn terrain_occlusion(&self) -> TerrainOcclusion {
        self.terrain_occlusion
    }

    /// How the terrain's sections are drawn (what was asked for until a world is
    /// loaded).
    pub fn terrain_draws(&self) -> TerrainDraws {
        self.world
            .as_ref()
            .map_or(self.terrain_draws, WorldRenderer::draws)
    }

    /// The terrain's part of the render thread's time in the last frame.
    pub fn world_times(&self) -> WorldTimes {
        self.world_times
    }

    /// Lightweight per-frame event counts for the last frame rendered.
    pub fn frame_diagnostics(&self) -> FrameDiagnostics {
        self.frame_diagnostics
    }

    /// Peak bytes used in a single frame of [`FrameData`].
    pub fn frame_data_peak_bytes(&self) -> u64 {
        self.frame_data.peak_used()
    }

    /// Whether the world's time is kept by what it was spent on: the render thread's in
    /// [`WorldTimes::parts`], and the GPU's by zone ([`Self::gpu_zones`]). Measuring
    /// costs a little of both, so nothing is kept unless asked for.
    pub fn set_frame_parts(&mut self, on: bool) {
        self.frame_parts = on;
        self.frames.set_zone_stats(on);
    }

    /// Controls whether newly rendered frames accumulate GPU zones into [`Self::gpu_zones`].
    pub fn set_gpu_zones_collecting(&mut self, collecting: bool) {
        self.frames.set_zone_stats_collecting(collecting);
    }

    /// The GPU's time by zone since [`Self::reset_gpu_zones`], if it is kept.
    pub fn gpu_zones(&self) -> &[ruthenium_gpu::ZoneStat] {
        self.frames.zone_stats()
    }

    /// Number of completed frames accumulated into [`Self::gpu_zones`].
    pub fn gpu_zone_frames(&self) -> u64 {
        self.frames.zone_frames()
    }

    pub fn reset_gpu_zones(&mut self) {
        self.frames.reset_zone_stats();
    }

    /// From a change to the frame that shows it, for the meshes installed since the
    /// last [`Self::reset_world_latencies`].
    pub fn world_latencies(&self) -> Option<WorldLatencies> {
        self.world.as_ref().map(WorldRenderer::latencies)
    }

    /// Forgets the latencies so far (a measurement begins).
    pub fn reset_world_latencies(&mut self) {
        if let Some(w) = &mut self.world {
            w.reset_latencies();
        }
    }

    /// The upload ring's counters, and how full it is now.
    pub fn upload_stats(&self) -> ruthenium_gpu::UploadStats {
        self.uploads.stats()
    }

    /// Translates the world's and the HUD's texts with `lang` from now on (the game's
    /// language in use; until the world's assets are loaded this does nothing, and they
    /// bring their own).
    pub fn set_language(&mut self, lang: Arc<std::collections::HashMap<String, String>>) {
        if let Some(b) = &mut self.block_entities
            && b.set_lang(lang)
            && let Some(h) = &mut self.hud
        {
            h.forget_text();
        }
    }

    /// Whether the world's assets are loaded ([`Self::load_world`]).
    pub fn has_world(&self) -> bool {
        self.world.is_some()
    }

    /// Whether frames given a world draw it: its atlas, light map and indices have
    /// arrived on the GPU.
    pub fn world_ready(&self) -> bool {
        self.world.as_ref().is_some_and(|w| w.ready(&self.textures))
    }

    /// Whether a camera at `position` in the level `epoch` is in a section that is
    /// drawn: the world's draws have what they read, and that section has its mesh (or
    /// is known to be air) and is a third faded in. What vanilla waits for before the
    /// player counts as loaded into a level (`isSectionCompiledAndVisible` of the
    /// camera's block, LevelRenderer.java:315-320).
    pub fn camera_section_shows(&self, epoch: u64, position: [f64; 3]) -> bool {
        self.depth.is_some()
            && self.world.as_ref().is_some_and(|w| {
                w.ready(&self.textures)
                    && w.section_shows(
                        epoch,
                        position.map(|c| c.floor() as i32),
                        std::time::Instant::now(),
                    )
            })
    }

    /// Whether the initial world mesh queue has drained at least once since join/reload.
    pub fn world_initial_load_done(&self) -> bool {
        self.world
            .as_ref()
            .is_some_and(terrain::world::WorldRenderer::initial_load_done)
    }

    /// Reports the frame's pace to the upload ring's gameplay budget.
    pub fn pace_uploads(
        &mut self,
        interval: std::time::Duration,
        target: Option<std::time::Duration>,
        time_left: Option<std::time::Duration>,
    ) {
        self.uploads.pace(interval, target, time_left);
    }

    /// How far the block atlas has got on its way to the GPU, 0 to 1.
    pub fn world_progress(&self) -> f32 {
        self.world
            .as_ref()
            .map_or(0.0, |w| w.atlas_progress(&self.textures))
    }

    /// How many times [`Self::clear_world`] has run: a [`WorldFrame`] taken before the
    /// last of them is of a session that is over, and not to be drawn.
    pub fn worlds_cleared(&self) -> u64 {
        self.worlds_cleared
    }

    /// Forgets every section's mesh, what was kept of the entities and block entities,
    /// and the images only a world needs: the session they were of has ended. The assets
    /// stay for the next one.
    pub fn clear_world(&mut self) {
        self.worlds_cleared += 1;
        if let Some(w) = &mut self.world {
            w.clear(&mut self.uploads, self.last_frame);
        }
        if let Some(b) = &mut self.block_entities {
            b.forget_level();
        }
        if let Some(p) = &mut self.particles {
            p.forget_level();
        }
        if let Some(h) = &mut self.hud {
            // (No frame is being made: the last one may still read them.)
            h.drop_targets(
                &mut self.textures,
                &mut self.retired_depths,
                self.last_frame + 1,
            );
        }
        // As large as the window, and the menus draw without one.
        if let Some(old) = self.depth.take() {
            self.retired_depths.push((self.last_frame, old));
        }
    }

    /// The player's key bindings from now on, for the HUD's text that names them.
    pub fn set_key_bindings(&mut self, keys: Arc<ruthenium_protocol::text::BoundKeys>) {
        self.key_bindings = keys;
    }

    /// What the last frame's HUD was made of, if there is one.
    /// The chat screen the HUD draws from now on (none: it is closed).
    /// The container screen over the HUD from now on, with the pointer in GUI units.
    pub fn set_container_screen(
        &mut self,
        screen: Option<(Arc<ruthenium_sim::session::ContainerView>, (f64, f64))>,
    ) {
        self.container_screen = screen;
    }

    /// Clears the dialog/book/toast layer buffers without building `DialogFrame` or
    /// resolving advancement textures, for frames with no dialog or book screen open.
    pub fn clear_dialog_layers(&mut self) {
        if let Some(hud) = self.hud.as_mut() {
            hud.clear_dialog_layers();
        }
    }

    /// Lets `f` lay out and fill a dialog's screen for this frame with the GUI's sprites
    /// and the game's font and language, once they are there (`None` before); it is
    /// drawn over the HUD. Layers left empty draw nothing. `screen` says what it is: the
    /// textures other screens show stay `None`.
    pub fn dialog_frame<R>(
        &mut self,
        screen: DialogKind,
        f: impl FnOnce(Option<DialogFrame<'_>>) -> R,
    ) -> R {
        let keys = self.key_bindings.clone();
        match (self.hud.as_mut(), self.block_entities.as_ref()) {
            (Some(hud), Some(models)) => {
                let advancement_textures = if screen == DialogKind::Advancements {
                    hud.advancement_textures(&self.textures)
                } else {
                    Default::default()
                };
                match hud.dialog_parts(screen, &self.textures) {
                    Some((sprites, layers, background, book_texture, nick)) => {
                        let lang = ruthenium_protocol::text::WithKeys {
                            lang: models.lang(),
                            keys: &keys,
                        };
                        f(Some(DialogFrame {
                            sprites,
                            font: models.font(),
                            lang: &lang,
                            background,
                            book_texture,
                            nick,
                            layers,
                            advancement_textures,
                        }))
                    }
                    None => f(None),
                }
            }
            _ => f(None),
        }
    }

    /// Lets `f` lay out what Ruthenium draws over the next frame's HUD (its modules, the
    /// HUD editor's marks), in the HUD's units and the game's font, once there is a HUD
    /// (`None` before). What was laid out for a frame is drawn in that frame alone.
    pub fn hud_extras<R>(
        &mut self,
        f: impl FnOnce(&ruthenium_assets::Font, &mut ruthenium_ui::hud::HudExtras) -> R,
    ) -> Option<R> {
        let (hud, models) = (self.hud.as_mut()?, self.block_entities.as_ref()?);
        let extras = hud.extras_mut();
        extras.clear();
        Some(f(models.font(), extras))
    }

    /// The modules in Ruthenium's space look over the next frame's HUD, in window
    /// pixels: `shapes[0]` (their slabs) under the HUD's own parts, `glyphs[0]` (their
    /// words, from the menus' glyph atlas texture `atlas`) over them, and the top layer
    /// (`shapes[1]`, then `glyphs[1]`: the HUD editor's label) over those. Drawn in that
    /// frame alone.
    pub fn hud_space(
        &mut self,
        shapes: [&[ruthenium_ui::modern::Shape]; 2],
        glyphs: [&[ruthenium_ui::text::GlyphQuad]; 2],
        atlas: TextureId,
    ) {
        if let Some(hud) = self.hud.as_mut() {
            hud.set_space(shapes, glyphs, atlas);
        }
    }

    pub fn set_chat_input(&mut self, input: Option<ruthenium_ui::hud::ChatInput>) {
        self.chat_input = input;
    }

    /// How the chat screen's chat was drawn, if it was since the last call.
    pub fn take_chat_shown(&mut self) -> Option<ruthenium_ui::hud::ChatShown> {
        self.hud.as_mut()?.take_chat_shown()
    }

    /// How large the game's parts that modules move (the chat, the boss bars, the player
    /// list) were last laid out; all `None` before there is a HUD.
    pub fn hud_parts_shown(&self) -> ruthenium_ui::hud::PartsShown {
        self.hud
            .as_ref()
            .map(hud::Hud::parts_shown)
            .unwrap_or_default()
    }

    /// How often the HUD was laid out so far, and why.
    pub fn hud_cache_stats(&self) -> Option<HudCacheStats> {
        self.hud.as_ref().map(hud::Hud::cache_stats)
    }

    pub fn hud_stats(&self) -> Option<HudStats> {
        self.hud.as_ref().map(hud::Hud::stats)
    }

    /// What the terrain is doing, if a world is loaded.
    pub fn world_stats(&self) -> Option<WorldStats> {
        let mut stats = self.world.as_ref().map(WorldRenderer::stats)?;
        stats.block_entities = self
            .block_entities
            .as_ref()
            .map(BlockEntityRenderer::stats)
            .unwrap_or_default();
        Some(stats)
    }

    /// Makes the depth image the size of the target the world is drawn into.
    fn ensure_depth(&mut self, extent: vk::Extent2D) -> Result<(), ruthenium_gpu::Error> {
        // One whose depths can be copied out only once the occlusion probe asks; transient
        // (`LAZILY_ALLOCATED` where supported) when occlusion and depth readback are both off.
        let read_back = self.depth_read_back;
        let need_keep_depth = read_back
            || self.occlusion_probe_requested
            || (self.occlusion_ready && self.terrain_occlusion != TerrainOcclusion::Off);
        if self.depth.as_ref().is_some_and(|d| {
            d.extent() == extent
                && (d.read_back() || !read_back)
                && (!d.transient() || !need_keep_depth)
        }) {
            return Ok(());
        }
        // Retire the previous depth target on the frame timeline rather than stalling
        // the device with `vkDeviceWaitIdle` on window resize.
        if let Some(old) = self.depth.take() {
            let last_use = self.last_frame.saturating_sub(1);
            self.retired_depths.push((last_use, old));
        }
        self.depth = Some(if !need_keep_depth {
            DepthTarget::new_transient(self.frames.gpu().clone(), extent)?
        } else {
            DepthTarget::new(self.frames.gpu().clone(), extent, read_back)?
        });
        Ok(())
    }

    /// Starts checking every frame that uploads arrive intact (see [`UploadCheck`]).
    pub fn enable_upload_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        if self.check.is_none() {
            self.check = Some(UploadCheck::new(self.frames.gpu().clone())?);
            // Also run the path where a frame's transfer copies wait for the next frame.
            self.uploads.force_deferral_every(3);
        }
        Ok(())
    }

    /// What the upload check has seen, if it is on; how many frames' transfer copies had
    /// to wait for a free command buffer; and how many images went on the transfer queue.
    pub fn upload_check(&self) -> Option<(UploadCheckReport, u64, u64)> {
        self.check.as_ref().map(|c| {
            (
                c.report(),
                self.uploads.deferred_transfers(),
                self.uploads.transferred_images(),
            )
        })
    }

    /// Starts streaming a texture larger than the upload ring, worker-written blocks and
    /// pooled ranges every frame (see [`StreamCheck`]). It needs the upload ring to
    /// itself: not together with the upload or the texture table check.
    pub fn enable_stream_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        if self.stream_check.is_none() {
            self.stream_check = Some(StreamCheck::new(
                self.frames.gpu().clone(),
                &mut self.uploads,
            )?);
        }
        Ok(())
    }

    /// What the streaming check has seen, if it is on: its report, the upload ring's
    /// counters, its pool's, and how often a reservation was refused for want of room
    /// while an urgent one still got some.
    pub fn stream_check(&self) -> Option<(StreamCheckReport, UploadStats, PoolStats, u64)> {
        self.stream_check.as_ref().map(|c| {
            (
                c.report(),
                self.uploads.stats(),
                c.pool_stats(),
                c.limit_hits(),
            )
        })
    }

    /// Starts filling, reloading and reading back the texture table every frame (see
    /// [`TableCheckReport`]).
    pub fn enable_table_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        if self.table_check.is_none() {
            self.table_check = Some(table_check::TableCheck::new(
                self.frames.gpu().clone(),
                self.pipelines.format(),
                self.textures.capacity(),
            )?);
        }
        Ok(())
    }

    /// Starts drawing and reading back the colour fixture every frame (see
    /// [`ColourCheckReport`]).
    pub fn enable_colour_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        self.frames.enable_screenshot_usage();
        if self.colour_check.is_none() {
            self.colour_check = Some(colour_check::ColourCheck::new(
                self.frames.gpu().clone(),
                self.pipelines.format(),
                &mut self.textures,
                &mut self.uploads,
            )?);
        }
        Ok(())
    }

    /// Starts drawing and reading back the terrain fixture every frame (see
    /// [`TerrainCheckReport`]).
    pub fn enable_terrain_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        if self.terrain_check.is_none() {
            self.terrain_check = Some(terrain_check::TerrainCheck::new(
                self.frames.gpu().clone(),
                self.pipelines.format(),
                &mut self.textures,
                &mut self.uploads,
            )?);
        }
        Ok(())
    }

    /// Starts drawing and reading back the sky and clouds fixture every frame (see
    /// [`SkyCheckReport`]).
    pub fn enable_sky_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        if self.sky_check.is_none() {
            self.sky_check = Some(sky_check::SkyCheck::new(
                self.frames.gpu().clone(),
                self.pipelines.format(),
            )?);
        }
        Ok(())
    }

    /// What the sky check has seen, if it is on.
    pub fn sky_check(&self) -> Option<SkyCheckReport> {
        self.sky_check.as_ref().map(sky_check::SkyCheck::report)
    }

    /// Starts drawing and reading back the post effects' passes, one a frame (see
    /// [`PostCheckReport`]).
    pub fn enable_post_check(&mut self) -> Result<(), ruthenium_gpu::Error> {
        if self.post_check.is_none() {
            self.post_check = Some(post_check::PostCheck::new(
                self.frames.gpu().clone(),
                self.pipelines.format(),
                &mut self.textures,
                &mut self.uploads,
            )?);
        }
        Ok(())
    }

    /// What the post effects' check has seen, if it is on.
    pub fn post_check(&self) -> Option<PostCheckReport> {
        self.post_check.as_ref().map(post_check::PostCheck::report)
    }

    /// What the terrain check has seen, if it is on.
    pub fn terrain_check(&self) -> Option<TerrainCheckReport> {
        self.terrain_check
            .as_ref()
            .map(terrain_check::TerrainCheck::report)
    }

    /// What the colour check has seen, if it is on.
    pub fn colour_check(&self) -> Option<ColourCheckReport> {
        self.colour_check
            .as_ref()
            .map(colour_check::ColourCheck::report)
    }

    /// What the texture table check has seen, if it is on.
    pub fn table_check(&self) -> Option<TableCheckReport> {
        self.table_check
            .as_ref()
            .map(table_check::TableCheck::report)
    }

    /// The pipeline cache this run opened: its interface hash, the bytes it loaded (none
    /// on a cold start) and whether it is kept in a file.
    pub fn pipeline_cache(&self) -> (u64, usize, bool) {
        (
            self.cache.interface(),
            self.cache.loaded_bytes(),
            self.cache.on_disk(),
        )
    }

    /// The terrain vertex candidates as this GPU can draw them: its name and the check.
    pub fn vertex_layout_checks(&self) -> Vec<(&'static str, ruthenium_gpu::VertexLayoutCheck)> {
        TERRAIN_VERTEX_CANDIDATES
            .iter()
            .map(|c| {
                (
                    c.name,
                    self.gpu().check_vertex_layout(c.bytes, c.attributes),
                )
            })
            .collect()
    }

    /// How full the texture table is and has been.
    pub fn texture_stats(&self) -> TextureTableStats {
        self.textures.stats()
    }

    /// The textures there are, counted by the code that made them
    /// ([`TextureTable::census`]): what a full table is full of.
    pub fn texture_census(&self) -> String {
        let pictures = self
            .block_entities
            .as_ref()
            .map(|b| format!("; {}", b.pictures_census()))
            .unwrap_or_default();
        format!("{}{pictures}", self.textures.census())
    }

    /// Whether there are clouds to draw: the last picture of them could be read.
    pub fn has_clouds(&self) -> bool {
        self.clouds.is_some()
    }

    /// The items' vertex pool (for `--exercise-reloads`); none without block entities.
    pub fn item_pool_stats(&self) -> Option<PoolStats> {
        self.block_entities
            .as_ref()
            .map(BlockEntityRenderer::item_pool_stats)
    }

    /// Creates textures of `desc`'s size (contents `texels`) as a loading screen stages
    /// them (`UploadPhase::Loading`: no budget, no cap on a batch's images) until the
    /// upload ring or the texture table takes no more for now, and returns them (for
    /// `--exercise-reloads`: a ring full for this frame). Stops at `max`.
    pub fn exercise_fill_uploads(
        &mut self,
        desc: TextureDesc,
        texels: &[u8],
        max: usize,
    ) -> Result<Vec<TextureId>, ruthenium_gpu::Error> {
        let phase = self.uploads.phase();
        self.uploads.set_phase(UploadPhase::Loading);
        let mut made = Vec::new();
        let result = loop {
            if made.len() == max {
                break Ok(());
            }
            match self
                .textures
                .create_with(&mut self.uploads, desc, &[texels], Arrival::NextFrame)
            {
                Ok(id) => made.push(id),
                Err(e) if e.try_again() => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.uploads.set_phase(phase);
        match result {
            Ok(()) => Ok(made),
            Err(e) => {
                for id in made {
                    self.textures.destroy(id);
                }
                Err(e)
            }
        }
    }

    /// Asks for the vertices of items' models by their numbers and stages them, as a
    /// frame with those items in it does (for `--exercise-reloads`, which draws no world:
    /// call it before a frame's [`Self::render`]). How many of them there are, and how
    /// many have their vertices.
    pub fn exercise_items(&mut self, meshes: std::ops::Range<u32>) -> (u32, u32) {
        let Some(b) = &mut self.block_entities else {
            return (0, 0);
        };
        b.note_ready(&self.uploads);
        let there = b.want_items(meshes);
        b.stage(&mut self.textures, &mut self.uploads);
        there
    }

    /// The most bytes the items' vertices take (for `--exercise-reloads`).
    pub fn exercise_item_budget(&mut self, bytes: u64) {
        if let Some(b) = &mut self.block_entities {
            b.set_item_budget(bytes);
        }
    }

    /// Creates a texture and stages its levels (see [`TextureTable::create_with`]). A
    /// full upload ring or texture table ([`ruthenium_gpu::Error::try_again`]) is an error
    /// the caller retries in a later frame.
    #[track_caller]
    pub fn create_texture(
        &mut self,
        desc: TextureDesc,
        mips: &[&[u8]],
        arrival: Arrival,
    ) -> Result<TextureId, ruthenium_gpu::Error> {
        self.textures
            .create_with(&mut self.uploads, desc, mips, arrival)
    }

    /// Updates one or more mip-0 rectangles of an existing ready texture without
    /// replacing the GPU image (used for incremental MSDF glyph atlas patches).
    pub fn update_texture_regions(
        &mut self,
        id: TextureId,
        regions: &[(ruthenium_gpu::ImageRegion, &[u8])],
    ) -> Result<(), ruthenium_gpu::UploadError> {
        self.textures.update(&mut self.uploads, id, regions)
    }

    /// Destroys a texture once the frames that may use it have finished (see
    /// [`TextureTable::destroy`]).
    pub fn destroy_texture(&mut self, id: TextureId) {
        self.textures.destroy(id);
    }

    /// Whether frames recorded from now on may sample `id`.
    pub fn texture_ready(&self, id: TextureId) -> bool {
        self.textures.is_ready(id)
    }

    /// Copies the next frame drawn into the window (see [`Self::take_screenshot`]).
    pub fn request_screenshot(&mut self) {
        self.frames.enable_screenshot_usage();
        self.screenshot_requested = true;
    }

    /// A requested screenshot once its frame has finished: `(width, height, RGBA)`.
    /// Swapchains that cannot be read give none, and the request stays pending.
    pub fn take_screenshot(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, ruthenium_gpu::Error> {
        match &self.screenshot {
            Some(s) if s.done(&self.frames)? => {
                Ok(self.screenshot.take().map(Screenshot::into_rgba))
            }
            _ => Ok(None),
        }
    }

    /// Development: the next frame that draws the world straight into the window draws
    /// its solid and cutout terrain alone, and what those depths hide of the sections
    /// drawn is measured (see [`Self::take_occlusion_report`]).
    pub fn request_occlusion_probe(&mut self) {
        self.occlusion_probe_requested = true;
        self.depth_read_back = true;
    }

    /// What a requested probe found, once its frame has finished.
    pub fn take_occlusion_report(
        &mut self,
    ) -> Result<Option<occlusion_probe::OcclusionReport>, ruthenium_gpu::Error> {
        match &self.occlusion_probe {
            Some((shot, _, _, _)) if shot.done(&self.frames)? => {}
            _ => return Ok(None),
        }
        // The frame's own results, if it tested: the world has them a frame or two
        // after the frame has finished.
        let mut results = None;
        if let (Some((_, _, _, true)), Some(world)) = (&self.occlusion_probe, &mut self.world) {
            results = world.take_kept_results();
            if results.is_none() {
                return Ok(None);
            }
        }
        Ok(self
            .occlusion_probe
            .take()
            .map(|(shot, view, sections, _)| {
                let (width, height, depths) = shot.into_depths();
                occlusion_probe::measure(
                    width,
                    height,
                    &depths,
                    &view,
                    &sections,
                    results.as_deref(),
                )
            }))
    }

    /// Which frame the last screenshot recorded was of, which swapchain it drew to
    /// ([`ruthenium_gpu::SwapchainInfo::generation`]) and whether it was the first frame
    /// drawn to that swapchain.
    pub fn screenshot_of(&self) -> Option<(u64, u32, bool)> {
        self.screenshot_of
    }

    /// Frames that drew glass shapes into the window with no backdrop behind them (a flat
    /// tint instead): none, unless the backdrop's images could not be made.
    pub fn glass_fallbacks(&self) -> u64 {
        self.glass_fallbacks
    }

    /// Development: now and then, replace the swapchain a second time in one frame, so
    /// one is retired that no frame drew to (see also [`FrameLoop::invalidate`]).
    pub fn exercise_recreation(&mut self) {
        self.exercise_recreation = true;
    }

    /// The development overlay (hidden until `set_visible`).
    pub fn overlay_mut(&mut self) -> &mut Overlay {
        &mut self.overlay
    }

    pub fn gpu(&self) -> &Arc<Gpu> {
        self.frames.gpu()
    }

    pub fn frames(&self) -> &FrameLoop {
        &self.frames
    }

    pub fn frames_mut(&mut self) -> &mut FrameLoop {
        &mut self.frames
    }

    /// Creates the backdrop's images when shapes are drawn (before the texture table's
    /// `begin_frame`, so this frame's set holds them), remakes them for the swapchain this
    /// frame draws to when its size or format differs, and frees them once no shapes have
    /// been drawn for a while. Without a swapchain (a minimised window) they stay as they
    /// are.
    fn update_backdrop(&mut self, wanted: bool, surface: Option<SwapchainInfo>) {
        if !self.backdrop_wanted.keeps(wanted, &self.textures) {
            if let Some(old) = self.backdrop.take() {
                old.destroy(&mut self.textures);
            }
            return;
        }
        let Some(s) = surface else {
            return;
        };
        if self
            .backdrop
            .as_ref()
            .is_some_and(|b| b.matches(s.format, s.extent))
        {
            return;
        }
        if let Some(old) = self.backdrop.take() {
            old.destroy(&mut self.textures);
        }
        if !wanted {
            return;
        }
        match backdrop::Backdrop::new(&mut self.textures, s.format, s.extent) {
            Ok(b) => {
                self.backdrop = Some(b);
                self.backdrop_failed = false;
            }
            // Glass falls back to a flat tint, and the next frame tries again: said once.
            Err(e) => {
                if !std::mem::replace(&mut self.backdrop_failed, true) {
                    eprintln!("[render] no glass backdrop: {e}");
                }
            }
        }
    }

    /// The post effects' targets, made or let go for what this frame draws: before the
    /// texture table's `begin_frame`.
    fn update_post(&mut self, wanted: &[post::Slot], surface: Option<SwapchainInfo>) {
        if wanted.is_empty() {
            if let Some(old) = self.post.take() {
                old.destroy(&mut self.textures);
            }
            return;
        }
        let Some(s) = surface else {
            return;
        };
        if self
            .post
            .as_ref()
            .is_some_and(|p| !p.matches(s.format, s.extent))
            && let Some(old) = self.post.take()
        {
            old.destroy(&mut self.textures);
        }
        let targets = self
            .post
            .get_or_insert_with(|| post::Targets::new(s.format, s.extent));
        match targets.keep_only(&mut self.textures, wanted) {
            Ok(()) => self.post_failed = false,
            // Drawn without them, and tried again the next frame: said once.
            Err(e) => {
                if !std::mem::replace(&mut self.post_failed, true) {
                    eprintln!("[render] no post effect target: {e}");
                }
            }
        }
    }

    /// Whether post effects and Glowing outlines are drawn (`--post-effects off`).
    pub fn set_post_effects(&mut self, on: bool) {
        self.post_effects = on;
    }

    /// Whether the Glowing outline's passes are kept to the tiles of the screen its
    /// shapes reach (they are unless said otherwise; the picture is the same).
    pub fn set_outline_regions(&mut self, on: bool) {
        self.outline_regions = on;
    }

    /// Development: only the first `cells` cells of each page of skins and capes are
    /// used (64 by default), so that a handful of skins is enough to take several pages.
    pub fn set_skin_page_cells(&mut self, cells: u32) {
        self.skin_page_cells = Some(cells);
        if let Some(b) = &mut self.block_entities {
            b.set_skin_page_cells(cells);
        }
    }

    /// The icons' image, while a menu over the world shows items.
    fn update_icons(&mut self, wanted: bool, surface: Option<SwapchainInfo>) {
        let kept = self.icons_wanted.keeps(wanted, &self.textures);
        let keep = match (&self.icons, surface) {
            _ if !kept => false,
            (Some(i), Some(s)) => i.matches(s.format, s.extent),
            _ => true,
        };
        if !keep && let Some(old) = self.icons.take() {
            old.destroy(&mut self.textures);
        }
        if wanted
            && self.icons.is_none()
            && let Some(s) = surface
        {
            // Without it the items are not drawn.
            self.icons = backdrop::Icons::new(&mut self.textures, s.format, s.extent).ok();
        }
    }

    /// Items a menu shows over the world, from the next frame on (none: no more), drawn
    /// over its shapes and text: on the window's pass, or, while the world is blurred
    /// behind the menu, into an image of their own laid over it. Not while the menu
    /// comes or goes.
    pub fn set_menu_items(&mut self, items: Vec<MenuItem>) {
        self.menu_icons_wanted = !items.is_empty();
        if let Some(hud) = &mut self.hud {
            hud.set_menu_items(items);
        }
    }

    /// The layer's images, as [`Self::update_backdrop`]: there for as long as a menu is
    /// over the world, so that its going needs none made.
    fn update_layer(&mut self, wanted: bool, surface: Option<SwapchainInfo>) {
        let kept = self.layer_wanted.keeps(wanted, &self.textures);
        let keep = match (&self.layer, surface) {
            _ if !kept => false,
            (Some(l), Some(s)) => l.matches(s.format, s.extent),
            _ => true,
        };
        if !keep && let Some(old) = self.layer.take() {
            old.destroy(&mut self.textures);
        }
        if wanted
            && self.layer.is_none()
            && let Some(s) = surface
        {
            // Without it the menu is there at once.
            self.layer = backdrop::Layer::new(&mut self.textures, s.format, s.extent).ok();
        }
    }

    /// Rebuilds the pipelines if the swapchain's format changed (rare: a different monitor
    /// or surface), before the frame records anything with them. Waits for earlier frames,
    /// which may still use the old pipelines. Returns whether the pipelines were rebuilt
    /// (they are then not warmed up).
    fn ensure_format(&mut self, format: vk::Format) -> Result<bool, ruthenium_gpu::Error> {
        if format == self.pipelines.format() {
            return Ok(false);
        }
        self.frames.wait_for_gpu(1)?;
        let gpu = self.frames.gpu().clone();
        let use_terrain_lightmap_lut =
            gpu.caps().device_type != vk::PhysicalDeviceType::INTEGRATED_GPU;
        let descs = pipelines::descs_for(use_terrain_lightmap_lut);
        let (pipelines, built) = if self.pipelines.all_built() {
            (
                Pipelines::build(gpu, &mut self.cache, &self.layout, &descs, format)?,
                descs.len(),
            )
        } else {
            (
                Pipelines::build_subset(
                    gpu,
                    &mut self.cache,
                    &self.layout,
                    &descs,
                    &PipelineId::STARTUP_INDICES,
                    format,
                )?,
                PipelineId::STARTUP_INDICES.len(),
            )
        };
        self.pipelines = pipelines;
        self.pipelines_created_pending =
            self.pipelines_created_pending.saturating_add(built as u32);
        Ok(true)
    }

    /// Records, submits and presents one frame: the world if one is given and its
    /// assets have arrived, else `background`; then the GUI over it. Under menus with
    /// glass shapes the world is drawn into the backdrop they sample instead of the
    /// window.
    pub fn render(
        &mut self,
        background: &Background,
        world: Option<WorldFrame<'_>>,
        gui: Option<GuiFrame<'_>>,
    ) -> Result<FrameReport, ruthenium_gpu::Error> {
        profiling::scope!("render");
        let (mut ctx, gpu_time) = self.frames.begin()?;
        self.last_frame = ctx.number;
        let number = ctx.number;
        let completed = self.frames.completed()?;
        // Destroy any replaced depth images whose last frame has finished on the GPU.
        let mut i = 0;
        while i < self.retired_depths.len() {
            if self.retired_depths[i].0 <= completed {
                let (_, old) = self.retired_depths.swap_remove(i);
                // SAFETY: `old` was last used on or before `self.retired_depths[i].0 <= completed`.
                unsafe { old.destroy_now() };
            } else {
                i += 1;
            }
        }
        // The swapchain this frame draws to, replaced first if the window changed, so that
        // everything below is chosen and recorded for its format and size.
        let mut surface = self.frames.prepare()?;
        if self.exercise_recreation && ctx.number.is_multiple_of(97) {
            self.frames.invalidate();
            surface = self.frames.prepare()?;
        }
        if let Some(s) = surface {
            self.ensure_format(s.format)?;
        }
        if world.is_some()
            || self.world.is_some()
            || self.terrain_check.is_some()
            || self.sky_check.is_some()
            || self.post_check.is_some()
        {
            let built = self.pipelines.ensure_all(&mut self.cache, &self.layout)?;
            self.pipelines_created_pending =
                self.pipelines_created_pending.saturating_add(built as u32);
        }
        // Glass samples what is behind the menus, and without a world to draw that is the
        // menu background, which is kept there: it is too slow to draw every frame.
        let veil = gui.and_then(|g| g.veil);
        let background_shows = world.as_ref().is_none_or(|w| w.covered)
            || !self.world.as_ref().is_some_and(|w| w.ready(&self.textures));
        let wants_backdrop = background_shows
            || veil.is_some()
            || gui.is_some_and(|g| g.shapes.iter().any(|s| s.glass));
        self.update_backdrop(wants_backdrop, surface);
        self.update_layer(veil.is_some(), surface);
        self.update_icons(self.menu_icons_wanted && veil.is_some(), surface);
        // The post effects asked for and whether anything glows, for which their targets
        // are made (vanilla draws neither without a level).
        let (effects, glowing) = match &world {
            Some(w) if self.post_effects => (
                self.post_requests
                    .resolve(w.frame.post_effects.iter().map(String::as_str)),
                w.frame.has_outlines,
            ),
            _ => (Vec::new(), false),
        };
        // A dialog's screen over the world blurs the world and the HUD under it (Menu
        // Background Blur, from 1): the blur chain's targets too.
        let dialog_blur = match (&world, &self.hud) {
            (Some(_), Some(hud)) => hud.dialog_blur(),
            _ => 0,
        };
        let mut asked = effects.clone();
        if dialog_blur >= 1 {
            asked.push(post::Effect::Blur);
        }
        self.update_post(&post::wanted(glowing, &asked), surface);
        // The world's work that stages uploads, before the frame's copies are recorded:
        // what changed in the level, finished meshes, new jobs.
        self.world_times = WorldTimes::default();
        let view = match (&world, surface, &mut self.world) {
            (Some(w), Some(s), Some(renderer)) => {
                let started = std::time::Instant::now();
                let mut lap = Lap::start(self.frame_parts);
                let size = [s.extent.width as f32, s.extent.height.max(1) as f32];
                let aspect = size[0] / size[1];
                let medium = renderer.medium_at(w.scene, &w.camera, w.fov_option, aspect);
                let fov_scale = medium.fov_scale(self.fov_effects * self.view_fluid_fov_share);
                let mut camera = w.camera;
                camera.fov *= fov_scale;
                let look = self.atmosphere.update(
                    w.frame,
                    w.partial_tick,
                    &camera,
                    medium,
                    w.scene,
                    w.view_distance,
                    started,
                    &self.atmosphere_options,
                );
                if let Some(clouds) = &mut self.clouds {
                    let (time, partial) = self
                        .cloud_time
                        .map_or((w.frame.game_time, w.partial_tick), |t| (t, 0.0));
                    clouds.stage(
                        &mut self.uploads,
                        self.cloud_options,
                        &look.clouds,
                        camera.position,
                        time,
                        partial,
                    );
                }
                if let Some(weather) = &mut self.weather {
                    let (game_time, partial) = self
                        .weather_time
                        .map_or((w.frame.game_time, w.partial_tick), |t| (t, 0.0));
                    let moment = weather::Moment {
                        camera: camera.position,
                        radius: self.weather_radius as i32,
                        intensity: if self.show_weather {
                            atmosphere::weather_levels(w.frame, w.partial_tick).0
                        } else {
                            0.0
                        },
                        game_time,
                        partial,
                    };
                    if moment.intensity <= 0.0 {
                        weather.clear_moment();
                    } else {
                        let (environment, stamp) = (&w.frame.environment, w.frame.terrain_stamp);
                        w.scene
                            .with_terrain(|t| weather.prepare(t, environment, stamp, moment));
                    }
                }
                lap.was(&mut self.world_times, part::STAGE_SKY);
                // The glyphs' pages, skins, mob textures and maps before the terrain: they
                // are small and seen at once, and the terrain takes all the frame's staging
                // budget for as long as it streams (seconds after a join at a far view
                // distance). Staged after it, they were refused every frame meanwhile: the
                // budget's claim for a refused upload is cleared by any larger one that goes,
                // and the terrain's meshes are larger.
                if let Some(models) = &mut self.block_entities {
                    models.stage(&mut self.textures, &mut self.uploads);
                    models.maps_stage(
                        &w.frame.maps,
                        self.map_pictures,
                        &mut self.textures,
                        &mut self.uploads,
                    );
                }
                if let Some(hud) = &mut self.hud {
                    hud.stage(&mut self.textures, &mut self.uploads);
                    let shown = (self.container_screen.as_ref())
                        .and_then(|(v, _)| ruthenium_ui::hud::shown_map(v));
                    hud.map_stage(
                        &w.frame.maps,
                        shown,
                        self.map_pictures,
                        &mut self.textures,
                        &mut self.uploads,
                    );
                }
                // A table with few slots left: what stands idle makes room for what waits.
                if self.textures.spare() < block_entity::renderer::KEPT_BACK {
                    if let Some(models) = &mut self.block_entities {
                        models.let_go_unused(&mut self.textures);
                    }
                    if let Some(hud) = &mut self.hud {
                        hud.let_go_unused(&mut self.textures);
                    }
                }
                lap.was(&mut self.world_times, part::STAGE_OTHER);
                renderer.set_environment(&w.frame.environment);
                let mut extra_animated = self
                    .block_entities
                    .as_ref()
                    .map_or(0, BlockEntityRenderer::active_block_animated)
                    | self
                        .particles
                        .as_ref()
                        .map_or(0, particles::ParticleRenderer::active_block_animated);
                if w.frame.player.screen_warp.at(w.partial_tick).0 > 0.0 {
                    let portal =
                        ruthenium_data::v26_3::registries::Block::NetherPortal.default_state();
                    extra_animated |= renderer.overlay_particle_animated(portal.id());
                }
                renderer.animate(
                    w.frame,
                    extra_animated,
                    &mut self.textures,
                    &mut self.uploads,
                );
                renderer.update_with_frame(
                    w.scene,
                    Some(w.frame),
                    &camera,
                    w.view_distance,
                    &mut self.textures,
                    &mut self.uploads,
                    look.lightmap,
                    ctx.number,
                );
                lap.was(&mut self.world_times, part::STAGE_TERRAIN);
                if let Some(sky) = &mut self.sky {
                    sky.stage(&mut self.uploads);
                }
                lap.was(&mut self.world_times, part::STAGE_OTHER);
                if let Some(p) = &mut self.particles {
                    let items = self
                        .block_entities
                        .as_ref()
                        .and_then(BlockEntityRenderer::particle_item_atlas);
                    p.prepare(
                        w.frame,
                        w.scene,
                        &renderer.particle_sources(items),
                        camera.position,
                        &self.textures,
                    );
                }
                lap.was(&mut self.world_times, part::STAGE_PARTICLES);
                self.world_times.stage_ns = started.elapsed().as_nanos() as u64;
                let front = match (&look.water, self.underwater) {
                    (Some(water), Some(texture)) if self.textures.is_ready(texture) => {
                        let quad = water_quad(water, texture, size, HAND_FOV * fov_scale);
                        Some(Front {
                            quad,
                            size,
                            fused_vignette: None,
                        })
                    }
                    _ => None,
                };
                // The view sways with the player's steps and tilts when it is hurt; the
                // hands are seen with their own field of view, and move by themselves.
                // (By the camera entity's partial tick: `bobView` reads the camera's state.)
                let bob = self.view_options.bob(
                    Affine::IDENTITY,
                    &w.frame.player.first_person,
                    w.motion_tick,
                );
                // Nausea's and a portal's warp, under the sway (`renderLevel`).
                let bob = screen_warp(
                    bob,
                    &w.frame.player.screen_warp,
                    w.partial_tick,
                    self.distortion_effects,
                );
                let hand = CameraPose {
                    fov: HAND_FOV * fov_scale,
                    ..camera
                };
                // Particles face the camera as it looks, not as its steps sway it.
                let [_, right, up] = camera.axes();
                Some(Seen {
                    view: View::moved(&camera, aspect, &bob.0),
                    hand: View::new(&hand, aspect),
                    eye: View::eye_space(hand.fov, aspect),
                    look,
                    front,
                    size,
                    particles: particles::ParticleCamera {
                        position: camera.position,
                        right,
                        up,
                        partial_tick: w.partial_tick,
                    },
                })
            }
            _ => {
                if let Some(renderer) = &mut self.world {
                    renderer.maintain_idle(&self.uploads);
                }
                None
            }
        };
        if let (Some(_), Some(s)) = (&view, surface) {
            self.ensure_depth(s.extent)?;
            if let (Some(hud), Some(params)) =
                (&mut self.hud, world.as_ref().and_then(|w| w.hud.as_ref()))
            {
                if self.hotbar_picture {
                    hud.prepare_hotbar_atlas(
                        self.frames.gpu(),
                        self.pipelines.format(),
                        [s.extent.width, s.extent.height],
                        params,
                        &mut self.textures,
                        &mut self.retired_depths,
                        self.last_frame,
                    );
                } else {
                    hud.drop_hotbar_atlas(
                        &mut self.textures,
                        &mut self.retired_depths,
                        self.last_frame,
                    );
                }
                hud.prepare_space_cache(
                    self.pipelines.format(),
                    [s.extent.width, s.extent.height],
                    &mut self.textures,
                );
            }
        }
        // A dialog during the configuration: its glyphs' pages go up without a world.
        let dialog_alone = view.is_none() && self.hud.as_ref().is_some_and(hud::Hud::dialog_shown);
        if dialog_alone {
            if let Some(models) = &mut self.block_entities {
                models.stage(&mut self.textures, &mut self.uploads);
            }
            if let Some(hud) = &mut self.hud {
                hud.stage(&mut self.textures, &mut self.uploads);
            }
        }
        if let Some(c) = &mut self.terrain_check {
            c.stage(&mut self.uploads);
        }
        if let Some(c) = &mut self.sky_check {
            c.stage(&mut self.uploads);
        }
        // SAFETY: ctx.cmd is recording frame ctx.number on the graphics queue; completed
        // was just read from the timeline; every upload destination is owned by self and
        // outlives the frame.
        unsafe {
            let zone = self.frames.zone_begin(&ctx, "uploads");
            self.uploads.record(&mut ctx, completed)?;
            self.textures
                .begin_frame(ctx.slot(), ctx.number, completed, &self.uploads);
            self.frames.zone_end(&ctx, zone);
            if let Some(c) = &mut self.check {
                let zone = self.frames.zone_begin(&ctx, "upload check");
                c.step(&mut self.uploads, &mut self.textures, &ctx, completed)?;
                self.frames.zone_end(&ctx, zone);
            }
            if let Some(c) = &mut self.stream_check {
                let zone = self.frames.zone_begin(&ctx, "stream check");
                c.step(&mut self.uploads, &mut self.textures, &ctx, completed)?;
                self.frames.zone_end(&ctx, zone);
            }
        }
        // The meshes whose copies this frame may read take their sections' places.
        if let (Some(w), Some(renderer)) = (&world, &mut self.world) {
            let started = std::time::Instant::now();
            renderer.install_ready(w.scene, &self.uploads, ctx.number);
            if let Some(sky) = &mut self.sky {
                sky.note_ready(&self.uploads);
            }
            if let Some(clouds) = &mut self.clouds {
                clouds.note_ready(&self.uploads);
                clouds.maintain(&self.uploads.completed());
            }
            if let Some(models) = &mut self.block_entities {
                models.note_ready(&self.uploads);
            }
            let spent = started.elapsed().as_nanos() as u64;
            self.world_times.stage_ns += spent;
            if self.frame_parts {
                self.world_times.parts[part::STAGE_OTHER] += spent;
            }
        }
        if dialog_alone
            && world.is_none()
            && let Some(models) = &mut self.block_entities
        {
            models.note_ready(&self.uploads);
        }
        // The world is drawn once everything its draws read has arrived.
        let covered = world.as_ref().is_some_and(|w| w.covered);
        let view = view.filter(|_| {
            !covered
                && self.depth.is_some()
                && self.world.as_ref().is_some_and(|w| w.ready(&self.textures))
        });
        let cardinal = world.as_ref().map_or(CardinalLight::Default, |w| {
            w.frame.environment.cardinal_light
        });
        if let (Some(w), Some(seen), Some(renderer), Some(marks)) =
            (&world, &view, &self.world, &mut self.marks)
        {
            let started = std::time::Instant::now();
            renderer.gather_marks(
                marks,
                w.scene,
                w.frame,
                w.camera.position,
                &seen.view,
                seen.size[0],
            );
            if let Some(style) = &self.hitbox_style {
                marks.set_extra_lines(|out| {
                    hitboxes::gather(
                        w.frame,
                        w.others_tick,
                        w.motion_tick,
                        w.camera.position,
                        block_marks::line_width(seen.size[0]),
                        style,
                        out,
                    );
                });
            } else {
                marks.set_extra_lines(|_| {});
            }
            // F3 + G's, about the section the camera's entity is in (its position as of
            // the tick, `blockPosition`).
            let borders = self.chunk_borders.then(|| {
                let at = w
                    .frame
                    .camera_entity
                    .and_then(|id| w.frame.entities.iter().find(|e| e.id == id))
                    .map_or(w.frame.player.position, |e| e.position);
                let dims = w.scene.with_terrain(|t| t.dims());
                chunk_borders::ChunkBorders::at(at, dims.min_section, dims.sections)
            });
            let forward = w.camera.axes()[0];
            marks.chunk_borders_set(|lines, on_top| {
                if let Some(b) = borders {
                    b.gather(w.camera.position, forward, lines, on_top);
                }
            });
            // The debug screen's 3D crosshair, with the HUD (`!isHudHidden`).
            let crosshair = w.hud.as_ref().filter(|_| self.debug_crosshair).map(|h| {
                let scale = ruthenium_ui::scale::GuiScale::new(
                    seen.size[0] as u32,
                    seen.size[1] as u32,
                    h.gui_scale,
                    h.force_unicode,
                );
                // (`render3dHud`: in the hands' view, which neither sways with the steps
                // nor widens with the Field of View option.)
                (forward, scale.scale, &seen.hand)
            });
            marks.debug_crosshair_set(crosshair);
            let spent = started.elapsed().as_nanos() as u64;
            self.world_times.stage_ns += spent;
            if self.frame_parts {
                self.world_times.parts[part::GATHER_MARKS] += spent;
            }
        }
        if let (Some(w), Some(seen), Some(renderer), Some(models)) =
            (&world, &view, &mut self.world, &mut self.block_entities)
        {
            let (view, look) = (&seen.view, &seen.look);
            let started = std::time::Instant::now();
            let mut lap = Lap::start(self.frame_parts);
            models.begin();
            models.portal_set_time(w.frame.game_time, w.partial_tick);
            models.set_item_world(w.frame, self.atmosphere.day, self.atmosphere.moon);
            models.set_camera_axes(w.camera.axes());
            if let Some(hud) = &mut self.hud {
                hud.begin();
            }
            // What a totem's pop holds up, unless the HUD is hidden
            // (`ScreenEffectRenderer.submit`'s `hideGui`).
            if w.hud.is_some() {
                models.gather_item_activation(
                    w.frame,
                    w.partial_tick,
                    &seen.eye,
                    seen.size,
                    renderer.block_atlas(),
                    &self.textures,
                );
            }
            if self.show_block_entities {
                renderer.gather_block_entities(
                    models,
                    self.marks.as_mut(),
                    w.scene,
                    w.frame,
                    w.partial_tick,
                    w.camera.position,
                    view,
                    &self.textures,
                );
                renderer.gather_pistons(
                    models,
                    w.scene,
                    w.frame,
                    w.partial_tick,
                    w.camera.position,
                    view,
                    &self.textures,
                );
                models.gather_beams(
                    w.frame,
                    w.partial_tick,
                    w.camera.position,
                    view,
                    w.view_distance,
                    &self.textures,
                );
            }
            lap.was(&mut self.world_times, part::GATHER_BLOCK_ENTITIES);
            let seen = PlayerView {
                camera: &w.camera,
                fov_option: w.fov_option,
                view,
                view_distance: w.view_distance,
                entity_distance: self.entity_distance,
                partial: w.unfrozen_partial_tick,
                motion: w.motion_tick,
                others: w.others_tick,
                sky_darken: look.sky_darken,
                screen: seen.size,
            };
            if self.show_players {
                renderer.gather_players(models, w.scene, w.frame, &seen, &self.textures);
            }
            lap.was(&mut self.world_times, part::GATHER_PLAYERS);
            if self.show_entities {
                renderer.gather_entities(models, w.scene, w.frame, &seen, &self.textures);
            }
            lap.was(&mut self.world_times, part::GATHER_ENTITIES);
            if self.show_hand {
                renderer.gather_hand(
                    models,
                    w.scene,
                    w.frame,
                    &seen,
                    &self.textures,
                    self.view_options,
                );
            }
            lap.was(&mut self.world_times, part::GATHER_HAND);
            if let (Some(hud), Some(params), Some(s)) = (&mut self.hud, &w.hud, surface) {
                // The light at the eyes, as the vignette takes it (only read when the
                // tick advances or the world epoch changes).
                let light = if hud.vignette_needs_light(w.frame.epoch, w.frame.ticks) {
                    w.scene
                        .with_terrain(|t| hud::EyeLight::at_eyes(t, w.frame, look.sky_darken))
                } else {
                    hud::EyeLight::default()
                };
                hud.set_gui_entities(self.show_gui_entities);
                hud.game_mode_switcher_set(self.game_mode_switcher.as_ref());
                hud.gather(
                    w.frame,
                    w.partial_tick,
                    [s.extent.width, s.extent.height],
                    params,
                    &self.key_bindings,
                    light,
                    renderer.lightmap_rgb()[255],
                    models,
                    renderer.block_atlas(),
                    &self.textures,
                    self.chat_input.as_ref(),
                    self.container_screen
                        .as_ref()
                        .map(|(v, pointer)| (&**v, *pointer)),
                );
                hud.gather_debug_screen(
                    self.debug_screen.as_ref(),
                    [s.extent.width, s.extent.height],
                    params,
                    renderer.lightmap_rgb(),
                    models,
                    &self.textures,
                );
                // The nether portal's sprite, which a portal's swirl is drawn from.
                let portal = ruthenium_data::v26_3::registries::Block::NetherPortal.default_state();
                let portal = (
                    renderer.block_atlas(),
                    renderer.overlay_particle_uv(portal.id()),
                );
                hud.gather_camera_overlays(
                    w.frame,
                    w.partial_tick,
                    [s.extent.width, s.extent.height],
                    params,
                    self.distortion_effects,
                    Some(portal),
                    &self.textures,
                );
            }
            lap.was(&mut self.world_times, part::GATHER_HUD);
            self.world_times.stage_ns += started.elapsed().as_nanos() as u64;
        } else if let (None, Some(hud), Some(models)) =
            (&view, &mut self.hud, &mut self.block_entities)
        {
            // A dialog during the configuration, with no world to draw it over.
            hud.gather_dialog_alone(models, &self.textures);
        }
        // The Glowing outline, if what glows was gathered; the post effects' chains, if
        // the world is drawn and their targets are there.
        let outline = match (&view, &self.post, &self.block_entities) {
            (Some(_), Some(p), Some(m))
                if glowing && p.has(&post::OUTLINE_CHAIN) && m.has_outlines() =>
            {
                p.get(post::Slot::Outline)
            }
            _ => None,
        };
        let chains: Vec<Vec<post::Step>> = effects.iter().map(|e| post::chain(*e)).collect();
        let blur_chain = (dialog_blur >= 1).then(|| post::menu_blur_chain(dialog_blur));
        let post_main = match (&view, &self.post) {
            (Some(_), Some(p))
                if (!chains.is_empty() || blur_chain.is_some())
                    && chains.iter().chain(&blur_chain).all(|c| p.has(c)) =>
            {
                p.get(post::Slot::Main)
            }
            _ => None,
        };
        // The world and the HUD blurred under a dialog this frame: the HUD goes into the
        // world's picture first, and the dialog's screen over the blurred picture.
        let screen_apart = post_main.is_some() && blur_chain.is_some();
        let hud_part = if screen_apart {
            hud::HudPart::Screen
        } else {
            hud::HudPart::All
        };
        let post_size = self.post.as_ref().map_or([1.0; 2], post::Targets::size);
        let mut outline_push = outline.map(|t| post::copy_push(t, post_size));
        // Where the outline is laid over the world, if not everywhere.
        let mut outline_shown: Option<Vec<[i32; 4]>> = None;
        self.frame_data.begin_frame(ctx.slot());
        // Whether the world's pass may test which terrain sections are hidden (including
        // `Testing::Look` probes), and whether it will actually pause mid-pass for
        // `run_cull_write` (`Testing::Hide`) and therefore must store depth before resuming.
        let culls = self.occlusion_ready
            && self
                .world
                .as_ref()
                .is_some_and(terrain::world::WorldRenderer::may_cull);
        let cull_writes = culls
            && self
                .world
                .as_ref()
                .is_some_and(|w| w.will_cull_write(number));
        let cull_slot = ctx.slot();
        let gpu = self.frames.gpu().clone();
        // SAFETY: the layout was made of the texture table's and the frame data's set
        // layouts (Renderer::new); both have begun this frame; self.pipelines are only
        // ever built with it.
        let mut encoder = unsafe {
            Encoder::begin(
                &gpu,
                &ctx,
                &self.layout,
                &self.textures,
                &self.frame_data,
                &self.occlusion,
            )
        };
        // Release temporary warm-up scratch resources once their frame has completed.
        if self.warm_up_frame != 0 && completed >= self.warm_up_frame && self.pipelines.warmed_up()
        {
            // SAFETY: `completed >= self.warm_up_frame` proves the GPU finished using them.
            unsafe { self.pipelines.release_warm_up() };
            self.warm_up_frame = 0;
        }
        // First frame (and after a rebuild): draw once with every pipeline.
        if !self.pipelines.warmed_up() {
            let zone = self.frames.zone_begin(&ctx, "warm-up");
            encoder.warm_up(&mut self.pipelines)?;
            self.frames.zone_end(&ctx, zone);
            self.warm_up_frame = ctx.number;
        }
        // Sync lightmap RGB once per frame (used by both hotbar atlas and world models).
        if let (Some(models), Some(world)) = (&mut self.block_entities, &self.world) {
            models.set_lightmap_rgb(world.lightmap_rgb());
            if let Some(hud) = &mut self.hud {
                hud.bake_hotbar_atlas(
                    &mut encoder,
                    &self.pipelines,
                    &self.textures,
                    &mut self.frame_data,
                    models,
                    world.shared(),
                );
                hud.bake_space_cache(
                    &mut encoder,
                    &self.pipelines,
                    &self.textures,
                    &mut self.frame_data,
                );
            }
        }
        // The shapes of what glows and the outline's chain, then the world into the post
        // effects' picture and their chains, in the order asked for: before the passes
        // that lay them over the world, or show them.
        if let (Some(_), Some(seen), Some(world), Some(models), Some(p)) = (
            outline,
            &view,
            &self.world,
            &mut self.block_entities,
            &self.post,
        ) && let Some((lightmap, indices)) = world.shared()
            && let Some(shapes) = p.get(post::OUTLINE_SHAPES)
        {
            use block_entity::renderer::OutlineRegion;
            let region = models.outline_region(
                &seen.view,
                [post_size[0] as u32, post_size[1] as u32],
                self.outline_regions,
            );
            if region == OutlineRegion::Nothing {
                // What glows is out of view: nothing to draw, nothing to lay over.
                outline_push = None;
            } else {
                let zone = self.frames.zone_begin(&ctx, "outline");
                let worked = match &region {
                    OutlineRegion::Tiles { worked, .. } => Some(worked.as_slice()),
                    _ => None,
                };
                let mut pass = match worked {
                    None => encoder.texture_pass_cleared(
                        &self.pipelines,
                        &self.textures,
                        shapes,
                        [0.0; 4],
                    ),
                    // Only where the chain reads: the rest of the target is not read
                    // into anything shown.
                    Some(rects) => {
                        let mut pass =
                            encoder.texture_pass(&self.pipelines, &self.textures, shapes);
                        for &rect in rects {
                            pass.clear_color_rect(rect, [0.0; 4]);
                        }
                        pass
                    }
                };
                // SAFETY: the world is ready (`view`), and with it what it shares; this
                // frame's uploads are recorded.
                unsafe {
                    models.draw_outlines(
                        &mut pass,
                        &mut self.frame_data,
                        &seen.view,
                        lightmap,
                        indices,
                    )
                };
                pass.finish();
                p.record_within(
                    &mut encoder,
                    &self.pipelines,
                    &self.textures,
                    &post::outline_steps(),
                    worked,
                );
                self.frames.zone_end(&ctx, zone);
                if let OutlineRegion::Tiles { shown, .. } = region {
                    outline_shown = Some(shown);
                }
            }
        }
        let outline_over = outline_push
            .as_ref()
            .map(|push| (push, outline_shown.as_deref()));
        let mut post_copy = None;
        if let (Some(main), Some(seen), Some(renderer), Some(depth)) =
            (post_main, &view, &mut self.world, &self.depth)
        {
            let zone = self.frames.zone_begin(&ctx, "post effects");
            let mut pass = encoder.texture_pass_with_depth(
                &self.pipelines,
                &self.textures,
                main,
                depth,
                clear_colour(&seen.look),
                cull_writes,
            );
            // SAFETY: as the world's other passes below.
            unsafe {
                draw_world(
                    renderer,
                    self.sky.as_mut(),
                    self.sky_order,
                    &mut pass,
                    &mut self.frame_data,
                    &self.textures,
                    &seen.view,
                    &seen.look,
                    seen.front,
                    self.block_entities.as_mut().map(|m| (m, cardinal)),
                    self.marks.as_mut(),
                    self.show_hand.then_some(&seen.hand),
                    seen.size,
                    Overhead {
                        clouds: self.clouds.as_mut(),
                        cloud_fog_end: seen.look.cloud_fog_end,
                        frame: number,
                        weather: self.weather.as_mut(),
                        particles: self.particles.as_mut().map(|p| (p, seen.particles)),
                    },
                    outline_over,
                    &mut Probe {
                        on: self.frame_parts,
                        frames: &mut self.frames,
                        ctx: &ctx,
                        times: &mut self.world_times,
                    },
                    false,
                    culls.then_some(terrain::world::Cull {
                        occlusion: &self.occlusion,
                        slot: cull_slot,
                        frame: number,
                    }),
                );
            }
            pass.finish();
            if let Some(p) = &self.post {
                for chain in &chains {
                    p.record(&mut encoder, &self.pipelines, &self.textures, chain);
                }
            }
            post_copy = Some(post::copy_push(main, post_size));
            // Under a dialog: the HUD over the world's picture, and both blurred
            // (`GuiRenderer`'s "GUI before blur", then `processBlurEffect`); the screen
            // goes over them in the window's pass.
            if screen_apart
                && let (Some(steps), Some(p)) = (&blur_chain, &self.post)
                && let Some(swap) = p.get(post::Slot::Swap)
            {
                let mut pass = encoder.texture_pass_with_depth(
                    &self.pipelines,
                    &self.textures,
                    swap,
                    depth,
                    [0.0; 4],
                    false,
                );
                let copy = post::copy_push(main, post_size);
                // SAFETY: as the window's pass, where the same is drawn over the world's
                // picture; the targets are the window's size and format.
                unsafe {
                    pass.draw(PipelineId::PostOverWorld.index(), &copy, 3, 1);
                    if let (Some(hud), Some(models)) = (&mut self.hud, &mut self.block_entities) {
                        hud.draw(
                            &mut pass,
                            &mut self.frame_data,
                            seen.size,
                            models,
                            renderer.shared(),
                            hud::HudPart::UnderScreen,
                            false,
                        );
                    }
                }
                pass.finish();
                p.record(&mut encoder, &self.pipelines, &self.textures, steps);
                post_copy = Some(post::copy_push(swap, post_size));
            }
            self.frames.zone_end(&ctx, zone);
        }
        // Off-screen passes, before the late acquire: the backdrop for this swapchain's
        // size and format. It stays drawn if the acquire then gives no image.
        let mut world_in_backdrop = false;
        let backdrop = match (&mut self.backdrop, surface) {
            (Some(b), Some(s)) if wants_backdrop && b.matches(s.format, s.extent) => {
                let zone = self.frames.zone_begin(&ctx, "backdrop");
                // Its images were created before this frame's begin_frame, and the
                // pipelines are for this format.
                match (&view, &mut self.world, &self.depth) {
                    // The world is what is behind the menu: drawn into the backdrop's
                    // full-size image, then blurred like any background.
                    (Some(seen), Some(renderer), Some(depth)) => {
                        let mut pass = encoder.texture_pass_with_depth(
                            &self.pipelines,
                            &self.textures,
                            b.scene(),
                            depth,
                            clear_colour(&seen.look),
                            post_copy.is_none() && cull_writes,
                        );
                        // SAFETY: `view` is only kept once the world is ready, and this
                        // frame's uploads are recorded and its meshes installed.
                        unsafe {
                            // The world, or the picture of it the post effects made.
                            if let Some(push) = &post_copy {
                                pass.draw(PipelineId::PostOverWorld.index(), push, 3, 1);
                            } else {
                                draw_world(
                                    renderer,
                                    self.sky.as_mut(),
                                    self.sky_order,
                                    &mut pass,
                                    &mut self.frame_data,
                                    &self.textures,
                                    &seen.view,
                                    &seen.look,
                                    seen.front,
                                    self.block_entities.as_mut().map(|m| (m, cardinal)),
                                    self.marks.as_mut(),
                                    self.show_hand.then_some(&seen.hand),
                                    seen.size,
                                    Overhead {
                                        clouds: self.clouds.as_mut(),
                                        cloud_fog_end: seen.look.cloud_fog_end,
                                        frame: number,
                                        weather: self.weather.as_mut(),
                                        particles: self
                                            .particles
                                            .as_mut()
                                            .map(|p| (p, seen.particles)),
                                    },
                                    outline_over,
                                    &mut Probe {
                                        on: self.frame_parts,
                                        frames: &mut self.frames,
                                        ctx: &ctx,
                                        times: &mut self.world_times,
                                    },
                                    false,
                                    culls.then_some(terrain::world::Cull {
                                        occlusion: &self.occlusion,
                                        slot: cull_slot,
                                        frame: number,
                                    }),
                                );
                            }
                            // The HUD stays under a menu, and is blurred with the world.
                            if let (Some(hud), Some(models)) =
                                (&mut self.hud, &mut self.block_entities)
                            {
                                hud.draw(
                                    &mut pass,
                                    &mut self.frame_data,
                                    seen.size,
                                    models,
                                    renderer.shared(),
                                    hud_part,
                                    false,
                                );
                            }
                        }
                        pass.finish();
                        let glass = gui
                            .as_ref()
                            .map(|g| backdrop::glass_bounds(g.shapes, s.extent));
                        b.blur(&mut encoder, &self.pipelines, &self.textures, glass);
                        world_in_backdrop = true;
                    }
                    _ => b.record(
                        &mut encoder,
                        &self.pipelines,
                        &self.textures,
                        background,
                        self.stars,
                    ),
                }
                self.frames.zone_end(&ctx, zone);
                Some(b.textures())
            }
            _ => None,
        };
        // A menu that comes or goes over the world: drawn apart, and blurred.
        let layer = match (&self.layer, veil, surface, gui) {
            (Some(l), Some(v), Some(s), Some(g))
                if v.wants_layer() && backdrop.is_some() && l.matches(s.format, s.extent) =>
            {
                let zone = self.frames.zone_begin(&ctx, "menu layer");
                let size = [s.extent.width as f32, s.extent.height as f32];
                let mut pass = encoder.texture_pass_cleared(
                    &self.pipelines,
                    &self.textures,
                    l.full(),
                    [0.0; 4],
                );
                // SAFETY: as the window's pass below, where the same is drawn.
                unsafe { draw_gui(&mut pass, &mut self.frame_data, &g, size, backdrop, false) };
                pass.finish();
                l.blur(&mut encoder, &self.pipelines, &self.textures, v.menu_blur);
                self.frames.zone_end(&ctx, zone);
                Some(l.push(&v))
            }
            _ => None,
        };
        // The items a menu shows, over nothing, when the window's pass has no depth.
        let icons = match (&self.icons, surface, &self.depth, &self.world) {
            (Some(icons), Some(s), Some(depth), Some(world))
                if world_in_backdrop
                    && layer.is_none()
                    && depth.extent() == s.extent
                    && icons.matches(s.format, s.extent)
                    && self.hud.as_ref().is_some_and(hud::Hud::has_menu_items) =>
            {
                let zone = self.frames.zone_begin(&ctx, "menu items");
                let size = [s.extent.width as f32, s.extent.height as f32];
                let mut pass = encoder.texture_pass_with_depth(
                    &self.pipelines,
                    &self.textures,
                    icons.id(),
                    depth,
                    [0.0; 4],
                    false,
                );
                if let (Some(hud), Some(models)) = (&mut self.hud, &mut self.block_entities) {
                    // SAFETY: the world is ready (it was drawn into the backdrop this
                    // frame), so are the items' textures and buffers it shares.
                    unsafe {
                        hud.draw_menu_items(
                            &mut pass,
                            &mut self.frame_data,
                            size,
                            models,
                            world.shared(),
                        );
                    }
                }
                pass.finish();
                self.frames.zone_end(&ctx, zone);
                Some(icons.push())
            }
            _ => None,
        };
        if let Some(c) = &mut self.colour_check {
            let zone = self.frames.zone_begin(&ctx, "colour check");
            c.step(
                &mut encoder,
                completed,
                &self.textures,
                &mut self.frame_data,
                &self.pipelines,
            )?;
            self.frames.zone_end(&ctx, zone);
        }
        // The terrain check draws as the terrain is asked to be drawn, where the GPU can.
        let indirect_check = self.terrain_draws == TerrainDraws::Indirect && {
            let o = gpu.caps().optional;
            o.multi_draw_indirect && o.draw_indirect_first_instance
        };
        if let Some(c) = &mut self.terrain_check {
            let zone = self.frames.zone_begin(&ctx, "terrain check");
            c.step(
                &mut encoder,
                completed,
                ctx.number,
                &self.textures,
                &self.uploads,
                &mut self.frame_data,
                &self.pipelines,
                indirect_check,
            )?;
            self.frames.zone_end(&ctx, zone);
        }
        if let Some(c) = &mut self.sky_check {
            let zone = self.frames.zone_begin(&ctx, "sky check");
            c.step(
                &mut encoder,
                completed,
                ctx.number,
                &self.uploads,
                &mut self.frame_data,
                &self.pipelines,
            )?;
            self.frames.zone_end(&ctx, zone);
        }
        if let Some(c) = &mut self.post_check {
            let zone = self.frames.zone_begin(&ctx, "post check");
            c.step(
                &mut encoder,
                completed,
                ctx.number,
                &self.textures,
                &self.pipelines,
            )?;
            self.frames.zone_end(&ctx, zone);
        }
        if let Some(c) = &mut self.table_check {
            let zone = self.frames.zone_begin(&ctx, "table check");
            c.step(
                &mut encoder,
                completed,
                &mut self.textures,
                &mut self.uploads,
                &mut self.frame_data,
                &self.pipelines,
            )?;
            self.frames.zone_end(&ctx, zone);
        }
        let target = self.frames.acquire(&ctx)?;
        if let Some(t) = target {
            // The image is from the swapchain prepared above.
            debug_assert_eq!(t.format, self.pipelines.format());
            debug_assert_eq!(Some(t.extent), surface.map(|s| s.extent));
            if wants_backdrop && backdrop.is_none() {
                self.glass_fallbacks += 1;
            }
            let zone = self.frames.zone_begin(&ctx, "window pass");
            // What every GUI pipeline's push constants start with: the target's size.
            let mut screen = [0u8; 8];
            screen[0..4].copy_from_slice(&(t.extent.width as f32).to_ne_bytes());
            screen[4..8].copy_from_slice(&(t.extent.height as f32).to_ne_bytes());
            // A screenshot someone asked for is of the frame as it is, without the colour
            // check's patches.
            let wanted_shot = self.screenshot_requested && self.screenshot.is_none();
            let mut checked = false;
            // The world goes straight into the window unless it went into the backdrop:
            // then the window's pass has a depth attachment, and what is drawn over the
            // world uses the pipelines built for one.
            let in_window = match (&view, &self.depth) {
                (Some(seen), Some(depth)) if !world_in_backdrop => Some((seen, depth)),
                _ => None,
            };
            let over = |id: PipelineId| {
                if in_window.is_some() {
                    id.over_world().index()
                } else {
                    id.index()
                }
            };
            // A probe's frame: the terrain alone, its depths kept.
            let probing = self.occlusion_probe_requested
                && self.occlusion_probe.is_none()
                && in_window.is_some()
                && self.world.is_some()
                && post_copy.is_none();
            let mut pass = match in_window {
                Some((seen, depth)) => encoder.window_pass_with_depth(
                    &self.pipelines,
                    &t,
                    depth,
                    clear_colour(&seen.look),
                    probing || (post_copy.is_none() && cull_writes),
                ),
                None => encoder.window_pass(&self.pipelines, &t),
            };
            // SAFETY (every draw of the pass): each block of push constants is laid out
            // as its pipeline's shaders declare it; the elements it points at were
            // written into the frame's data just before; texture indices are ones this
            // renderer's table handed out (the starfield, the backdrop's images, the
            // GUI's textures, the colour check's), and none is the window. The world is
            // drawn only once it is ready, after this frame's uploads were recorded and
            // its meshes installed.
            unsafe {
                // The world, or a background that covers every pixel (so the old
                // contents are never loaded); with a backdrop, that is already drawn:
                // copy it.
                match (in_window, &mut self.world, backdrop) {
                    (Some((seen, _)), Some(renderer), _) => {
                        let started = std::time::Instant::now();
                        let mut skip_vignette = false;
                        // The world, or the picture of it the post effects made.
                        if let Some(push) = &post_copy {
                            pass.draw(PipelineId::PostOverWorld.index(), push, 3, 1);
                        } else {
                            let mut front = seen.front;
                            if let Some(f) = &mut front
                                && !probing
                                && hud_part != hud::HudPart::Screen
                                && outline_push.is_none()
                                && !self.marks.as_ref().is_some_and(|m| m.has_last())
                                && f.quad.rect[0] <= 0.0
                                && f.quad.rect[1] <= 0.0
                                && f.quad.rect[2] >= f.size[0]
                                && f.quad.rect[3] >= f.size[1]
                                && let Some(vig) =
                                    self.hud.as_ref().and_then(|h| h.vignette_fused())
                            {
                                f.fused_vignette = Some(vig);
                                skip_vignette = true;
                            }
                            draw_world(
                                renderer,
                                self.sky.as_mut(),
                                self.sky_order,
                                &mut pass,
                                &mut self.frame_data,
                                &self.textures,
                                &seen.view,
                                &seen.look,
                                front,
                                self.block_entities.as_mut().map(|m| (m, cardinal)),
                                self.marks.as_mut(),
                                self.show_hand.then_some(&seen.hand),
                                seen.size,
                                Overhead {
                                    clouds: self.clouds.as_mut(),
                                    cloud_fog_end: seen.look.cloud_fog_end,
                                    frame: number,
                                    weather: self.weather.as_mut(),
                                    particles: self.particles.as_mut().map(|p| (p, seen.particles)),
                                },
                                outline_over,
                                &mut Probe {
                                    on: self.frame_parts,
                                    frames: &mut self.frames,
                                    ctx: &ctx,
                                    times: &mut self.world_times,
                                },
                                probing,
                                culls.then_some(terrain::world::Cull {
                                    occlusion: &self.occlusion,
                                    slot: cull_slot,
                                    frame: number,
                                }),
                            );
                        }
                        // The HUD, over the world and the hands.
                        if let (Some(hud), Some(models), false) =
                            (&mut self.hud, &mut self.block_entities, probing)
                        {
                            let mut probe = Probe {
                                on: self.frame_parts,
                                frames: &mut self.frames,
                                ctx: &ctx,
                                times: &mut self.world_times,
                            };
                            let begun = probe.begin(part::DRAW_HUD);
                            hud.draw(
                                &mut pass,
                                &mut self.frame_data,
                                seen.size,
                                models,
                                renderer.shared(),
                                hud_part,
                                skip_vignette,
                            );
                            probe.end(part::DRAW_HUD, begun);
                        }
                        self.world_times.draw_ns = started.elapsed().as_nanos() as u64;
                    }
                    (_, _, Some(_)) => {
                        if let Some(b) = &self.backdrop {
                            let push = b.copy_push(veil.as_ref().filter(|_| world_in_backdrop));
                            // The world's blur is slow on an integrated GPU: not where a
                            // menu's window, sure to be drawn below, hides all of it.
                            let room = self.frame_data.capacity() - self.frame_data.used();
                            let hidden = gui
                                .filter(|g| {
                                    world_in_backdrop && layer.is_none() && g.shapes_fit(room)
                                })
                                .and_then(|g| backdrop::hidden_by_glass(g.shapes));
                            for rect in backdrop::around(hidden.unwrap_or_default(), t.extent) {
                                if pass.set_scissor(rect) {
                                    pass.draw(PipelineId::Blur.index(), &push, 3, 1);
                                }
                            }
                            pass.reset_scissor();
                        }
                        if let Some(hud) = &mut self.hud {
                            let size = [t.extent.width as f32, t.extent.height as f32];
                            hud.draw_dialog_alone(&mut pass, &mut self.frame_data, size);
                        }
                    }
                    _ => {
                        pass.draw(
                            PipelineId::Background.index(),
                            &background.push_constants(self.stars, BackgroundPart::Whole),
                            3,
                            1,
                        );
                        if let Some(hud) = &mut self.hud {
                            let size = [t.extent.width as f32, t.extent.height as f32];
                            hud.draw_dialog_alone(&mut pass, &mut self.frame_data, size);
                        }
                    }
                }
                match layer {
                    Some(push) => pass.draw(PipelineId::Layer.index(), &push, 3, 1),
                    None => {
                        if let Some(g) = &gui {
                            let size = [t.extent.width as f32, t.extent.height as f32];
                            draw_gui(
                                &mut pass,
                                &mut self.frame_data,
                                g,
                                size,
                                backdrop,
                                in_window.is_some(),
                            );
                        }
                        // A menu's items over it: drawn here where the pass has a
                        // depth attachment, else laid over from their own image.
                        let size = [t.extent.width as f32, t.extent.height as f32];
                        match (&icons, in_window) {
                            (Some(push), None) => {
                                pass.draw(PipelineId::Layer.index(), push, 3, 1);
                            }
                            (_, Some(_)) => {
                                if let (Some(hud), Some(models), Some(world)) =
                                    (&mut self.hud, &mut self.block_entities, &self.world)
                                {
                                    hud.draw_menu_items(
                                        &mut pass,
                                        &mut self.frame_data,
                                        size,
                                        models,
                                        world.shared(),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let rects = self.overlay.build(t.extent.width, t.extent.height);
                if let Some((first, bytes)) = self
                    .frame_data
                    .alloc(rects.len() as u32, overlay::RECT_BYTES)
                    && !rects.is_empty()
                {
                    overlay::write_rects(rects, bytes);
                    let mut push = [0u8; 12];
                    push[0..8].copy_from_slice(&screen);
                    push[8..12].copy_from_slice(&first.to_ne_bytes());
                    pass.draw(over(PipelineId::Overlay), &push, 6, rects.len() as u32);
                }
                // The colour check's patches, over everything else in the window's top
                // left corner.
                if let Some(c) = &self.colour_check
                    && !wanted_shot
                    && c.wants_window(&self.textures, ctx.number)
                    && t.extent.width >= colour_check::WIDTH
                    && t.extent.height >= colour_check::HEIGHT
                    && let Some((first, bytes)) = self.frame_data.alloc(2, gui::QUAD_BYTES)
                {
                    gui::write_quads(&c.quads(), bytes);
                    let push = check_pass::pixel_quads_push(t.extent.width, t.extent.height, first);
                    pass.draw(over(PipelineId::Gui), &push, 6, 2);
                    checked = true;
                }
            }
            // Ready to present, after a copy of it if one is wanted.
            let shot = if let (true, false, Some((seen, depth))) = (probing, checked, in_window) {
                if let (Some(depths), Some(world)) =
                    (pass.finish_with_depths(depth)?, &mut self.world)
                {
                    let tested = world.keep_results(cull_slot);
                    self.occlusion_probe =
                        Some((depths, seen.view, world.drawn_sections(), tested));
                }
                self.occlusion_probe_requested = false;
                None
            } else if wanted_shot || checked {
                pass.finish_captured()?
            } else {
                pass.finish();
                None
            };
            match (shot, &mut self.colour_check) {
                (Some(s), Some(c)) if checked => c.window_recorded(s),
                (Some(s), _) => {
                    self.screenshot_of = Some((ctx.number, t.generation, t.first));
                    self.screenshot = Some(s);
                    self.screenshot_requested = false;
                }
                (None, Some(c)) if checked => c.window_unreadable(),
                (None, _) => {}
            }
            self.frames.zone_end(&ctx, zone);
        }
        let frame = ctx.number;
        let presented = self.frames.submit(ctx, target)?;
        let gpu_allocs = self.frames.gpu().total_allocations();
        let gpu_allocations = gpu_allocs.saturating_sub(self.prev_gpu_allocations) as u32;
        self.prev_gpu_allocations = gpu_allocs;
        let upload_bytes = self.uploads.stats().gpu_copy_bytes;
        let staged_bytes = upload_bytes.saturating_sub(self.prev_upload_copy_bytes);
        self.prev_upload_copy_bytes = upload_bytes;
        let (
            meshes_accepted,
            direct_bytes,
            visibility_invalidations,
            translucent_resorts,
            pool_pages_added,
        ) = if let Some(w) = &self.world {
            let cur = w.diagnostic_counters();
            let prev = self.prev_world_counters.unwrap_or((0, 0, 0, 0, 0));
            self.prev_world_counters = Some(cur);
            (
                cur.0.saturating_sub(prev.0) as u32,
                cur.1.saturating_sub(prev.1),
                cur.2.saturating_sub(prev.2) as u32,
                cur.3.saturating_sub(prev.3) as u32,
                cur.4.saturating_sub(prev.4) as u32,
            )
        } else {
            self.prev_world_counters = None;
            (0, 0, 0, 0, 0)
        };
        let model_instances = if view.is_some() || dialog_alone {
            self.block_entities.as_ref().map_or(0, |m| {
                let s = m.stats();
                s.parts + s.hand_parts + s.gui_parts
            })
        } else {
            0
        };
        let pipelines_created = std::mem::take(&mut self.pipelines_created_pending);
        self.frame_diagnostics = FrameDiagnostics {
            meshes_accepted,
            bytes_uploaded: staged_bytes + direct_bytes,
            visibility_invalidations,
            translucent_resorts,
            model_instances,
            gpu_allocations,
            pool_pages_added,
            pipelines_created,
        };
        Ok(FrameReport {
            frame,
            presented,
            gpu_time,
        })
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // The meshing threads write into the upload ring's staging memory: they end
        // before any field goes.
        if let Some(w) = &mut self.world {
            w.stop_workers();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_menus_images_outlast_it_for_a_while() {
        let start = std::time::Instant::now();
        let at = |seconds| start + std::time::Duration::from_secs(seconds);
        let mut images = super::LastWanted::default();
        // Never wanted: none are made.
        assert!(!images.keeps_at(false, false, at(0)));
        assert!(images.keeps_at(true, false, at(1)));
        assert!(images.keeps_at(false, false, at(10)));
        // Wanted again meanwhile, they are kept from then on.
        assert!(images.keeps_at(true, false, at(10)));
        assert!(images.keeps_at(false, false, at(19)));
        assert!(!images.keeps_at(false, false, at(20)));
        // Short of slots, only those that are wanted.
        assert!(images.keeps_at(true, true, at(21)));
        assert!(!images.keeps_at(false, true, at(21)));
    }

    /// Vanilla's warp of the view (`GameRenderer.renderLevel`, run through JOML by a
    /// private generator): by intensity and angle in degrees, the matrix's rows.
    const WARP_GOLDEN: &[(f32, f32, [[f32; 4]; 3])] = &[
        (
            0.0125,
            0.0,
            [
                [1.0010635, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        ),
        (
            0.25,
            7.0,
            [
                [1.0455484, 0.0039546136, -0.0039546117, 0.0],
                [0.003954606, 1.0003433, -3.4333742E-4, 0.0],
                [-0.0039546043, -3.4333742E-4, 1.0003433, 0.0],
            ],
        ),
        (
            0.5,
            45.0,
            [
                [1.0751528, 0.053141028, -0.053141028, 0.0],
                [0.053140998, 1.0375763, -0.037576348, 0.0],
                [-0.053140998, -0.037576348, 1.0375763, 0.0],
            ],
        ),
        (
            1.0,
            90.0,
            [
                [0.99999994, 0.0, 0.0, 0.0],
                [0.0, 1.2944354, -0.29443553, 0.0],
                [0.0, -0.29443553, 1.2944354, 0.0],
            ],
        ),
        (
            1.0,
            200.0,
            [
                [1.519986, 0.13382669, -0.13382667, 0.0],
                [0.13382669, 1.0344423, -0.034442537, 0.0],
                [-0.13382667, -0.034442537, 1.0344423, 0.0],
            ],
        ),
        (
            0.75,
            1234.5,
            [
                [1.2644366, -0.089187324, 0.08918733, 0.0],
                [-0.089187354, 1.0300803, -0.03008068, 0.0],
                [0.08918736, -0.03008068, 1.0300803, 0.0],
            ],
        ),
        (
            0.36,
            -30.0,
            [
                [1.0632346, -0.025815465, 0.025815457, 0.0],
                [-0.025815465, 1.010539, -0.010539118, 0.0],
                [0.025815457, -0.010539118, 1.010539, 0.0],
            ],
        ),
        (
            0.0625,
            3600.25,
            [
                [1.0065935, 2.0341291E-5, -2.034125E-5, 0.0],
                [2.0341524E-5, 1.0, -4.344929E-8, 0.0],
                [-2.0341482E-5, -4.344929E-8, 1.0, 0.0],
            ],
        ),
    ];

    /// Nausea's and a portal's warp is vanilla's matrix: the stronger of the two, by the
    /// square of Distortion Effects; nothing with neither or the option off.
    #[test]
    fn the_screen_warp_is_vanillas() {
        use ruthenium_sim::effect::{Blend, ScreenWarp, Spinning};
        let warp = |portal: f32, nausea: f32, angle: f32| ScreenWarp {
            portal: [portal; 2],
            nausea: (nausea > 0.0).then_some(Blend {
                previous: nausea,
                factor: nausea,
            }),
            spinning: Spinning {
                time: angle,
                speed: 0.0,
            },
        };
        let near = |a: Affine, b: &[[f32; 4]; 3], case: &str| {
            for (r, row) in b.iter().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    assert!((a.0[r][c] - v).abs() < 2e-6, "{case}: {:?} vs {b:?}", a.0);
                }
            }
        };
        for &(intensity, angle, m) in WARP_GOLDEN {
            near(
                screen_warp(Affine::IDENTITY, &warp(intensity, 0.0, angle), 0.0, 1.0),
                &m,
                "portal",
            );
            near(
                screen_warp(Affine::IDENTITY, &warp(0.0, intensity, angle), 0.5, 1.0),
                &m,
                "nausea",
            );
            // The stronger counts; the option scales by its square.
            near(
                screen_warp(
                    Affine::IDENTITY,
                    &warp(intensity, intensity / 3.0, angle),
                    0.0,
                    1.0,
                ),
                &m,
                "both",
            );
            near(
                screen_warp(
                    Affine::IDENTITY,
                    &warp(intensity * 4.0, 0.0, angle),
                    0.0,
                    0.5,
                ),
                &m,
                "half",
            );
        }
        assert_eq!(
            screen_warp(Affine::IDENTITY, &warp(0.0, 0.0, 30.0), 0.0, 1.0),
            Affine::IDENTITY
        );
        assert_eq!(
            screen_warp(Affine::IDENTITY, &warp(1.0, 1.0, 30.0), 0.0, 0.0),
            Affine::IDENTITY
        );
    }
    use super::*;

    #[test]
    fn the_picture_of_water_is_half_a_block_away() {
        let overlay = WaterOverlay {
            colour: 0x19FF_FFFF,
            offset: [0.25, -0.5],
        };
        // With 90 degrees the target's height spans one block half a block away: the
        // quad, two blocks wide, is twice as high, whatever the target's width.
        let quad = water_quad(&overlay, TextureId::MISSING, [1600.0, 900.0], 90.0);
        for (a, b) in quad.rect.iter().zip([-100.0, -450.0, 1700.0, 1350.0]) {
            assert!((a - b).abs() < 1e-2, "{a} {b}");
        }
        assert_eq!(quad.uv, [4.25, -0.5, 0.25, 3.5]);
        assert_eq!(quad.color, 0x19FF_FFFF);
        // A narrower view takes it nearer.
        let near = water_quad(&overlay, TextureId::MISSING, [1600.0, 900.0], 60.0);
        assert!(near.rect[1] < quad.rect[1] && near.rect[3] > quad.rect[3]);
    }
}
