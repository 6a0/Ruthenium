//! The world's terrain on the GPU: meshing jobs on worker threads, their vertices in
//! pooled buffer pages, and the draws of a frame.
//!
//! A section's way to the screen:
//! 1. The [`Tracker`] hands out a job for a dirty section, pinned as the level is.
//! 2. A worker meshes it into ordinary memory and sends the result back.
//! 3. The render thread, which owns the upload ring, reserves a slice of worker staging
//!    of the result's size; a worker copies the vertices into it (the render thread
//!    copies no mesh bytes itself).
//! 4. Once written, a range of a buffer page is allocated and the copy from the slice
//!    to it is recorded: on the copy queue, or into the next frame for the player's own
//!    changes.
//! 5. When the copy can be read, and the level still is what the mesh was made from,
//!    the mesh replaces the section's old one, which is drawn until then and retired
//!    after the frames that drew it.
//!
//! A mesh's translucent quads are drawn after everything else, the farthest section
//! first and each section's quads farthest first, through indices of the section's own.
//! The worker that meshes a section sorts them for where the camera then is, and those
//! indices travel behind the vertices in the same range. When the camera has moved
//! enough ([`super::sort::needs_sort`]) a worker sorts the kept centres again; the new
//! indices go into a range of their own in the frame they come back in, and the draw
//! switches to them once that frame may read them.
//!
//! Every stage is bounded: jobs out at once, results waiting for staging, slices
//! reserved, and the pool's budget.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ruthenium_assets::AtlasAnimations;
use ruthenium_assets::animation::{Piece, Upload};
use ruthenium_gpu::{
    BufferPool, CULL_PUSH_BYTES, DRAW_COMMAND_BYTES, Error, FrameData, Gpu, ImageRegion,
    MAX_INDIRECT_DRAWS, Occlusion, Pass, PoolConfig, PoolError, PoolStats, RangeHandle,
    Reservation, ReservationState, StagingWriter, TextureDesc, TextureId, TextureTable,
    UploadError, UploadPhase, UploadRing, UploadTicket, Urgency, Users, vk,
};
use ruthenium_shaders::interface::{CULL_BOX, SECTION, WORLD, WORLD_MATRIX};
use ruthenium_sim::environment::Environment;
use ruthenium_sim::scene::{Frame, Scene, SectionKey, Stamp};

use super::camera::{CameraPose, View};
use super::facing::{self, Facings};
use super::lightmap::{self, LightmapInputs};
use super::medium;
use super::mesher::{MeshOptions, Mesher, SectionMesh};
use super::sort::{self, PointOfView, Sorter};
use super::table::BlockTable;
use super::tint::{BiomeTints, ColourMaps, MAX_BLEND_RADIUS};
use super::tracker::{Job, Since, Tracker, TrackerStats};
use super::visibility::{Batch, Camera, Connectivity, Visibility};
use crate::atmosphere::{Fog, Medium};
use crate::block_entity::renderer::{
    BlockEntityRenderer, FAR_SQ, MIN_VISIBILITY, PlayerView, SectionEntities, reaches_far,
};
use crate::pipelines::PipelineId;
use crate::terrain_vertex::VERTEX_BYTES;

/// Quads one indexed draw can address with 16-bit indices (four vertices each).
pub(crate) const QUADS_PER_DRAW: u32 = 1 << 14;
/// Bytes of the shared quad index buffer: six indices for each of those quads.
const INDEX_BYTES: u64 = QUADS_PER_DRAW as u64 * 6 * 2;
/// Bytes of the 8-vertex occlusion-cull cube index buffer appended after `quad_indices()`
/// (36 `u16` indices = 72 B, padded to 80 B for 16-byte alignment).
const CUBE_INDEX_BYTES: u64 = 80;

/// Buffer pages for vertices: 16 MiB cuts live terrain pages in half (e.g. 14 → 7 in
/// `fly`, 10 → 5 in `base`) for longer MDI runs and half as many vertex buffer binds.
const PAGE_BYTES: u64 = 16 << 20;
/// Separate smaller pages for re-sorted translucent index buffers (`Translucent::own`) so
/// frequent 1–16 KiB sort churn never fragments the 8 MiB vertex mesh pages.
const SORT_PAGE_BYTES: u64 = 2 << 20;
const SORT_POOL_BUDGET: u64 = 16 << 20;
/// What the terrain's buffers are planned to take at a 12-chunk view distance. Without
/// cave culling every loaded section is meshed, also those underground that nothing can
/// be seen of, and in a jungle that takes more: passing the envelope is said once and
/// shown in the statistics, and meshes are only left out at twice it.
pub const POOL_ENVELOPE: u64 = 108 << 20;
const POOL_BUDGET: u64 = 2 * POOL_ENVELOPE;
/// The view distance [`POOL_ENVELOPE`] is planned for.
const PLANNED_VIEW_DISTANCE: i32 = 12;

/// What the terrain's buffers are planned to take at a view distance of this many
/// chunks: [`POOL_ENVELOPE`] up to 12, and beyond that as many times it as there are
/// columns in view.
pub fn pool_envelope(view_distance: i32) -> u64 {
    let columns = |chunks: i32| {
        let side = 2 * u64::from(chunks.clamp(PLANNED_VIEW_DISTANCE, 64).unsigned_abs()) + 1;
        side * side
    };
    POOL_ENVELOPE * columns(view_distance) / columns(PLANNED_VIEW_DISTANCE)
}

/// The most the terrain's buffers may take at a view distance, where meshes are left
/// out: twice what is planned, but no more than `most` (half the GPU's own memory)
/// where that is more than the budget at 12 chunks.
fn pool_budget(view_distance: i32, most: u64) -> u64 {
    (2 * pool_envelope(view_distance)).min(most.max(POOL_BUDGET))
}

/// Half of the largest heap of the GPU's own memory: what the terrain's buffers are
/// held under at any view distance.
fn most_pool_bytes(gpu: &Gpu) -> u64 {
    gpu.memory_report()
        .heaps
        .iter()
        .filter(|heap| heap.device_local)
        .map(|heap| heap.size / 2)
        .max()
        .unwrap_or(u64::MAX)
}
/// How much more room than when it was refused there has to be before a mesh is tried again.
const STARVED_ROOM: u64 = 1 << 20;

/// What a mesh finds room in: the pool's free bytes, and what the pool may grow to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Room {
    free: u64,
    budget: u64,
}

/// Whether a mesh refused with `then` is worth another try. A larger budget is a reason
/// of its own: the pool adds a page for a mesh that asks for one, and one too large for
/// what is free may be the only one to ask.
fn room_again(then: Room, now: Room) -> bool {
    now.free >= then.free + STARVED_ROOM || now.budget > then.budget
}

/// Bytes of meshes out of the visibility graph's reach to let go of. They are kept for when
/// the camera reaches them again, until the pool can have no further page and has less than
/// one free (what is being let go of already counts as free).
fn evict_bytes(pool: &PoolStats, budget: u64) -> u64 {
    if pool.reserved_bytes + PAGE_BYTES <= budget {
        return 0;
    }
    PAGE_BYTES.saturating_sub(pool.free_bytes + pool.retiring_bytes)
}
/// The second staging buffer, which workers write meshes into (2 MiB covers observed
/// ~1.8 MiB peaks while saving 2 MiB of host-visible staging on discrete GPUs).
const WORKER_STAGING_BYTES: u64 = 2 << 20;
/// Results that may wait for staging, a place in a page or their copy at once; no new
/// job is handed out beyond it.
const MAX_PENDING: usize = 48;
/// Extra dispatch headroom reserved for player edits (`Urgency::Edit`) so digging/placing
/// never stalls behind a full streaming burst.
const URGENT_HEADROOM: usize = 4;
/// Small (or urgent) meshes are staged directly on the render thread to avoid an extra
/// frame of `Work::Fill` worker round-trip latency.
const DIRECT_STAGE_BYTES: usize = 32 * 1024;
/// Jobs out per worker.
const JOBS_PER_WORKER: usize = 2;
/// Sections whose translucent quads are being sorted again or whose new order is on its
/// way to the GPU, at once: the nearest go first, the others wait for a later frame.
const MAX_SORTS: usize = 32;
/// `GameType.SPECTATOR`'s id.
const SPECTATOR: i32 = 3;
/// Bytes of animated sprites staged in one piece: a piece the upload ring has no room
/// for waits for the next frame, the ones before it are on their way.
const ANIMATION_PIECE: usize = 256 << 10;
/// Over how long a tick's animated sprites are written, where frames are shorter than
/// that: each frame writes its share. A longer frame writes them all.
const ANIMATION_SPREAD: Duration = Duration::from_millis(20);

/// How many of the `stale` sprites a tick left a frame writes that came `since` after the
/// one before.
fn animation_share(stale: usize, since: Duration) -> usize {
    let share = since.as_secs_f64() / ANIMATION_SPREAD.as_secs_f64();
    ((stale as f64 * share.min(1.0)).ceil() as usize).min(stale)
}

/// How a frame's sections are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerrainDraws {
    /// One indexed draw a section and layer, strictly nearest first: the vertex buffer
    /// is bound again whenever the next section is in another page.
    #[default]
    Direct,
    /// One indexed draw a section and layer, a buffer page at a time: the pages by
    /// their nearest section, each page's sections nearest first.
    Paged,
    /// In that order, with one call a page and layer that reads the draws as commands
    /// from the frame's data (multi-draw indirect built on the CPU).
    Indirect,
}

impl TerrainDraws {
    pub fn name(self) -> &'static str {
        match self {
            TerrainDraws::Direct => "direct",
            TerrainDraws::Paged => "paged",
            TerrainDraws::Indirect => "mdi",
        }
    }

    pub fn parse(name: &str) -> Option<TerrainDraws> {
        [
            TerrainDraws::Direct,
            TerrainDraws::Paged,
            TerrainDraws::Indirect,
        ]
        .into_iter()
        .find(|d| d.name() == name)
    }
}

/// Coarse distance band schedule used by page-grouped / MDI solid terrain draws so
/// foreground pages populate Hi-Z before mid-range and distant pages while bounding
/// vertex-buffer binds and indirect draw calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerrainBands {
    /// Two bands: `[0..64, 64..∞)`.
    Two,
    /// Three bands (default): `[0..40, 40..96, 96..∞)`.
    #[default]
    Three,
    /// Three bands with narrower near band: `[0..24, 24..72, 72..∞)`.
    ThreeNear,
    /// Four bands with narrower near band: `[0..24, 24..52, 52..96, 96..∞)`.
    Four,
    /// Six bands: `[0..20, 20..36, 36..56, 56..84, 84..128, 128..∞)`.
    Six,
    /// Eight bands: `[0..16, 16..28, 28..42, 42..60, 60..82, 82..108, 108..140, 140..∞)`.
    Eight,
}

impl TerrainBands {
    pub fn name(self) -> &'static str {
        match self {
            TerrainBands::Two => "2",
            TerrainBands::Three => "3",
            TerrainBands::ThreeNear => "3n",
            TerrainBands::Four => "4",
            TerrainBands::Six => "6",
            TerrainBands::Eight => "8",
        }
    }

    pub fn parse(name: &str) -> Option<TerrainBands> {
        [
            TerrainBands::Two,
            TerrainBands::Three,
            TerrainBands::ThreeNear,
            TerrainBands::Four,
            TerrainBands::Six,
            TerrainBands::Eight,
        ]
        .into_iter()
        .find(|b| b.name() == name)
    }

    #[inline]
    pub const fn count(self) -> usize {
        match self {
            TerrainBands::Two => 2,
            TerrainBands::Three | TerrainBands::ThreeNear => 3,
            TerrainBands::Four => 4,
            TerrainBands::Six => 6,
            TerrainBands::Eight => 8,
        }
    }

    /// Chooses the measured default band schedule for `device_type`: eight tighter bands
    /// on integrated GPUs to maximise Early-Z/Hi-Z rejection where fillrate dominates, and
    /// four bands on discrete GPUs to balance near-field Hi-Z with minimal bind churn.
    pub fn for_device(device_type: vk::PhysicalDeviceType) -> TerrainBands {
        if device_type == vk::PhysicalDeviceType::INTEGRATED_GPU {
            TerrainBands::Eight
        } else {
            TerrainBands::Four
        }
    }

    #[inline]
    fn band(self, distance: i64) -> usize {
        let edges: &[i64] = match self {
            TerrainBands::Two => &[64 * 64],
            TerrainBands::Three => &[40 * 40, 96 * 96],
            TerrainBands::ThreeNear => &[24 * 24, 72 * 72],
            TerrainBands::Four => &[24 * 24, 52 * 52, 96 * 96],
            TerrainBands::Six => &[20 * 20, 36 * 36, 56 * 56, 84 * 84, 128 * 128],
            TerrainBands::Eight => &[
                16 * 16,
                28 * 28,
                42 * 42,
                60 * 60,
                82 * 82,
                108 * 108,
                140 * 140,
            ],
        };
        for (i, &edge) in edges.iter().enumerate() {
            if distance < edge {
                return i;
            }
        }
        edges.len()
    }
}

/// Whether sections behind other sections are left out, by a test on the GPU
/// ([`ruthenium_gpu::Occlusion`]). The picture is the same either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerrainOcclusion {
    Off,
    /// Every frame.
    On,
    /// While the test hides enough to be worth its time: it is tried every so often,
    /// and kept up while a fifth of the quads in view turn out hidden.
    #[default]
    Auto,
}

impl TerrainOcclusion {
    pub fn name(self) -> &'static str {
        match self {
            TerrainOcclusion::Off => "off",
            TerrainOcclusion::On => "on",
            TerrainOcclusion::Auto => "auto",
        }
    }

    pub fn parse(name: &str) -> Option<TerrainOcclusion> {
        [
            TerrainOcclusion::Off,
            TerrainOcclusion::On,
            TerrainOcclusion::Auto,
        ]
        .into_iter()
        .find(|o| o.name() == name)
    }
}

/// With [`TerrainOcclusion::Auto`]: the share of the quads in view that has to be in
/// sections found hidden for sections to be left out, the share under which that counts
/// as hiding too little, how many frames in a row have to say so for it to stop, and
/// every how many frames boxes are drawn while it is stopped.
const OCCLUSION_WORTH: f64 = 0.12;
const OCCLUSION_LITTLE: f64 = 0.06;
const OCCLUSION_PATIENCE: u32 = 30;
const OCCLUSION_TRY_EVERY: u64 = 8;
/// Of the sections taken to be seen, one in this many has its box drawn in a frame that
/// tests, each in its turn: a box that is seen costs every one of its pixels, and such a
/// section is drawn whatever its box says.
const OCCLUSION_ROUND: u32 = 16;
/// A box up to this many times as large as it is far from the camera has its turn every
/// round; one larger waits twice as many rounds for each doubling, up to
/// [`OCCLUSION_SLOWEST`]. A large box that is seen fills much of the picture, which an
/// integrated GPU takes milliseconds over, and the turns only say when a section starts
/// to be left out, never what the picture is.
const OCCLUSION_SMALL: f32 = 0.25;
const OCCLUSION_SLOWEST: u32 = 16;
/// A section whose mesh's box the camera is in, or this near in blocks, is seen: its
/// box would be cut off by the near plane, and what is cut off says nothing.
const OCCLUSION_NEAR: f32 = 1.0;

/// How many rounds lie between two turns of a section taken to be seen, by how large
/// its mesh's box (`bounds`) is in the picture from `eye`: its diagonal against its
/// distance, see [`OCCLUSION_SMALL`].
fn rounds_apart(bounds: &[[f32; 3]; 2], eye: [f32; 3]) -> u32 {
    let mut size = 0.0;
    let mut distance = 0.0;
    for i in 0..3 {
        let away = (bounds[0][i] - eye[i]).max(eye[i] - bounds[1][i]).max(0.0);
        distance += away * away;
        size += (bounds[1][i] - bounds[0][i]).powi(2);
    }
    // Both are squares, so twice the size is four times the limit.
    let mut limit = OCCLUSION_SMALL * OCCLUSION_SMALL * distance;
    let mut apart = 1;
    while size > limit && apart < OCCLUSION_SLOWEST {
        apart *= 2;
        limit *= 4.0;
    }
    apart
}

/// What a frame's draws hide sections with: the steps, and the frame's slot and number.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cull<'a> {
    pub occlusion: &'a Occlusion,
    pub slot: usize,
    pub frame: u64,
}

/// What a frame does about sections hidden behind others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Testing {
    /// Nothing.
    No,
    /// It draws boxes to learn which sections are hidden, and every section.
    Look,
    /// It draws boxes, and leaves out the sections whose boxes are hidden.
    Hide,
}

/// A section whose box a frame drew.
#[derive(Debug, Clone, Copy)]
struct Boxed {
    /// Its number in the frame: the word of the frame's results that is its.
    section: u32,
    /// Its mesh's slot and generation.
    slot: u32,
    generation: u32,
    /// The solid and cutout quads its draws have in that frame.
    quads: u32,
    /// Whether the frame left its draws to what the box said.
    waited: bool,
}

/// What is known of which sections are hidden behind others.
#[derive(Debug, Default)]
struct Occluding {
    /// For each slot of the pool's ranges: the generation of the mesh there, plus one,
    /// if its box was hidden when it was last drawn; anything else if it was seen or
    /// never drawn.
    hidden: Vec<u32>,
    /// For each frame in flight, the sections whose boxes it drew, and how many
    /// sections it had results for.
    tested: Vec<(Vec<Boxed>, u32)>,
    /// Scratch: a frame's results as they are read, and as they are set.
    results: Vec<u32>,
    initial: Vec<u32>,
    /// With [`TerrainOcclusion::Auto`]: whether sections are left out, and how many
    /// frames in a row found too little hidden.
    active: bool,
    little: u32,
    /// How many frames have tested: whose turn it is among the sections taken to be seen.
    round: u32,
    /// Monotonic counter incremented whenever any entry of `hidden` changes value, so
    /// steady views can skip scanning all `visible_occlude` entries when unchanged.
    hidden_version: u64,
    /// Development (the occlusion probe): the slot of a frame whose results are to be
    /// kept when they are read, and those kept.
    keep: Option<usize>,
    kept: Option<Vec<u32>>,
}

impl Occluding {
    /// Whether the box of the mesh with `handle` was hidden when it was last drawn.
    fn hidden(&self, handle: RangeHandle) -> bool {
        self.hidden_slot(handle.slot(), handle.generation())
    }

    #[inline]
    fn hidden_slot(&self, slot: u32, generation: u32) -> bool {
        self.hidden.get(slot as usize) == Some(&generation.wrapping_add(1))
    }

    /// What frame `frame` does.
    fn testing(&self, mode: TerrainOcclusion, frame: u64) -> Testing {
        match mode {
            TerrainOcclusion::Off => Testing::No,
            TerrainOcclusion::On => Testing::Hide,
            TerrainOcclusion::Auto if self.active => Testing::Hide,
            TerrainOcclusion::Auto if frame.is_multiple_of(OCCLUSION_TRY_EVERY) => Testing::Look,
            TerrainOcclusion::Auto => Testing::No,
        }
    }

    /// Fast necessary pre-check for [`Self::turn`]: true for 1 in [`OCCLUSION_ROUND`] slots
    /// so callers can skip [`rounds_apart`] for the other 15/16 seen sections.
    #[inline]
    fn base_turn(&self, slot: u32) -> bool {
        (slot.wrapping_add(self.round) & (OCCLUSION_ROUND - 1)) == 0
    }

    /// Whether a section taken to be seen, whose mesh is in `slot`, has its box drawn
    /// in the frame that tests now: once in `apart` rounds ([`rounds_apart`], a power
    /// of two).
    #[inline]
    fn turn(&self, slot: u32, apart: u32) -> bool {
        debug_assert!(OCCLUSION_ROUND.is_power_of_two() && apart.is_power_of_two());
        (slot.wrapping_add(self.round) & (OCCLUSION_ROUND * apart - 1)) == 0
    }

    /// Takes in a frame that tests: `hidden` of the `all` solid and cutout quads in
    /// view are in sections found hidden.
    fn judge(&mut self, hidden: u64, all: u64) {
        self.round = self.round.wrapping_add(1);
        let share = hidden as f64 / all.max(1) as f64;
        if share >= OCCLUSION_WORTH {
            self.active = true;
            self.little = 0;
        } else if share < OCCLUSION_LITTLE {
            self.little += 1;
            if self.little >= OCCLUSION_PATIENCE {
                self.active = false;
            }
        } else {
            self.little = 0;
        }
    }

    /// Takes in a frame's results (`self.results`) for the sections whose boxes it
    /// drew: the sections it left out for them, and their quads.
    fn learn(&mut self, tested: &[Boxed]) -> (u32, u64) {
        let (mut left_out, mut quads) = (0u32, 0u64);
        let mut changed = false;
        let results = self.results.as_slice();
        for b in tested {
            let Some(&seen) = results.get(b.section as usize) else {
                continue;
            };
            let slot = b.slot as usize;
            if slot >= self.hidden.len() {
                self.hidden.resize(slot + 1, 0);
            }
            let mark = b.generation.wrapping_add(1);
            let cell = &mut self.hidden[slot];
            if seen == 0 {
                if *cell != mark {
                    *cell = mark;
                    changed = true;
                }
                if b.waited {
                    left_out += 1;
                    quads += u64::from(b.quads);
                }
            } else if *cell == mark {
                *cell = 0;
                changed = true;
            }
        }
        if changed {
            self.hidden_version = self.hidden_version.wrapping_add(1);
        }
        (left_out, quads)
    }
}

/// What [`WorldRenderer::draw`] leaves of a frame that tests: the steps' push
/// constants, how many boxes are drawn, whether sections wait for what they say, how
/// many draw commands get the results, and where those commands start in the frame's
/// data's buffer, in bytes.
#[derive(Debug, Clone, Copy)]
struct Tested {
    push: [u8; CULL_PUSH_BYTES],
    boxes: u32,
    hides: bool,
    commands: u32,
    offset: u64,
}

/// What a frame that tests does between [`WorldRenderer::draw`] and
/// [`WorldRenderer::draw_rest`]: it draws `boxes` boxes with `push`, and then, if
/// draw commands wait for the results, as many triangles outside the picture as there
/// are such `commands`, with `push` too, whose vertices write them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CullSteps {
    pub push: [u8; CULL_PUSH_BYTES],
    pub boxes: u32,
    pub commands: u32,
    pub cube_indices: (vk::Buffer, u64),
}

/// How the terrain's texels are filtered, and with what besides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerrainShader {
    /// Far texels averaged as vanilla's Texture Filtering "RGSS" averages them (the
    /// Fancy preset's), taking only the samples that count for something, with its
    /// square roots and divisions turned into multiplications where they can be.
    #[default]
    Rgss,
    /// The same picture with all nine samples taken for every pixel and vanilla's
    /// arithmetic, as its shader is written: what `Rgss` is measured against.
    RgssReference,
    /// Every texel with hard edges, as with Texture Filtering off (the Fast preset's).
    Nearest,
    /// `Nearest` without fog and without fade: what those two cost is measured
    /// against it.
    Plain,
}

impl TerrainShader {
    pub const ALL: [TerrainShader; 4] = [
        TerrainShader::Rgss,
        TerrainShader::RgssReference,
        TerrainShader::Nearest,
        TerrainShader::Plain,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TerrainShader::Rgss => "rgss",
            TerrainShader::RgssReference => "rgss-reference",
            TerrainShader::Nearest => "nearest",
            TerrainShader::Plain => "plain",
        }
    }

    pub fn parse(name: &str) -> Option<TerrainShader> {
        TerrainShader::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The pipelines of the solid, the cutout and the translucent layer.
    pub(crate) fn pipelines(self) -> [PipelineId; 3] {
        match self {
            TerrainShader::Rgss => [
                PipelineId::TerrainRgss,
                PipelineId::TerrainRgssCutout,
                PipelineId::TerrainRgssTranslucent,
            ],
            TerrainShader::RgssReference => [
                PipelineId::TerrainRgssReference,
                PipelineId::TerrainRgssReferenceCutout,
                PipelineId::TerrainRgssReferenceTranslucent,
            ],
            TerrainShader::Nearest => [
                PipelineId::TerrainNearest,
                PipelineId::TerrainNearestCutout,
                PipelineId::TerrainNearestTranslucent,
            ],
            TerrainShader::Plain => [
                PipelineId::TerrainPlain,
                PipelineId::TerrainPlainCutout,
                PipelineId::TerrainPlainTranslucent,
            ],
        }
    }
}

/// How long a section takes to fade in, unless said otherwise: the default of
/// vanilla's Chunk Fade option, in milliseconds.
pub const DEFAULT_FADE_MS: u32 = 750;

/// How far a section has faded in at `now`: none of the way when it first had a mesh
/// (`since`), all the way `fade_ms` later (`RenderSection.getVisibility`).
pub(crate) fn visibility(now: Instant, since: Instant, fade_ms: u32) -> f32 {
    let elapsed = now.saturating_duration_since(since).as_millis();
    if elapsed >= u128::from(fade_ms) {
        1.0
    } else {
        elapsed as f32 / fade_ms as f32
    }
}

/// Latencies kept for a summary at most; later ones are only counted.
const LATENCY_SAMPLES: usize = 1 << 16;

/// From the render thread learning that a section changed to the first frame that draws
/// the mesh made of the change: as time and as frames (0: the same frame).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LatencySummary {
    pub samples: u64,
    pub p50_ms: f32,
    pub p99_ms: f32,
    pub max_ms: f32,
    pub p50_frames: u32,
    pub p99_frames: u32,
    pub max_frames: u32,
}

/// The latencies of the meshes installed since the last [`WorldRenderer::reset_latencies`],
/// by what the mesh was for.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldLatencies {
    /// A section's first mesh, from the moment the chunks around it were there.
    pub first: LatencySummary,
    /// A change that came from the server.
    pub changed: LatencySummary,
    /// The player's own change.
    pub own: LatencySummary,
}

#[derive(Debug)]
struct LatencySeries {
    /// Microseconds and frames.
    samples: Vec<(u32, u32)>,
    count: u64,
}

impl LatencySeries {
    fn new() -> LatencySeries {
        LatencySeries {
            samples: Vec::new(),
            count: 0,
        }
    }

    fn push(&mut self, since: Since, frame: u64) {
        self.count += 1;
        if self.samples.len() < LATENCY_SAMPLES {
            let micros = since.at.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
            let frames = frame.saturating_sub(since.frame).min(u64::from(u32::MAX)) as u32;
            self.samples.push((micros, frames));
        }
    }

    fn clear(&mut self) {
        self.samples.clear();
        self.count = 0;
    }

    fn summary(&self) -> LatencySummary {
        if self.samples.is_empty() {
            return LatencySummary::default();
        }
        // Nearest rank.
        let at = |sorted: &[u32], p: usize| sorted[(sorted.len() * p).div_ceil(100).max(1) - 1];
        let mut micros: Vec<u32> = self.samples.iter().map(|s| s.0).collect();
        let mut frames: Vec<u32> = self.samples.iter().map(|s| s.1).collect();
        micros.sort_unstable();
        frames.sort_unstable();
        let ms = |us: u32| us as f32 / 1e3;
        LatencySummary {
            samples: self.count,
            p50_ms: ms(at(&micros, 50)),
            p99_ms: ms(at(&micros, 99)),
            max_ms: ms(at(&micros, 100)),
            p50_frames: at(&frames, 50),
            p99_frames: at(&frames, 99),
            max_frames: at(&frames, 100),
        }
    }
}

/// What the client prepares when a world is entered: every block state's model and
/// rules, and the block atlas's levels as RGBA8 (level 0 first).
#[derive(Debug)]
pub struct WorldAssets {
    pub table: Arc<BlockTable>,
    pub atlas_width: u32,
    pub atlas_height: u32,
    pub atlas_levels: Vec<Vec<u8>>,
    /// The atlas's animated sprites.
    pub animations: AtlasAnimations,
    /// The picture of water before a player whose eyes are in it.
    pub underwater: Option<crate::sky::SkyImage>,
    /// The colour maps biomes take their grass and foliage colours from.
    pub colour_maps: ColourMaps,
    /// The sun, the moon's phases and the End's sky.
    pub sky: crate::sky::SkyImages,
    /// The cells of the clouds picture (`textures/environment/clouds.png`): one cell a
    /// texel, made with the rest of the assets (off the render thread).
    pub clouds: Option<crate::clouds::CloudCells>,
    /// Rain's and snow's pictures (`textures/environment/rain.png`, `snow.png`).
    pub rain: Option<crate::sky::SkyImage>,
    pub snow: Option<crate::sky::SkyImage>,
    /// What block entities are drawn from; without it they are not drawn.
    pub block_entities: Option<crate::block_entity::renderer::BlockEntityAssets>,
    /// The cracks in a block being broken: its ten stages' pictures in order
    /// (`textures/block/destroy_stage_0.png` to `_9`); a stage without one is not drawn.
    pub cracks: Vec<crate::sky::SkyImage>,
    /// The GUI's atlas, which the HUD's sprites are in; without it there is no HUD.
    pub gui: Option<ruthenium_assets::atlas::Atlas>,
    /// The picture that darkens the frame's corners in the dark
    /// (`textures/misc/vignette.png`).
    pub vignette: Option<crate::sky::SkyImage>,
    /// The container screens' pictures by name (`textures/gui/container/<name>.png`).
    pub containers: Vec<(String, crate::sky::SkyImage)>,
    /// What particles are drawn from; without it they are not drawn.
    pub particles: Option<ruthenium_assets::particle::ParticleSprites>,
    /// The map decorations' sprites (the `map_decorations` atlas); without them a map
    /// in a GUI shows none.
    pub map_decorations: Option<ruthenium_ui::hud::MapDecorationSprites>,
    /// Shared resource stack for on-demand decoding of lazy textures (containers, mobs).
    pub resources: Option<Arc<ruthenium_assets::Resources>>,
}

/// The indices of quads as two triangles each, sharing the diagonal from a quad's first
/// corner to its third, as the game draws them.
pub(crate) fn quad_indices() -> Vec<u8> {
    let mut out = Vec::with_capacity(INDEX_BYTES as usize);
    for quad in 0..QUADS_PER_DRAW {
        for corner in [0, 1, 2, 2, 3, 0] {
            out.extend_from_slice(&((quad * 4 + corner) as u16).to_le_bytes());
        }
    }
    out
}

/// Shared static index buffer bytes: `quad_indices()` followed by the 36 `u16` CCW cube
/// indices used by `cull_box.vert` (padded to [`CUBE_INDEX_BYTES`]).
fn static_indices() -> Vec<u8> {
    let mut out = Vec::with_capacity((INDEX_BYTES + CUBE_INDEX_BYTES) as usize);
    out.extend_from_slice(&quad_indices());
    const CUBE: [u16; 36] = [
        0, 4, 6, 0, 6, 2, // -X
        1, 3, 7, 1, 7, 5, // +X
        0, 1, 5, 0, 5, 4, // -Y
        2, 6, 7, 2, 7, 3, // +Y
        0, 2, 3, 0, 3, 1, // -Z
        4, 5, 7, 4, 7, 6, // +Z
    ];
    for idx in CUBE {
        out.extend_from_slice(&idx.to_le_bytes());
    }
    out.resize((INDEX_BYTES + CUBE_INDEX_BYTES) as usize, 0);
    out
}

/// A section's mesh in a buffer page.
#[derive(Debug, Clone)]
struct MeshRange {
    handle: RangeHandle,
    buffer: vk::Buffer,
    page: u32,
    /// The index of its first vertex in the page.
    first_vertex: u32,
    solid_quads: u32,
    cutout_quads: u32,
    /// How the solid and cutout quads are grouped by the way they face.
    facings: Facings,
    /// In blocks from the section's corner.
    bounds: [[f32; 3]; 2],
    /// Bitmask of animated block-atlas sprite indices referenced by this section.
    animated: u128,
    translucent: Option<Box<Translucent>>,
}

/// Where a section's sorted indices are: the buffer, the index of the first of them in
/// it, and whether they are 32-bit ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IndexRange {
    buffer: vk::Buffer,
    first: u32,
    wide: bool,
}

/// The translucent quads of a mesh: they follow the solid and the cutout ones among
/// its vertices.
#[derive(Debug, Clone)]
struct Translucent {
    quads: u32,
    /// Whether this section's translucent vertices use the `TERRAIN_MERGED` UV encoding.
    merged: bool,
    /// If all translucent quads lie on one non-overlapping plane (`sort::single_plane_side`),
    /// their shared `side` tag so resorts are skipped while the camera stays in the same zone.
    single_plane: Option<u8>,
    /// Canonical world-space plane key for axis-aligned single-plane sections, enabling
    /// pixel-exact draw-call coalescing of contiguous coplanar runs in `order_translucent`.
    plane: Option<sort::CoplanarKey>,
    /// Number of indices in the current sorted index buffer (6 per single-sided quad,
    /// 6 for double-sided fluid faces clear of the camera, 12 within 1 block or sloped).
    index_count: u32,
    indices: IndexRange,
    /// The range the indices have to themselves, once sorted again; until then they
    /// are behind the vertices in the mesh's own range.
    own: Option<RangeHandle>,
    /// The points the quads are sorted by, and each quad's winding tag.
    centres: Arc<[[f32; 3]]>,
    sides: Arc<[u8]>,
    /// The block the camera was in and its point of view when the order drawn now (or
    /// the one on its way) was made.
    sorted_at: [i32; 3],
    sorted_from: PointOfView,
    /// A new order is being made or is on its way to the GPU.
    sorting: bool,
}

impl MeshRange {
    /// Bytes of its vertices and of the indices that came with them.
    fn bytes(&self) -> u64 {
        let (translucent, index_bytes) = self.translucent.as_ref().map_or((0, 0u64), |t| {
            let elem = if t.indices.wide { 4u64 } else { 2u64 };
            (t.quads, u64::from(t.index_count) * elem)
        });
        u64::from(self.solid_quads + self.cutout_quads + translucent) * 4 * VERTEX_BYTES as u64
            + index_bytes
    }
}

/// Lets go of a mesh's ranges once `users` are done with them.
fn retire(pool: &mut BufferPool, sort_pool: &mut BufferPool, mesh: &MeshRange, users: Users) {
    pool.retire(mesh.handle, users);
    if let Some(own) = mesh.translucent.as_ref().and_then(|t| t.own) {
        sort_pool.retire(own, users);
    }
}

enum Work {
    Mesh {
        job: Box<Job>,
        options: MeshOptions,
        biomes: Arc<BiomeTints>,
        /// Where the camera is: what the translucent quads are first sorted for.
        camera: [f64; 3],
        /// Which run of sessions the job is of ([`WorldRenderer::clear`]).
        session: u64,
    },
    /// Copy a result into its slice of staging.
    Fill {
        writer: StagingWriter,
        bytes: Vec<u8>,
    },
    /// Sort a mesh's translucent quads again.
    Sort {
        session: u64,
        key: SectionKey,
        /// The mesh the centres are of.
        mesh: RangeHandle,
        centres: Arc<[[f32; 3]]>,
        sides: Arc<[u8]>,
        camera: [f64; 3],
    },
}

struct Meshed {
    session: u64,
    stamp: Stamp,
    mesh: SectionMesh,
    /// Combined vertex + sorted-index bytes (packed on the worker thread so intake never
    /// reallocates or memcpys on the render thread), and the byte boundary of vertices.
    bytes: Vec<u8>,
    vertex_bytes: u64,
    centres: Arc<[[f32; 3]]>,
    sides: Arc<[u8]>,
    block_entities: Box<SectionEntities>,
    index_count: u32,
    sorted_at: [i32; 3],
    sorted_from: PointOfView,
    urgent: bool,
    first: bool,
    since: Since,
    micros: u64,
}

struct Sorted {
    session: u64,
    key: SectionKey,
    mesh: RangeHandle,
    indices: Vec<u8>,
    index_count: u32,
    sorted_at: [i32; 3],
    sorted_from: PointOfView,
}

enum Done {
    Meshed(Box<Meshed>),
    Sorted(Sorted),
    /// Meshing the section broke (a bug, or blocks nobody thought of).
    MeshBroke {
        session: u64,
        stamp: Box<Stamp>,
    },
    /// Sorting a mesh's quads broke: they keep the order they have.
    SortBroke,
}

#[derive(Default)]
struct WorkQueue {
    /// Staging copies first: they free finished result memory and unblock `Pending` slots.
    fill: VecDeque<Work>,
    /// Translucent resorts (FIFO so nearest-first sort batches stay in order).
    sort: VecDeque<Work>,
    /// Player-edit meshes (`job.urgent`), ahead of normal streaming.
    urgent: VecDeque<Work>,
    /// Ordinary streaming meshes.
    normal: VecDeque<Work>,
    stop: bool,
}

struct Workers {
    shared: Arc<(Mutex<WorkQueue>, Condvar)>,
    results: mpsc::Receiver<Done>,
    threads: Vec<JoinHandle<()>>,
    /// Mesh and translucent-sort jobs pushed to these workers whose results have not
    /// been read yet. Owned here so stopping/restarting workers cannot leak counts.
    jobs_out: usize,
    sorts_out: usize,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Workers {
    fn start(table: &Arc<BlockTable>, count: usize) -> Workers {
        let shared = Arc::new((Mutex::new(WorkQueue::default()), Condvar::new()));
        let (sender, results) = mpsc::channel();
        let threads = (0..count.max(1))
            .filter_map(|i| {
                let (shared, sender, table) = (shared.clone(), sender.clone(), table.clone());
                std::thread::Builder::new()
                    .name(format!("mesh-{i}"))
                    .spawn(move || {
                        ruthenium_platform::lower_thread_priority();
                        work(&shared, &sender, table);
                    })
                    .ok()
            })
            .collect();
        Workers {
            shared,
            results,
            threads,
            jobs_out: 0,
            sorts_out: 0,
        }
    }

    fn jobs_out(&self) -> usize {
        self.jobs_out
    }

    fn sorts_out(&self) -> usize {
        self.sorts_out
    }

    fn thread_count(&self) -> usize {
        self.threads.len()
    }

    fn push(&mut self, work: Work) {
        let mut q = lock(&self.shared.0);
        match &work {
            Work::Fill { .. } => q.fill.push_back(work),
            Work::Sort { .. } => {
                self.sorts_out += 1;
                q.sort.push_back(work);
            }
            Work::Mesh { job, .. } if job.urgent => {
                self.jobs_out += 1;
                q.urgent.push_back(work);
            }
            Work::Mesh { .. } => {
                self.jobs_out += 1;
                q.normal.push_back(work);
            }
        }
        drop(q);
        self.shared.1.notify_one();
    }

    fn push_batch(&mut self, batch: &mut Vec<Work>) {
        if batch.is_empty() {
            return;
        }
        let n = batch.len();
        let mut q = lock(&self.shared.0);
        for work in batch.drain(..) {
            match &work {
                Work::Fill { .. } => q.fill.push_back(work),
                Work::Sort { .. } => {
                    self.sorts_out += 1;
                    q.sort.push_back(work);
                }
                Work::Mesh { job, .. } if job.urgent => {
                    self.jobs_out += 1;
                    q.urgent.push_back(work);
                }
                Work::Mesh { .. } => {
                    self.jobs_out += 1;
                    q.normal.push_back(work);
                }
            }
        }
        drop(q);
        if n > 1 {
            self.shared.1.notify_all();
        } else {
            self.shared.1.notify_one();
        }
    }

    fn try_recv(&mut self) -> Option<Done> {
        let done = self.results.try_recv().ok()?;
        match &done {
            Done::Meshed(_) | Done::MeshBroke { .. } => {
                self.jobs_out = self.jobs_out.saturating_sub(1);
            }
            Done::Sorted(_) | Done::SortBroke => {
                self.sorts_out = self.sorts_out.saturating_sub(1);
            }
        }
        Some(done)
    }

    /// Ends the threads. Work not begun is dropped: a writer among it gives up its
    /// slice, and any unread results are discarded with the in-flight counts reset.
    fn stop(&mut self) {
        {
            let mut q = lock(&self.shared.0);
            q.stop = true;
            q.fill.clear();
            q.sort.clear();
            q.urgent.clear();
            q.normal.clear();
        }
        self.shared.1.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        while self.results.try_recv().is_ok() {}
        self.jobs_out = 0;
        self.sorts_out = 0;
    }
}

fn work(
    shared: &(Mutex<WorkQueue>, Condvar),
    results: &mpsc::Sender<Done>,
    table: Arc<BlockTable>,
) {
    let mut tools = MeshTools::new(table.clone());
    loop {
        let next = {
            let mut q = lock(&shared.0);
            loop {
                if q.stop {
                    return;
                }
                if let Some(w) = q
                    .fill
                    .pop_front()
                    .or_else(|| q.urgent.pop_front())
                    .or_else(|| q.sort.pop_front())
                    .or_else(|| q.normal.pop_front())
                {
                    break w;
                }
                q = shared.1.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        // A job that breaks costs its own section, not the thread: with every thread gone
        // no section would be meshed again.
        let done = match next {
            Work::Mesh {
                job,
                options,
                biomes,
                camera,
                session,
            } => contained(|| tools.mesh(&job, &options, &biomes, camera, session)).map_or_else(
                || Done::MeshBroke {
                    session,
                    stamp: Box::new(job.neighbourhood.stamp().clone()),
                },
                |m| Done::Meshed(Box::new(m)),
            ),
            Work::Sort {
                session,
                key,
                mesh,
                centres,
                sides,
                camera,
            } => contained(|| {
                profiling::scope!("sort_section");
                let mut indices = Vec::new();
                let index_count =
                    tools
                        .sorter
                        .indices(&centres, &sides, sort::eye(camera, key), &mut indices);
                Sorted {
                    session,
                    key,
                    mesh,
                    indices,
                    index_count,
                    sorted_at: camera.map(ruthenium_javamath::mth::floor),
                    sorted_from: sort::point_of_view(camera, key),
                }
            })
            .map_or(Done::SortBroke, Done::Sorted),
            Work::Fill { mut writer, bytes } => {
                profiling::scope!("fill_staging");
                // A writer dropped without finishing gives its slice up.
                if writer.push(&bytes) {
                    writer.finish();
                }
                continue;
            }
        };
        if matches!(done, Done::MeshBroke { .. } | Done::SortBroke) {
            // Whatever state they were left in.
            tools = MeshTools::new(table.clone());
        }
        if results.send(done).is_err() {
            return;
        }
    }
}

/// What `job` makes, or nothing if it panics (the panic is reported as any is).
fn contained<T>(job: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).ok()
}

/// What a meshing thread keeps from one job to the next.
struct MeshTools {
    mesher: Mesher,
    sorter: Sorter,
    sort_buf: Vec<u8>,
}

/// The session whose jobs break, for the test of what is left after one.
#[cfg(test)]
const BROKEN_SESSION: u64 = u64::MAX;

impl MeshTools {
    fn new(table: Arc<BlockTable>) -> MeshTools {
        MeshTools {
            mesher: Mesher::new(table),
            sorter: Sorter::default(),
            sort_buf: Vec::new(),
        }
    }

    fn mesh(
        &mut self,
        job: &Job,
        options: &MeshOptions,
        biomes: &BiomeTints,
        camera: [f64; 3],
        session: u64,
    ) -> Meshed {
        profiling::scope!("mesh_section");
        #[cfg(test)]
        assert_ne!(session, BROKEN_SESSION, "broken on purpose");
        let started = Instant::now();
        let mut mesh = self.mesher.mesh(&job.neighbourhood, options, biomes);
        let section = job.neighbourhood.section();
        let mut bytes = std::mem::take(&mut mesh.vertices);
        let vertex_bytes = bytes.len() as u64;
        let index_count = if !mesh.centres.is_empty() {
            self.sort_buf.clear();
            let n = self.sorter.indices(
                &mesh.centres,
                &mesh.sides,
                sort::eye(camera, section),
                &mut self.sort_buf,
            );
            bytes.extend_from_slice(&self.sort_buf);
            n
        } else {
            0
        };
        let centres: Arc<[[f32; 3]]> = std::mem::take(&mut mesh.centres).into();
        let sides: Arc<[u8]> = std::mem::take(&mut mesh.sides).into();
        let block_entities: Box<SectionEntities> =
            std::mem::take(&mut mesh.block_entities).into_boxed_slice();
        Meshed {
            session,
            stamp: job.neighbourhood.stamp().clone(),
            mesh,
            bytes,
            vertex_bytes,
            centres,
            sides,
            block_entities,
            index_count,
            sorted_at: camera.map(ruthenium_javamath::mth::floor),
            sorted_from: sort::point_of_view(camera, section),
            urgent: job.urgent,
            first: job.first,
            since: job.since,
            micros: started.elapsed().as_micros() as u64,
        }
    }
}

/// Per-frame discretionary `Stage::Waiting` mesh intake caps during steady gameplay so
/// multi-worker completion bursts spread smoothly across frames instead of spiking lows.
/// Deferred entries are prioritised oldest-first on subsequent frames within the same cap
/// (always admitting at least one mesh so large sections cannot starve).
const DISCRETIONARY_MESH_CAP: usize = 6;
const DISCRETIONARY_DIRECT_BYTES: u64 = 384 << 10;
const DISCRETIONARY_STAGE_BYTES: u64 = 512 << 10;
/// Per-frame discretionary translucent re-sort placement caps during steady gameplay.
const DISCRETIONARY_SORT_CAP: usize = 4;
const DISCRETIONARY_SORT_BYTES: u64 = 64 << 10;
/// The mesh caps above, [`JOBS_PER_WORKER`] and [`MAX_PENDING`] are for frames this far
/// apart at most. Frames further apart (VSync, a slow GPU) take more each: a worker needs
/// some 0.5 ms for a mesh and would wait for the next frame, and the chunks with it.
const SHORT_FRAME: Duration = Duration::from_millis(4);
const MAX_SHARES: usize = 4;

/// The usual time between frames.
#[derive(Debug, Default)]
struct FrameSpacing {
    last: Option<Instant>,
    apart: Duration,
}

impl FrameSpacing {
    /// How many short frames' meshes the frame at `now` takes. One long frame changes little.
    fn shares(&mut self, now: Instant) -> usize {
        if let Some(last) = self.last.replace(now) {
            let apart = now.saturating_duration_since(last).min(8 * SHORT_FRAME);
            self.apart = (self.apart * 7 + apart) / 8;
        }
        let shares = self.apart.as_secs_f64() / SHORT_FRAME.as_secs_f64();
        (shares.round() as usize).clamp(1, MAX_SHARES)
    }
}

/// Where a result is between its worker and the screen.
enum Stage {
    /// It has no slice of staging yet.
    Waiting(Vec<u8>),
    /// A worker copies it into its slice.
    Writing(Reservation),
    /// Written; it has no place in a page yet.
    Placing(Reservation),
    /// Written directly into a unified-memory pool page; ready to install this frame.
    Ready(RangeHandle),
    /// Its copy into the page is recorded.
    Copying(RangeHandle, UploadTicket),
}

struct Pending {
    stamp: Stamp,
    urgent: bool,
    first: bool,
    /// When the change it shows was known.
    known: Since,
    /// Bytes of the vertices and of the indices behind them, and of the vertices.
    bytes: u64,
    vertex_bytes: u64,
    solid_quads: u32,
    cutout_quads: u32,
    facings: Facings,
    translucent_quads: u32,
    translucent_merged: bool,
    translucent_indices: u32,
    centres: Arc<[[f32; 3]]>,
    sides: Arc<[u8]>,
    sorted_at: [i32; 3],
    sorted_from: PointOfView,
    bounds: [[f32; 3]; 2],
    animated: u128,
    connectivity: Connectivity,
    since: Instant,
    deferred_frames: u8,
    stage: Stage,
}

/// A new order of a mesh's translucent quads between its worker and the screen.
struct PendingSort {
    sorted: Sorted,
    deferred_frames: u8,
    /// Its range and optional upload ticket (`None` when written directly into a
    /// unified-memory pool page), once it has them.
    placed: Option<(RangeHandle, Option<UploadTicket>)>,
}

/// Translucent draw metadata carried on a [`Visible`] section.
#[derive(Clone, Copy)]
struct VisibleTranslucent {
    index_count: u32,
    indices: IndexRange,
    merged: bool,
    plane: Option<sort::CoplanarKey>,
}

/// Hot per-section occlusion metadata stored in a compact L1-resident SoA array parallel
/// to `WorldRenderer::visible` (20 bytes/entry vs 128 bytes for `Visible`) so steady-frame
/// occlusion updates never touch cold geometry/facing metadata.
#[derive(Clone, Copy)]
struct OccludeMeta {
    slot: u32,
    generation: u32,
    opaque_quads: u32,
    /// Cached `rounds_apart` cadence (`0` = not yet computed, evaluated lazily when seen).
    apart: u16,
    near: bool,
    first: bool,
    boxed: bool,
}

/// Safety margin (in blocks) subtracted from [`fog_start_distance`] before comparing
/// against a section's conservative maximum vertex distance so floating-point rounding
/// differences between CPU and GPU distance evaluation can never drop non-zero fog.
const NOFOG_MARGIN: f32 = 0.125;

/// Conservative distance (in blocks) within which both environmental and render-distance
/// fog evaluate to `0.0` in `terrain_vert.glsl`.
///
/// Mirrors `Fog::fog_line` in `atmosphere.rs`:
/// - `fog.colour[3] <= 0.0` disables fog everywhere (`+∞`); `NaN` conservatively returns `-∞`.
/// - A fog line `[start, end]` is disabled (`[0.0, 0.0]`) only when `start.is_nan()`,
///   `start >= f32::MAX`, or `end == +∞`. When `end <= start`, `fog_line` emits a steep step
///   at `start`, so `start` remains the active onset distance.
#[inline]
fn fog_start_distance(fog: &Fog) -> f32 {
    if fog.colour[3].is_nan() {
        return f32::NEG_INFINITY;
    }
    if fog.colour[3] <= 0.0 {
        return f32::INFINITY;
    }
    let line_start = |[start, end]: [f32; 2]| -> f32 {
        if start.is_nan() || start >= f32::MAX || (end.is_infinite() && end.is_sign_positive()) {
            f32::INFINITY
        } else {
            start
        }
    };
    line_start(fog.environmental).min(line_start(fog.render_distance))
}

/// Squared spherical distance threshold below which a settled (`visibility >= 1.0`)
/// section is guaranteed to have zero fog at every vertex.
#[inline]
fn nofog_threshold_sq(can_nofog: bool, fog_start: f32) -> f32 {
    if !can_nofog || fog_start.is_nan() || fog_start <= NOFOG_MARGIN {
        0.0
    } else if fog_start.is_infinite() {
        f32::INFINITY
    } else {
        let d = fog_start - NOFOG_MARGIN;
        d * d
    }
}

/// Conservative upper bound on `dot(position, position)` in `terrain_vert.glsl` for any
/// vertex inside `bounds` of a section at `origin` with camera fraction `offset`.
///
/// Since `cylindrical = max(length(p.xz), |p.y|) <= length(p) = spherical`, checking
/// `section_max_dist_sq < nofog_dist_sq` guarantees zero fog for both environmental
/// (spherical) and render-distance (cylindrical) fog across every vertex in the section,
/// including models that protrude outside `[0, 16]`.
#[inline]
fn section_max_dist_sq(origin: [i32; 3], bounds: &[[f32; 3]; 2], offset: [f32; 3]) -> f32 {
    let mx = (origin[0] as f32 + bounds[0][0] + offset[0])
        .abs()
        .max((origin[0] as f32 + bounds[1][0] + offset[0]).abs());
    let my = (origin[1] as f32 + bounds[0][1] + offset[1])
        .abs()
        .max((origin[1] as f32 + bounds[1][1] + offset[1]).abs());
    let mz = (origin[2] as f32 + bounds[0][2] + offset[2])
        .abs()
        .max((origin[2] as f32 + bounds[1][2] + offset[2]).abs());
    mx * mx + my * my + mz * mz
}

/// Validates whether a cached draw/tested command list's per-section `NoFog` classification
/// still matches `(can_nofog, nofog_dist_sq)`.
///
/// `bounds` stores `(cached_can_nofog, max_nofog_dist_sq, min_fog_dist_sq)`. For settled
/// sections (`visibility >= 1.0`), the exact partition is invariant iff
/// `cached_can_nofog == can_nofog` and `max_nofog_dist_sq < nofog_dist_sq <= min_fog_dist_sq`.
#[inline]
fn nofog_bounds_valid(bounds: (bool, f32, f32), can_nofog: bool, nofog_dist_sq: f32) -> bool {
    let (cached_can, max_nofog, min_fog) = bounds;
    cached_can == can_nofog
        && (!can_nofog || (max_nofog < nofog_dist_sq && nofog_dist_sq <= min_fog))
}

/// Per-frame `NoFog` classification regime for RGSS solid/cutout draws.
#[derive(Debug, Clone, Copy, PartialEq)]
enum NoFogMode {
    /// Non-RGSS shader or `fog_start <= NOFOG_MARGIN` (100% of Overworld `fog=true` frames):
    /// zero sections use `NoFog`, zero distance math.
    Never,
    /// `Fog::NONE` or `fog.colour[3] <= 0.0` under RGSS: every settled section (`vis >= 1.0`)
    /// uses `NoFog`, zero distance math.
    AllSettled,
    /// Finite `fog_start > NOFOG_MARGIN` under RGSS (e.g. Nether/End or custom fog):
    /// classify settled sections inline via `section_max_dist_sq(...) < thresh_sq`.
    WithinSq(f32),
}

impl NoFogMode {
    #[inline]
    fn from_threshold(can_nofog: bool, nofog_dist_sq: f32) -> Self {
        if !can_nofog || nofog_dist_sq == 0.0 {
            Self::Never
        } else if nofog_dist_sq.is_infinite() {
            Self::AllSettled
        } else {
            Self::WithinSq(nofog_dist_sq)
        }
    }
}

/// A section the frame draws.
#[derive(Clone, Copy)]
struct Visible {
    distance: u32,
    origin: [i32; 3],
    /// How far it has faded in.
    visibility: f32,
    /// Its mesh's box, in blocks from the section's corner.
    bounds: [[f32; 3]; 2],
    buffer: vk::Buffer,
    first_vertex: u32,
    solid_quads: u32,
    cutout_quads: u32,
    /// Its solid and cutout groups ([`facing::SLOTS`]), and the directions whose groups
    /// can be seen from the camera.
    solid: [u32; 7],
    cutout: [u32; 7],
    /// Its cutout quads that face each diagonal ([`Facings::diagonals`]).
    diagonals: [u32; 4],
    /// Its translucent draw metadata, if any.
    translucent: Option<VisibleTranslucent>,
    page: u16,
    shown: u8,
    diagonals_shown: u8,
}

impl Visible {
    /// The runs of its cutout quads to draw ([`facing::runs_with`]).
    #[inline]
    fn cutout_runs(&self, drawn_through: u32) -> facing::Runs {
        facing::runs_with_diagonals(
            &self.cutout,
            &self.diagonals,
            self.shown,
            self.diagonals_shown,
            drawn_through,
        )
    }
}

/// What the terrain is doing, for the debug text and the logs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldStats {
    /// Sections of loaded chunks, sections with something to draw, sections waiting
    /// for a mesh.
    pub sections: usize,
    pub meshed: usize,
    pub dirty: usize,
    pub tracker: TrackerStats,
    /// Jobs with a worker, and results on their way into a page.
    pub jobs_out: usize,
    pub pending: usize,
    /// Meshes installed, and the quads and bytes they had.
    pub installed: u64,
    pub installed_quads: u64,
    pub installed_bytes: u64,
    /// Time workers spent meshing, in all and for the slowest section, in microseconds.
    pub mesh_micros: u64,
    pub slowest_mesh_micros: u64,
    /// The longest a mesh took from its result to being drawn, in milliseconds.
    pub slowest_install_ms: f32,
    /// Translucent quads so far (in meshes that arrived), and the times a section's
    /// were sorted again and drawn in their new order.
    pub translucent_quads: u64,
    pub sorts: u64,
    /// The last frame's translucent quads and the sections they are of.
    pub translucent_drawn: u64,
    pub translucent_sections: u32,
    /// Orders being made or on their way.
    pub sorting: usize,
    /// Animated sprites, the ticks they have played, the times one was written into the
    /// atlas again, the bytes that took, the times the upload ring had no room for some,
    /// and the longest a frame spent on them, in microseconds.
    pub animated_sprites: usize,
    pub animation_ticks: u64,
    pub animation_writes: u64,
    pub animation_bytes: u64,
    pub animation_waits: u64,
    pub slowest_animation_micros: u32,
    /// Corners and texture coordinates moved into a vertex's range.
    pub out_of_range: u64,
    /// Meshes that found no room in the pool's budget, or were larger than a page.
    pub dropped: u64,
    /// The last frame: sections tested against the view, sections drawn, their quads,
    /// the draws issued, the calls that issued them (as many, unless one call issues
    /// several) and the vertex buffers bound.
    pub tested: u32,
    pub visible: u32,
    pub quads: u64,
    pub draws: u32,
    pub calls: u32,
    pub binds: u32,
    /// Whether the last frame tested which sections are hidden behind others, and the
    /// sections and quads (solid and cutout) the last results to arrive found hidden.
    pub occluding: bool,
    pub occluded: u32,
    pub occluded_quads: u64,
    /// Sections a frame could not draw because its data had no room for their records.
    pub overflowed: u64,
    /// The bytes of the meshes there are: what the pool's payload comes to but for the
    /// quad indices and the meshes on their way in or out.
    pub mesh_bytes: u64,
    pub pool: PoolStats,
    /// What the terrain's buffers are planned to take at the view distance now
    /// ([`pool_envelope`]).
    pub envelope_bytes: u64,
    /// The last frame's block entities.
    pub block_entities: crate::block_entity::renderer::BlockEntityStats,
    /// Cave culling is on: only what the visibility graph reaches from the camera is
    /// meshed and drawn.
    pub culling: bool,
    /// Sections the graph reaches (every section without culling), and meshes of
    /// sections it reached once and does not now.
    pub reached: usize,
    pub hidden: usize,
    /// The graph has yet to answer something it was told.
    pub graph_behind: bool,
    /// The graph's answers so far, of them walks from the camera, and the time its
    /// walks took: in all, and the longest one, in microseconds.
    pub graph_updates: u64,
    pub graph_walks: u64,
    pub graph_micros: u64,
    pub slowest_graph_micros: u32,
}

/// Cache metadata for reusing `WorldRenderer::visible` across steady frames where
/// the camera frustum, tracker mesh set, and draw mode are unchanged and all visible
/// sections have finished fading in.
#[derive(Debug, Clone, Copy)]
struct VisibleCache {
    view: View,
    tracker_revision: u64,
    draws: TerrainDraws,
    bands: TerrainBands,
    face_culling: bool,
    translucent: bool,
    camera: [f64; 3],
    tested: u32,
    last_testing: Testing,
    /// `Occluding::hidden_version` when `visible_occlude` and cached quad totals were last synced.
    occlude_version: u64,
    cached_all_quads: u64,
    cached_hidden_quads: u64,
    /// True once the view has stayed unchanged for at least two consecutive frames,
    /// gating heavy cache `Vec` copies and discrete-GPU translucent AABB coalescing.
    settled: bool,
    translucent_order_count: Option<usize>,
    /// True when `cached_sections` holds packed section records for `visible[..visible.len()]`.
    sections_cached: bool,
    /// `Some(testing)` when `cached_cmds` / `cached_calls` hold the opaque MDI commands for
    /// the current `visible` list and `first` flags under `testing` (`hides`).
    draws_cached: Option<bool>,
    /// `(can_nofog, max_nofog_dist_sq, min_fog_dist_sq)` when `draws_cached` was populated.
    draws_nofog_bounds: (bool, f32, f32),
    /// `Some(count)` when `cached_translucent_cmds` / `cached_translucent_calls` hold the
    /// translucent MDI commands (relative to offset 0) for `visible[..count]`.
    translucent_draws_cached: Option<usize>,
    /// `Some((count, hides))` when `cached_tested_cmds` / `cached_rest_calls` /
    /// `cached_tested_translucent_calls` / `cached_hidden_boxes` hold the occluded rest,
    /// translucent, and hidden `CULL_BOX` data.
    tested_cached: Option<(usize, bool)>,
    /// `(can_nofog, max_nofog_dist_sq, min_fog_dist_sq)` when `tested_cached` was populated.
    tested_nofog_bounds: (bool, f32, f32),
}

/// See the module docs.
pub(crate) struct WorldRenderer {
    atlas: TextureId,
    atlas_size: [f32; 2],
    animations: AtlasAnimations,
    /// Whether they play, and the level and the tick they last played in.
    animate: bool,
    animated_at: Option<(u64, u64)>,
    /// How many sprites the last tick left to write, and when the last frame was.
    animated_stale: usize,
    animated_frame: Option<Instant>,
    /// Scratch of [`Self::animate`]: a piece's sprites, rectangles and texels.
    animated: Piece,
    /// Animated block-atlas sprite bitmask unioned across frustum-visible terrain sections.
    visible_animated: u128,
    /// Last active mask passed to [`Self::animate`], to trigger catch-up when new sprites appear.
    last_animated_mask: u128,
    /// Whether terrain has drawn at least once since creation/clear/reload.
    has_drawn_terrain: bool,
    /// Latches once the initial join/reload mesh queue drains so discretionary streaming
    /// budgets only engage during steady gameplay and never slow initial world loads.
    initial_load_done: bool,
    frame_spacing: FrameSpacing,
    lightmap: Option<TextureId>,
    lightmap_inputs: LightmapInputs,
    /// CPU copy of the 16×16 lightmap texels as packed `0x00BB_GGRR` (indexed by `(sky << 4) | block`)
    /// so model and sign vertex shaders skip per-vertex `textureLod(lightmap)` fetches.
    lightmap_rgb: [u32; 256],
    /// Use the 256-word `FrameWords` lightmap LUT in `terrain_vert` on discrete GPUs
    /// (faster than vertex `textureLod` on NVIDIA; Intel iGPUs prefer L1-cached `textureLod`).
    use_lightmap_lut: bool,
    /// Threshold of hidden quads drawn through before breaking a facing run
    /// (`DRAWN_THROUGH_IGPU` on integrated GPUs, `DRAWN_THROUGH` on discrete).
    drawn_through: u32,
    /// Previous frame's view so steady-frame caches are only populated once the camera settles.
    prev_view: Option<View>,
    /// View projection + camera offset from the last `draw()` for translucent screen-AABB coalescing.
    drawn_view: Option<([f32; 16], [f32; 3])>,
    /// Reusable scratch buffers for `coalesce_disjoint_translucent` (zero per-frame heap churn).
    translucent_scratch: TranslucentCoalesceScratch,
    pool: BufferPool,
    /// Dedicated lazy pool for re-sorted translucent index ranges (`Translucent::own`).
    sort_pool: BufferPool,
    /// The quad index buffer's range, and its upload once it is staged.
    indices: RangeHandle,
    indices_upload: Option<UploadTicket>,
    indices_ready: bool,
    tracker: Tracker<MeshRange>,
    table: Arc<BlockTable>,
    /// Cave culling: the graph on its thread, the batches sent to it and the last one
    /// it answered, and the camera's cell and options when one was last sent.
    visibility: Option<Visibility>,
    batches: u64,
    settled: u64,
    cell: Option<([i64; 3], bool, i32)>,
    /// Counts the times everything was forgotten: a result of an earlier count is of
    /// a session that is over, whose stamps mean nothing in this one.
    session: u64,
    workers: Workers,
    /// How many meshing threads there are.
    worker_count: usize,
    pending: Vec<Pending>,
    /// Translucent sorts whose results are on the way to the GPU.
    sorted: Vec<PendingSort>,
    /// Where the camera is (the last [`Self::update`]'s).
    camera: [f64; 3],
    removed: Vec<MeshRange>,
    /// The block entities of the sections that have some, as last meshed.
    block_entities: HashMap<SectionKey, Box<SectionEntities>>,
    /// Those of them with something that is drawn from farther than the rest (an end
    /// gateway).
    far_block_entities: HashSet<SectionKey>,
    /// Tracker revision last pruned against `block_entities`.
    block_entities_revision: u64,
    /// Reusable scratch of visible within-range block-entity sections gathered outside the
    /// terrain read lock.
    visible_block_entities: Vec<SectionKey>,
    /// The blocks pistons have put down that the meshes don't show yet.
    landed: crate::block_entity::renderer::Landed,
    visible: Vec<Visible>,
    /// Compact L1-resident occlusion metadata parallel to `visible`.
    visible_occlude: Vec<OccludeMeta>,
    visible_cache: Option<VisibleCache>,
    /// Steady-frame caches for section SSBO bytes and opaque/cutout/translucent MDI commands.
    cached_sections: Vec<u8>,
    cached_cmds: [Vec<vk::DrawIndexedIndirectCommand>; 2],
    cached_calls: [Vec<(vk::Buffer, u32, u32, bool)>; 2],
    cached_stats: [(u64, u32, u32); 2],
    cached_translucent_cmds: Vec<vk::DrawIndexedIndirectCommand>,
    cached_translucent_calls: Vec<(vk::Buffer, IndexRange, u32, u32)>,
    cached_translucent_stats: (u32, u64, u32, u32),
    cached_tested_cmds: Vec<vk::DrawIndexedIndirectCommand>,
    cached_rest_calls: Vec<(u8, vk::Buffer, u32, u32)>,
    cached_tested_translucent_calls: Vec<(vk::Buffer, IndexRange, u32, u32)>,
    /// `(quads, draws, binds, translucent_sections, translucent_drawn)`.
    cached_tested_stats: (u64, u32, u32, u32, u64),
    /// Steady-frame caches for `!first` hidden `CULL_BOX` records, `Boxed` records,
    /// base `initial` visibility words, and `(section, vi)` indices of `first && !near` sections.
    cached_hidden_boxes: Vec<[u32; 7]>,
    cached_hidden_boxed: Vec<Boxed>,
    cached_seen_sections: Vec<(u32, u32)>,
    cached_initial_base: Vec<u32>,
    /// Reusable L1 scratch for packed 28-byte `CULL_BOX` records and page-grouped `rest` binning.
    cull_boxes: Vec<[u32; 7]>,
    rest_solid_items: Vec<(u8, u16, u32, u32)>,
    rest_cutout_items: Vec<(u8, u16, u32, u32)>,
    rest_order: Vec<(u32, u32)>,
    /// Sorted permutation into `visible` (avoids copying [`Visible`] structs on moving frames),
    /// parallel animated sprite masks (cold: only scanned on steady-frame occlusion transitions),
    /// and single-`u64` packed sort keys.
    visible_order: Vec<u32>,
    visible_animated_masks: Vec<u128>,
    visible_keys: Vec<u64>,
    /// Reusable L1 scratch for `(band, page_rank)` bucket-sorting `visible_keys`.
    visible_bucket_buf: Vec<u64>,
    translucent_keys: Vec<(std::cmp::Reverse<u32>, [i32; 3], u32)>,
    /// `Some(count)` when `translucent_keys` was already gathered during `write_section`
    /// for `visible_order[..count]`, letting `order_translucent` skip a 450-entry gather.
    translucent_keys_ready: Option<usize>,
    /// True if any translucent section gathered into `translucent_keys` has a coplanar plane.
    translucent_has_coplanar: bool,
    /// Reusable worker submission batch so multiple jobs acquire the queue mutex once.
    work_batch: Vec<Work>,
    /// Scratch of [`Self::draw`]: the visible sections whose translucent quads are to
    /// be sorted again, with their distance.
    unsorted: Vec<(u32, SectionKey)>,
    /// What [`Self::draw`] leaves for [`Self::draw_translucent`]: the frame's push
    /// constants and how many of the visible sections have a record.
    drawn: Option<([u8; TERRAIN_PUSH_BYTES], usize)>,
    /// Scratch of [`Self::draw_translucent`]: the sections to draw, farthest first, as
    /// their places among the visible ones; and the indirect calls (vertex buffer,
    /// indices, first command and how many).
    translucent_order: Vec<u32>,
    translucent_calls: Vec<(vk::Buffer, IndexRange, u32, u32)>,
    /// How the sections are drawn, and whether the GPU can draw them indirectly.
    draws: TerrainDraws,
    bands: TerrainBands,
    indirect: bool,
    /// Whether sections behind others are left out, and what is known of them; what
    /// [`Self::draw`] leaves of a frame that tests, and the calls of
    /// [`Self::draw_rest`] (layer 0=solid, 1=cutout, 2=solid_nofog, 3=cutout_nofog;
    /// a vertex buffer, its first command and how many).
    occlusion: TerrainOcclusion,
    occluding: Occluding,
    tested: Option<Tested>,
    rest_calls: Vec<(u8, vk::Buffer, u32, u32)>,
    /// How their texels are filtered, and how long a section takes to fade in (0: it
    /// is there at once).
    shader: TerrainShader,
    fade_ms: u32,
    /// Whether the translucent layer is drawn (and sorted again as the camera moves).
    translucent: bool,
    /// Whether a section's groups of quads the camera is behind are left out
    /// ([`facing`]).
    face_culling: bool,
    /// Scratch of [`Self::draw`]: each page's nearest section and then its place in the
    /// order of pages; a layer's draw commands; and the calls that read them (a vertex
    /// buffer, its first command and how many).
    page_order: Vec<u32>,
    page_ranks: Vec<u16>,
    page_sort_scratch: Vec<(u32, u16)>,
    cutout_order: Vec<u32>,
    /// Compact cutout candidates `(group, page, instance)` gathered during the solid pass
    /// (or `write_tested`) so `bin_cutout_items` never re-scans `visible[visible_order[..]]`.
    cutout_items: Vec<(u8, u16, u32)>,
    commands: Vec<vk::DrawIndexedIndirectCommand>,
    calls: Vec<(vk::Buffer, u32, u32, bool)>,
    latencies: [LatencySeries; 3],
    options: MeshOptions,
    colour_maps: ColourMaps,
    /// The dimension's environment the biomes' colours were last worked out from.
    environment: Option<Arc<Environment>>,
    biomes: Arc<BiomeTints>,
    stats: WorldStats,
    /// Monotonic bytes written directly to coherent unified-memory pages (bypassing UploadRing).
    direct_upload_bytes: u64,
    /// Monotonic count of `visible_cache` invalidations (full rebuilds, clears, or draw-cache resets).
    visibility_invalidations: u64,
    /// Entity hurt overlay tint written into the frame's WORLD record (packed ABGR).
    hurt_colour: u32,
    warned_dropped: bool,
    /// Sections whose meshing broke.
    broken_sections: u32,
    /// The sections whose last mesh found no room, and the [`Room`] there was then.
    starved: Vec<SectionKey>,
    starved_with: Room,
    warned_envelope: bool,
    /// The most the terrain's buffers may take whatever the view distance
    /// ([`most_pool_bytes`]), and what they are planned to take and may take at the
    /// view distance of the last update.
    pool_most: u64,
    pool_envelope: u64,
    pool_budget: u64,
}

/// The series of [`WorldLatencies`], in its fields' order.
const FIRST: usize = 0;
const CHANGED: usize = 1;
const OWN: usize = 2;

/// One indexed draw command of a single instance, as the GPU reads it. The solid and
/// the cutout layer start at the shared quad indices' beginning (`first_index` 0).
pub(crate) fn draw_command(
    indices: u32,
    first_index: u32,
    vertex_offset: i32,
    instance: u32,
) -> [u8; DRAW_COMMAND_BYTES as usize] {
    let mut out = [0u8; DRAW_COMMAND_BYTES as usize];
    out[0..4].copy_from_slice(&indices.to_ne_bytes());
    out[4..8].copy_from_slice(&1u32.to_ne_bytes());
    out[8..12].copy_from_slice(&first_index.to_ne_bytes());
    out[12..16].copy_from_slice(&vertex_offset.to_ne_bytes());
    out[16..20].copy_from_slice(&instance.to_ne_bytes());
    out
}

const _: () = assert!(CULL_BOX.bytes() as usize == 28);

/// Packs one 28-byte `CULL_BOX` record (`vec3 min`, `vec3 max`, `u32 section`) into 7 `u32`
/// words without nested loops or per-field byte slicing.
#[inline]
fn pack_cull_box(origin: [i32; 3], bounds: &[[f32; 3]; 2], section: u32) -> [u32; 7] {
    let ox = origin[0] as f32;
    let oy = origin[1] as f32;
    let oz = origin[2] as f32;
    [
        (ox + bounds[0][0]).to_bits(),
        (oy + bounds[0][1]).to_bits(),
        (oz + bounds[0][2]).to_bits(),
        (ox + bounds[1][0]).to_bits(),
        (oy + bounds[1][1]).to_bits(),
        (oz + bounds[1][2]).to_bits(),
        section,
    ]
}

#[inline]
fn cull_boxes_as_bytes(boxes: &[[u32; 7]]) -> &[u8] {
    // SAFETY: `[u32; 7]` is 28 bytes with no padding, matching `CULL_BOX` layout.
    unsafe { std::slice::from_raw_parts(boxes.as_ptr().cast::<u8>(), boxes.len() * 28) }
}

const _: () =
    assert!(std::mem::size_of::<vk::DrawIndexedIndirectCommand>() == DRAW_COMMAND_BYTES as usize);

#[inline]
fn indirect_cmd(
    index_count: u32,
    first_index: u32,
    vertex_offset: i32,
    first_instance: u32,
) -> vk::DrawIndexedIndirectCommand {
    vk::DrawIndexedIndirectCommand {
        index_count,
        instance_count: 1,
        first_index,
        vertex_offset,
        first_instance,
    }
}

#[inline]
fn cmds_as_bytes(cmds: &[vk::DrawIndexedIndirectCommand]) -> &[u8] {
    // SAFETY: `vk::DrawIndexedIndirectCommand` is `#[repr(C)]` of five `u32`/`i32` fields
    // (20 bytes, no padding), matching Vulkan's `VkDrawIndexedIndirectCommand` layout.
    unsafe {
        std::slice::from_raw_parts(
            cmds.as_ptr().cast::<u8>(),
            cmds.len() * DRAW_COMMAND_BYTES as usize,
        )
    }
}

/// Copies `len` bytes from Write-Combining (uncached) memory `src` to `dst` using
/// non-temporal streaming loads (`VMOVNTDQA` / `MOVNTDQA` on x86_64) to avoid 100× slower
/// uncached partial WC reads during sparse tail-page evacuation on unified-memory iGPUs.
///
/// # Safety
/// `src` and `dst` must be valid, non-overlapping pointers for `len` bytes.
unsafe fn copy_wc_to_wc(src: *const u8, dst: *mut u8, len: usize) {
    #[cfg(target_arch = "x86_64")]
    {
        if len >= 64 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 + SSE4.1 detected; `src`/`dst` valid for `len` non-overlapping bytes.
            unsafe {
                copy_wc_to_wc_avx2(src, dst, len);
            }
            return;
        }
        if len >= 32 && std::arch::is_x86_feature_detected!("sse4.1") {
            // SAFETY: SSE4.1 detected; `src`/`dst` valid for `len` non-overlapping bytes.
            unsafe {
                copy_wc_to_wc_sse41(src, dst, len);
            }
            return;
        }
    }
    // SAFETY: caller's contract.
    unsafe { std::ptr::copy_nonoverlapping(src, dst, len) };
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn copy_wc_to_wc_avx2(mut src: *const u8, mut dst: *mut u8, mut len: usize) {
    use std::arch::x86_64::*;
    // SAFETY: AVX2 enabled; all pointer arithmetic stays strictly within `[0..len)`.
    unsafe {
        let misalign = (src as usize) & 31;
        if misalign != 0 {
            let head = (32 - misalign).min(len);
            if head == 16 && ((src as usize) & 15) == 0 {
                let v = _mm_stream_load_si128(src.cast::<__m128i>());
                _mm_storeu_si128(dst.cast::<__m128i>(), v);
            } else {
                std::ptr::copy_nonoverlapping(src, dst, head);
            }
            src = src.add(head);
            dst = dst.add(head);
            len -= head;
        }
        while len >= 64 {
            let v0 = _mm256_stream_load_si256(src.cast::<__m256i>());
            let v1 = _mm256_stream_load_si256(src.add(32).cast::<__m256i>());
            _mm256_storeu_si256(dst.cast::<__m256i>(), v0);
            _mm256_storeu_si256(dst.add(32).cast::<__m256i>(), v1);
            src = src.add(64);
            dst = dst.add(64);
            len -= 64;
        }
        if len >= 32 {
            let v0 = _mm256_stream_load_si256(src.cast::<__m256i>());
            _mm256_storeu_si256(dst.cast::<__m256i>(), v0);
            src = src.add(32);
            dst = dst.add(32);
            len -= 32;
        }
        if len >= 16 {
            let v0 = _mm_stream_load_si128(src.cast::<__m128i>());
            _mm_storeu_si128(dst.cast::<__m128i>(), v0);
            src = src.add(16);
            dst = dst.add(16);
            len -= 16;
        }
        if len > 0 {
            std::ptr::copy_nonoverlapping(src, dst, len);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn copy_wc_to_wc_sse41(mut src: *const u8, mut dst: *mut u8, mut len: usize) {
    use std::arch::x86_64::*;
    // SAFETY: SSE4.1 enabled; all pointer arithmetic stays strictly within `[0..len)`.
    unsafe {
        let misalign = (src as usize) & 15;
        if misalign != 0 {
            let head = (16 - misalign).min(len);
            std::ptr::copy_nonoverlapping(src, dst, head);
            src = src.add(head);
            dst = dst.add(head);
            len -= head;
        }
        while len >= 64 {
            let v0 = _mm_stream_load_si128(src.cast::<__m128i>());
            let v1 = _mm_stream_load_si128(src.add(16).cast::<__m128i>());
            let v2 = _mm_stream_load_si128(src.add(32).cast::<__m128i>());
            let v3 = _mm_stream_load_si128(src.add(48).cast::<__m128i>());
            _mm_storeu_si128(dst.cast::<__m128i>(), v0);
            _mm_storeu_si128(dst.add(16).cast::<__m128i>(), v1);
            _mm_storeu_si128(dst.add(32).cast::<__m128i>(), v2);
            _mm_storeu_si128(dst.add(48).cast::<__m128i>(), v3);
            src = src.add(64);
            dst = dst.add(64);
            len -= 64;
        }
        while len >= 16 {
            let v0 = _mm_stream_load_si128(src.cast::<__m128i>());
            _mm_storeu_si128(dst.cast::<__m128i>(), v0);
            src = src.add(16);
            dst = dst.add(16);
            len -= 16;
        }
        if len > 0 {
            std::ptr::copy_nonoverlapping(src, dst, len);
        }
    }
}

impl std::fmt::Debug for WorldRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldRenderer")
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

/// Vanilla entity hurt flash tint as packed ABGR (`0xAABBGGRR`): R=255, G=0, B=0, A=77
/// so `1 - 77/255 = 178/255` matches vanilla's `HURT_KEEPS`.
pub const VANILLA_HURT_COLOUR: u32 = 0x4D00_00FF;

/// Converts `0xAARRGGBB` (module / UI colour) to packed `0xAABBGGRR` for `unpackUnorm4x8`.
pub const fn argb_to_abgr(argb: u32) -> u32 {
    (argb & 0xFF00_FF00) | ((argb & 0x00FF_0000) >> 16) | ((argb & 0x0000_00FF) << 16)
}

const WORLD_CAMERA_OFFSET: usize = WORLD.offset("camera_offset") as usize * 4;
const WORLD_ATLAS_SIZE: usize = WORLD.offset("atlas_size") as usize * 4;
const WORLD_LIGHTMAP: usize = WORLD.offset("lightmap") as usize * 4;
const WORLD_HURT_COLOUR: usize = WORLD.offset("hurt_colour") as usize * 4;
const SECTION_ORIGIN: usize = SECTION.offset("origin") as usize * 4;
const SECTION_VISIBILITY: usize = SECTION.offset("visibility") as usize * 4;
/// Bytes of one section record.
pub(crate) const SECTION_BYTES: usize = SECTION.bytes() as usize;

fn put(bytes: &mut [u8], at: usize, word: [u8; 4]) {
    bytes[at..at + 4].copy_from_slice(&word);
}

/// Where the terrain's push constants are, in bytes (`terrain_push.glsl`): view-projection
/// matrix, fog colour, camera offset, first section offset, fog lines, atlas texel,
/// unpacked atlas TextureId, and packed `(lightmap, log2(w), log2(h))`.
pub(crate) const PUSH_VIEW_PROJECTION: usize = 0;
pub(crate) const PUSH_FOG_COLOUR: usize = 64;
pub(crate) const PUSH_CAMERA_OFFSET: usize = 80;
pub(crate) const PUSH_SECTIONS: usize = 92;
pub(crate) const PUSH_FOG_ENVIRONMENTAL: usize = 96;
pub(crate) const PUSH_FOG_RENDER_DISTANCE: usize = 104;
pub(crate) const PUSH_ATLAS_TEXEL: usize = 112;
pub(crate) const PUSH_ATLAS: usize = 120;
pub(crate) const PUSH_LIGHTMAP_ATLAS_LOG2: usize = 124;
/// Bytes of the terrain's push constants.
pub(crate) const TERRAIN_PUSH_BYTES: usize = 128;

/// The terrain's push constants for a frame's draws.
#[allow(clippy::too_many_arguments)]
pub(crate) fn terrain_push(
    view_projection: &[f32; 16],
    sections: u32,
    camera_offset: [f32; 3],
    fog: &Fog,
    atlas: TextureId,
    lightmap: TextureId,
    atlas_size: [f32; 2],
) -> [u8; TERRAIN_PUSH_BYTES] {
    let mut push = [0u8; TERRAIN_PUSH_BYTES];
    for (i, c) in view_projection.iter().enumerate() {
        put(&mut push, PUSH_VIEW_PROJECTION + i * 4, c.to_ne_bytes());
    }
    for (i, c) in fog.colour.iter().enumerate() {
        put(&mut push, PUSH_FOG_COLOUR + i * 4, c.to_ne_bytes());
    }
    for (i, c) in camera_offset.iter().enumerate() {
        put(&mut push, PUSH_CAMERA_OFFSET + i * 4, c.to_ne_bytes());
    }
    put(&mut push, PUSH_SECTIONS, sections.to_ne_bytes());
    let [environmental, render_distance] = fog.lines();
    for i in 0..2 {
        put(
            &mut push,
            PUSH_FOG_ENVIRONMENTAL + i * 4,
            environmental[i].to_ne_bytes(),
        );
        put(
            &mut push,
            PUSH_FOG_RENDER_DISTANCE + i * 4,
            render_distance[i].to_ne_bytes(),
        );
        put(
            &mut push,
            PUSH_ATLAS_TEXEL + i * 4,
            (1.0 / atlas_size[i]).to_ne_bytes(),
        );
    }
    put(&mut push, PUSH_ATLAS, atlas.index().to_ne_bytes());
    let lightmap_idx = lightmap.index();
    let w = (atlas_size[0] as u32).max(1);
    let h = (atlas_size[1] as u32).max(1);
    debug_assert!(lightmap_idx <= 0xFFFF && w.is_power_of_two() && h.is_power_of_two());
    let lw = w.trailing_zeros();
    let lh = h.trailing_zeros();
    let packed = (lightmap_idx & 0xFFFF) | ((lw & 0xFF) << 16) | ((lh & 0xFF) << 24);
    put(&mut push, PUSH_LIGHTMAP_ATLAS_LOG2, packed.to_ne_bytes());
    push
}

/// Writes a world record: what every terrain vertex of a frame reads but the camera's
/// matrix, with the entity hurt flash tint in `hurt_colour` (packed ABGR).
pub(crate) fn write_world_record_with_hurt(
    bytes: &mut [u8],
    camera_offset: [f32; 3],
    atlas_size: [f32; 2],
    lightmap: TextureId,
    hurt_colour: u32,
) {
    for (i, c) in camera_offset.iter().enumerate() {
        put(bytes, WORLD_CAMERA_OFFSET + i * 4, c.to_ne_bytes());
    }
    put(bytes, WORLD_ATLAS_SIZE, atlas_size[0].to_ne_bytes());
    put(bytes, WORLD_ATLAS_SIZE + 4, atlas_size[1].to_ne_bytes());
    put(bytes, WORLD_LIGHTMAP, lightmap.index().to_ne_bytes());
    put(bytes, WORLD_HURT_COLOUR, hurt_colour.to_ne_bytes());
}

/// Writes a world record with the vanilla entity hurt tint.
#[cfg(test)]
pub(crate) fn write_world_record(
    bytes: &mut [u8],
    camera_offset: [f32; 3],
    atlas_size: [f32; 2],
    lightmap: TextureId,
) {
    write_world_record_with_hurt(
        bytes,
        camera_offset,
        atlas_size,
        lightmap,
        VANILLA_HURT_COLOUR,
    );
}

/// Writes a frame's world record (with `hurt_colour` in packed ABGR) and its matrix into
/// the frame's data: their word offsets, or `None` if it has no room.
pub(crate) fn write_world_with_hurt(
    frame_data: &mut FrameData,
    view: &View,
    atlas_size: [f32; 2],
    lightmap: TextureId,
    hurt_colour: u32,
) -> Option<(u32, u32)> {
    let (world, bytes) = frame_data.alloc(WORLD.words(), 4)?;
    write_world_record_with_hurt(bytes, view.offset, atlas_size, lightmap, hurt_colour);
    let (matrix, bytes) = frame_data.alloc(WORLD_MATRIX.words(), 4)?;
    for (i, c) in view.view_projection.iter().enumerate() {
        put(bytes, i * 4, c.to_ne_bytes());
    }
    Some((world, matrix))
}

/// Writes a frame's world record (with the vanilla hurt tint) and its matrix into the
/// frame's data: their word offsets, or `None` if it has no room.
pub(crate) fn write_world(
    frame_data: &mut FrameData,
    view: &View,
    atlas_size: [f32; 2],
    lightmap: TextureId,
) -> Option<(u32, u32)> {
    write_world_with_hurt(frame_data, view, atlas_size, lightmap, VANILLA_HURT_COLOUR)
}

/// Writes one section record: where the section's corner is from the camera's block,
/// and how far it has faded in.
#[inline]
pub(crate) fn write_section(bytes: &mut [u8], origin: [i32; 3], visibility: f32) {
    let mut buf = [0u8; SECTION_BYTES];
    put(&mut buf, SECTION_ORIGIN, origin[0].to_ne_bytes());
    put(&mut buf, SECTION_ORIGIN + 4, origin[1].to_ne_bytes());
    put(&mut buf, SECTION_ORIGIN + 8, origin[2].to_ne_bytes());
    put(&mut buf, SECTION_VISIBILITY, visibility.to_ne_bytes());
    bytes[..SECTION_BYTES].copy_from_slice(&buf);
}

/// Creates the block atlas's texture and starts streaming its levels into it (they
/// arrive over the next frames). A full texture table, or as many streams as the upload
/// ring takes at once ([`Error::try_again`]), leave `assets` as they were, to try again
/// in a later frame; otherwise the levels are taken, and on any error the texture is
/// gone again.
pub(crate) fn make_atlas(
    textures: &mut TextureTable,
    uploads: &mut UploadRing,
    assets: &mut WorldAssets,
) -> Result<TextureId, Error> {
    let desc = TextureDesc {
        width: assets.atlas_width,
        height: assets.atlas_height,
        mip_levels: assets.atlas_levels.len() as u32,
        format: vk::Format::R8G8B8A8_UNORM,
    };
    let atlas = textures.create(desc)?;
    // (`stream` would drop the levels with its `Full`.)
    if uploads.streams_full() {
        textures.destroy(atlas);
        return Err(Error::Upload(UploadError::Full));
    }
    if let Err(e) = textures.stream(uploads, atlas, std::mem::take(&mut assets.atlas_levels)) {
        textures.destroy(atlas);
        return Err(Error::Upload(e));
    }
    Ok(atlas)
}

impl WorldRenderer {
    /// Takes the atlas's texture ([`make_atlas`]; the caller's again if this fails),
    /// creates the vertex pool's first page, and starts `workers` meshing threads, and
    /// with `culling` the visibility graph's. Not on a frame's path: behind the screen
    /// that says the world is loading.
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        uploads: &mut UploadRing,
        atlas: TextureId,
        assets: WorldAssets,
        workers: usize,
        culling: bool,
    ) -> Result<WorldRenderer, Error> {
        if !gpu.caps().unified_memory {
            uploads.enable_worker_staging(WORKER_STAGING_BYTES)?;
        }
        let pool_most = most_pool_bytes(gpu);
        let mut pool = BufferPool::new_direct(
            gpu.clone(),
            PoolConfig {
                page_bytes: PAGE_BYTES,
                budget_bytes: POOL_BUDGET,
                low_watermark: PAGE_BYTES / 4,
                high_watermark: PAGE_BYTES + PAGE_BYTES / 2,
                release_after: 240,
                granule: VERTEX_BYTES as u64,
            },
            vk::BufferUsageFlags::VERTEX_BUFFER | vk::BufferUsageFlags::INDEX_BUFFER,
        );
        pool.set_release_after_time(Some(Duration::from_secs(2)));
        pool.set_min_largest_free(512 << 10);
        let mut sort_pool = BufferPool::new_direct(
            gpu.clone(),
            PoolConfig {
                page_bytes: SORT_PAGE_BYTES,
                budget_bytes: SORT_POOL_BUDGET,
                low_watermark: SORT_PAGE_BYTES / 8,
                high_watermark: SORT_PAGE_BYTES,
                release_after: 240,
                granule: 16,
            },
            vk::BufferUsageFlags::INDEX_BUFFER,
        );
        sort_pool.set_release_after_time(Some(Duration::from_secs(2)));
        pool.grow_now()?;
        let indices = pool
            .alloc(INDEX_BYTES + CUBE_INDEX_BYTES, VERTEX_BYTES as u64)
            .map_err(|e| Error::Unsupported(format!("no room for the quad indices: {e:?}")))?;
        let (indices_ready, initial_direct_bytes) = if pool.is_direct()
            && let Some(range) = pool.resolve(indices)
            && !range.mapped.is_null()
        {
            let data = static_indices();
            // SAFETY: freshly allocated range in a coherent mapped pool page; no GPU work reads it yet.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), range.mapped, data.len()) };
            (true, data.len() as u64)
        } else {
            (false, 0)
        };
        let is_igpu = gpu.caps().device_type == vk::PhysicalDeviceType::INTEGRATED_GPU;
        Ok(WorldRenderer {
            atlas,
            atlas_size: [assets.atlas_width as f32, assets.atlas_height as f32],
            animations: assets.animations,
            animate: true,
            animated_at: None,
            animated_stale: 0,
            animated_frame: None,
            animated: Piece::default(),
            visible_animated: 0,
            last_animated_mask: 0,
            has_drawn_terrain: false,
            initial_load_done: false,
            frame_spacing: FrameSpacing::default(),
            lightmap: None,
            lightmap_inputs: LightmapInputs::default(),
            lightmap_rgb: lightmap_rgb_from(&LightmapInputs::default().texels()),
            use_lightmap_lut: !is_igpu,
            drawn_through: if is_igpu {
                facing::DRAWN_THROUGH_IGPU
            } else {
                facing::DRAWN_THROUGH
            },
            prev_view: None,
            drawn_view: None,
            translucent_scratch: TranslucentCoalesceScratch::default(),
            pool,
            sort_pool,
            indices,
            indices_upload: None,
            indices_ready,
            tracker: if culling {
                Tracker::culled(assets.table.clone())
            } else {
                Tracker::new()
            },
            visibility: culling.then(Visibility::start),
            batches: 0,
            settled: 0,
            cell: None,
            session: 0,
            workers: Workers::start(&assets.table, workers),
            worker_count: workers,
            table: assets.table,
            pending: Vec::new(),
            sorted: Vec::new(),
            camera: [0.0; 3],
            removed: Vec::new(),
            block_entities: HashMap::new(),
            far_block_entities: HashSet::new(),
            block_entities_revision: u64::MAX,
            visible_block_entities: Vec::new(),
            landed: Default::default(),
            visible: Vec::new(),
            visible_occlude: Vec::new(),
            visible_cache: None,
            cached_sections: Vec::new(),
            cached_cmds: [Vec::new(), Vec::new()],
            cached_calls: [Vec::new(), Vec::new()],
            cached_stats: [(0, 0, 0); 2],
            cached_translucent_cmds: Vec::new(),
            cached_translucent_calls: Vec::new(),
            cached_translucent_stats: (0, 0, 0, 0),
            cached_tested_cmds: Vec::new(),
            cached_rest_calls: Vec::new(),
            cached_tested_translucent_calls: Vec::new(),
            cached_tested_stats: (0, 0, 0, 0, 0),
            cached_hidden_boxes: Vec::new(),
            cached_hidden_boxed: Vec::new(),
            cached_seen_sections: Vec::new(),
            cached_initial_base: Vec::new(),
            cull_boxes: Vec::new(),
            rest_solid_items: Vec::new(),
            rest_cutout_items: Vec::new(),
            rest_order: Vec::new(),
            visible_order: Vec::new(),
            visible_animated_masks: Vec::new(),
            visible_keys: Vec::new(),
            visible_bucket_buf: Vec::new(),
            translucent_keys: Vec::new(),
            translucent_keys_ready: None,
            translucent_has_coplanar: false,
            work_batch: Vec::new(),
            unsorted: Vec::new(),
            drawn: None,
            translucent_order: Vec::new(),
            translucent_calls: Vec::new(),
            draws: {
                let o = gpu.caps().optional;
                if o.multi_draw_indirect && o.draw_indirect_first_instance {
                    TerrainDraws::Indirect
                } else {
                    TerrainDraws::Direct
                }
            },
            bands: TerrainBands::for_device(gpu.caps().device_type),
            indirect: {
                let o = gpu.caps().optional;
                o.multi_draw_indirect && o.draw_indirect_first_instance
            },
            occlusion: TerrainOcclusion::default(),
            occluding: Occluding::default(),
            tested: None,
            rest_calls: Vec::new(),
            shader: TerrainShader::default(),
            fade_ms: DEFAULT_FADE_MS,
            translucent: true,
            face_culling: true,
            page_order: Vec::new(),
            page_ranks: Vec::new(),
            page_sort_scratch: Vec::new(),
            cutout_order: Vec::new(),
            cutout_items: Vec::new(),
            commands: Vec::new(),
            calls: Vec::new(),
            latencies: [
                LatencySeries::new(),
                LatencySeries::new(),
                LatencySeries::new(),
            ],
            options: MeshOptions {
                shades: [0.5, 1.0, 0.8, 0.8, 0.6, 0.6],
                smooth_lighting: true,
                biome_blend: 2,
                cutout_leaves: true,
                greedy_merge: true,
                group_diagonals: is_igpu,
            },
            colour_maps: assets.colour_maps,
            environment: None,
            biomes: Arc::new(BiomeTints::default()),
            stats: WorldStats::default(),
            direct_upload_bytes: initial_direct_bytes,
            visibility_invalidations: 0,
            hurt_colour: VANILLA_HURT_COLOUR,
            warned_dropped: false,
            broken_sections: 0,
            starved: Vec::new(),
            starved_with: Room::default(),
            warned_envelope: false,
            pool_most,
            pool_envelope: POOL_ENVELOPE,
            pool_budget: POOL_BUDGET,
        })
    }

    /// Takes a resource reload's assets (other packs): the block table and models, the
    /// atlas (a new texture streamed, the old one destroyed), its animations and the
    /// colour maps. Every section's mesh is forgotten, as on a new level, and every
    /// loaded section is meshed again from the new table (vanilla's `allChanged`); the
    /// meshing threads start again with it.
    ///
    /// The new atlas's texture comes made ([`make_atlas`]).
    pub(crate) fn replace_assets(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        atlas: TextureId,
        assets: WorldAssets,
        frame: u64,
    ) {
        // The old threads mesh with the old table: their results are of a session
        // that is over once `clear` has counted on.
        self.workers.stop();
        textures.destroy(std::mem::replace(&mut self.atlas, atlas));
        self.atlas_size = [assets.atlas_width as f32, assets.atlas_height as f32];
        self.animations = assets.animations;
        self.animated_at = None;
        self.animated_stale = 0;
        self.animated_frame = None;
        self.visible_animated = 0;
        self.last_animated_mask = 0;
        self.has_drawn_terrain = false;
        self.initial_load_done = false;
        self.table = assets.table;
        self.colour_maps = assets.colour_maps;
        // The biomes' colours are worked out again from the new maps.
        self.environment = None;
        self.clear(uploads, frame);
        self.tracker.rescan_next();
        self.workers = Workers::start(&self.table, self.worker_count);
    }

    /// Meshes every section again, as after a resource reload but with the same assets
    /// (vanilla's `allChanged` for an option the meshes are made with, as Biome Blend):
    /// the meshes are forgotten and the meshing threads start again.
    pub fn remesh_all(&mut self, uploads: &mut UploadRing, frame: u64) {
        self.workers.stop();
        self.clear(uploads, frame);
        self.tracker.rescan_next();
        self.workers = Workers::start(&self.table, self.worker_count);
    }

    /// Ends the worker threads. They write into the upload ring's staging memory, so
    /// this comes before the ring goes.
    pub fn stop_workers(&mut self) {
        self.workers.stop();
        if let Some(v) = &mut self.visibility {
            v.stop();
        }
    }

    /// Whether one call issues several sections' draws.
    pub fn multi_draws(&self) -> bool {
        self.draws == TerrainDraws::Indirect
    }

    /// Asks for the sections to be drawn this way; a GPU without multi-draw indirect
    /// draws them a page at a time instead. Returns the way they will be drawn.
    pub fn set_draws(&mut self, draws: TerrainDraws) -> TerrainDraws {
        self.draws = match draws {
            TerrainDraws::Indirect if !self.indirect => TerrainDraws::Paged,
            other => other,
        };
        self.draws
    }

    pub fn draws(&self) -> TerrainDraws {
        self.draws
    }

    pub fn set_bands(&mut self, bands: TerrainBands) {
        self.bands = bands;
    }

    pub fn bands(&self) -> TerrainBands {
        self.bands
    }

    /// Asks for sections behind others to be left out or not. A GPU that cannot draw
    /// several commands in one call leaves none out.
    pub fn set_occlusion(&mut self, occlusion: TerrainOcclusion) {
        self.occlusion = occlusion;
    }

    /// Whether a frame may test which sections are hidden ([`Self::draw`]'s `cull`).
    pub(crate) fn may_cull(&self) -> bool {
        self.indirect && self.occlusion != TerrainOcclusion::Off
    }

    /// Whether the upcoming [`Self::draw`] for `frame_number` is expected to run
    /// `CullWrite` (`Testing::Hide`), so callers can choose render-pass attachment load/store
    /// or transient-depth strategies before starting the pass.
    #[inline]
    pub fn will_cull_write(&self, frame_number: u64) -> bool {
        self.may_cull() && self.occluding.testing(self.occlusion, frame_number) == Testing::Hide
    }

    /// The latencies of the meshes installed since the last reset.
    pub fn latencies(&self) -> WorldLatencies {
        WorldLatencies {
            first: self.latencies[FIRST].summary(),
            changed: self.latencies[CHANGED].summary(),
            own: self.latencies[OWN].summary(),
        }
    }

    /// Forgets the latencies so far (a measurement begins).
    pub fn reset_latencies(&mut self) {
        for l in &mut self.latencies {
            l.clear();
        }
    }

    fn note_latency(&mut self, urgent: bool, first: bool, since: Since, frame: u64) {
        let series = match (urgent, first) {
            (true, _) => OWN,
            (false, true) => FIRST,
            (false, false) => CHANGED,
        };
        self.latencies[series].push(since, frame);
    }

    /// Lightweight monotonic counters for per-frame slow-frame diagnostics:
    /// `(meshes_accepted, direct_upload_bytes, visibility_invalidations, translucent_resorts, pool_pages_added)`.
    pub fn diagnostic_counters(&self) -> (u64, u64, u64, u64, u64) {
        (
            self.stats.installed,
            self.direct_upload_bytes,
            self.visibility_invalidations,
            self.stats.sorts,
            u64::from(self.pool.stats().pages_added)
                + u64::from(self.sort_pool.stats().pages_added),
        )
    }

    pub fn stats(&self) -> WorldStats {
        let (sections, meshed, dirty) = self.tracker.counts();
        WorldStats {
            sections,
            meshed,
            dirty,
            tracker: self.tracker.stats(),
            jobs_out: self.workers.jobs_out(),
            pending: self.pending.len(),
            mesh_bytes: self.tracker.all_meshes().map(MeshRange::bytes).sum(),
            sorting: self.workers.sorts_out() + self.sorted.len(),
            animated_sprites: self.animations.len(),
            pool: self.pool.stats(),
            envelope_bytes: self.pool_envelope,
            culling: self.visibility.is_some(),
            reached: self.tracker.reached(),
            hidden: meshed - self.tracker.meshes().count(),
            graph_behind: self.visibility.is_some()
                && (self.settled != self.batches || self.tracker.has_events()),
            ..self.stats
        }
    }

    /// Forgets every section (the session ended, or another began): their meshes are
    /// retired after `frame`, and results still on their way are thrown away.
    pub fn clear(&mut self, uploads: &mut UploadRing, frame: u64) {
        self.tracker.clear(&mut self.removed);
        for m in self.removed.drain(..) {
            retire(
                &mut self.pool,
                &mut self.sort_pool,
                &m,
                Users::until_frame(frame),
            );
        }
        self.reset_level_state(uploads);
        self.tracker = if self.visibility.is_some() {
            Tracker::culled(self.table.clone())
        } else {
            Tracker::new()
        };
    }

    /// Resets per-level streaming, cache, and in-flight worker state when entering a new
    /// session, server, or dimension so stale results are discarded and the new level
    /// loads without steady-gameplay throttling.
    fn reset_level_state(&mut self, uploads: &mut UploadRing) {
        for s in self.sorted.drain(..) {
            if let Some((handle, ticket)) = s.placed {
                let users = ticket.map_or(Users::NONE, |t| uploads.users_of(t));
                self.sort_pool.retire(handle, users);
            }
        }
        self.drawn = None;
        self.drawn_view = None;
        self.translucent_keys_ready = None;
        self.translucent_has_coplanar = false;
        self.prev_view = None;
        self.tested = None;
        if self.visible_cache.take().is_some() {
            self.visibility_invalidations += 1;
        }
        self.visible_animated = 0;
        self.last_animated_mask = 0;
        self.has_drawn_terrain = false;
        self.initial_load_done = false;
        self.block_entities.clear();
        self.far_block_entities.clear();
        self.starved.clear();
        self.block_entities_revision = u64::MAX;
        self.landed.clear();
        for p in self.pending.drain(..) {
            match p.stage {
                Stage::Waiting(_) => {}
                Stage::Writing(r) | Stage::Placing(r) => uploads.release(r),
                Stage::Ready(handle) => {
                    self.pool.retire(handle, Users::NONE);
                }
                Stage::Copying(handle, ticket) => {
                    self.pool.retire(handle, uploads.users_of(ticket));
                }
            }
        }
        // The next frame tells the graph where the camera is, whatever it knew.
        self.cell = None;
        self.session += 1;
    }

    /// Sets what meshes are shaded and tinted by: the dimension's cardinal light and
    /// its biomes' colours. A change makes every mesh out of date; a dimension change,
    /// which is when it happens, empties them anyway.
    pub fn set_environment(&mut self, environment: &Arc<Environment>) {
        if self
            .environment
            .as_ref()
            .is_some_and(|e| Arc::ptr_eq(e, environment))
        {
            return;
        }
        self.options.shades = environment.cardinal_light.shades();
        self.biomes = Arc::new(BiomeTints::new(&self.colour_maps, &environment.biomes));
        self.environment = Some(environment.clone());
    }

    /// Sets the entity hurt flash tint (packed ABGR) written into the world record.
    pub fn set_hurt_colour_abgr(&mut self, abgr: u32) {
        self.hurt_colour = abgr;
    }

    /// Whether the translucent layer is drawn. It applies from the next frame.
    pub fn set_translucent(&mut self, on: bool) {
        self.translucent = on;
    }

    /// Whether the groups of a section's solid and cutout quads that face away from the
    /// camera are left out of the frame (on unless said otherwise). The picture is the
    /// same either way. It applies from the next frame.
    pub fn set_face_culling(&mut self, on: bool) {
        self.face_culling = on;
    }

    /// How the terrain's texels are filtered. It applies from the next frame.
    pub fn set_shader(&mut self, shader: TerrainShader) {
        self.shader = shader;
    }

    /// How long a section takes to fade in once it has a mesh, in milliseconds (750
    /// unless said otherwise; 0: it is there at once).
    pub fn set_fade_ms(&mut self, ms: u32) {
        self.fade_ms = ms;
    }

    /// Biome Blend: how many columns each way a biome colour is the mean over (2 unless
    /// said otherwise, 7 at most). To be set before anything is meshed.
    pub fn set_biome_blend(&mut self, radius: u8) {
        self.options.biome_blend = radius.min(MAX_BLEND_RADIUS);
    }

    pub fn biome_blend(&self) -> u8 {
        self.options.biome_blend
    }

    /// Smooth Lighting (on unless said otherwise). To be set before anything is meshed:
    /// meshes made before a change keep the lighting they were made with.
    pub fn set_smooth_lighting(&mut self, smooth: bool) {
        self.options.smooth_lighting = smooth;
    }

    pub fn smooth_lighting(&self) -> bool {
        self.options.smooth_lighting
    }

    /// Creates the light map, or rewrites it when its inputs changed.
    fn update_lightmap(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        inputs: LightmapInputs,
    ) {
        match self.lightmap {
            None => {
                let texels = inputs.texels();
                let desc = TextureDesc::rgba8(lightmap::SIZE, lightmap::SIZE);
                if let Ok(id) = textures.create_with(
                    uploads,
                    desc,
                    &[&texels],
                    ruthenium_gpu::Arrival::NextFrame,
                ) {
                    self.lightmap = Some(id);
                    self.lightmap_inputs = inputs;
                    self.lightmap_rgb = lightmap_rgb_from(&texels);
                }
            }
            Some(id) if inputs != self.lightmap_inputs => {
                let texels = inputs.texels();
                let whole = ruthenium_gpu::ImageRegion::whole_mip(
                    vk::Extent2D {
                        width: lightmap::SIZE,
                        height: lightmap::SIZE,
                    },
                    0,
                );
                // Full or not ready: the old light stays for another frame.
                if textures.update(uploads, id, &[(whole, &texels)]).is_ok() {
                    self.lightmap_inputs = inputs;
                    self.lightmap_rgb = lightmap_rgb_from(&texels);
                }
            }
            Some(_) => {}
        }
    }

    /// CPU copy of the active 16×16 lightmap (`0x00BB_GGRR` per `(sky << 4) | block`).
    pub fn lightmap_rgb(&self) -> &[u32; 256] {
        &self.lightmap_rgb
    }
}

/// Packs the 16×16 RGBA8 lightmap texels into `[u32; 256]` (`0x00BB_GGRR`, indexed by
/// `(sky << 4) | block`) for CPU-side model/sign lightmap prefetching.
fn lightmap_rgb_from(texels: &[u8]) -> [u32; 256] {
    let mut out = [0x00FF_FFFFu32; 256];
    for (dst, rgba) in out.iter_mut().zip(texels.as_chunks::<4>().0) {
        *dst = u32::from_le_bytes([rgba[0], rgba[1], rgba[2], 0]);
    }
    out
}

impl WorldRenderer {
    /// Drains stale worker results and maintains the terrain buffer pool while no world
    /// is drawn (e.g. after returning to the title screen) so retired 4 MiB pages release.
    pub fn maintain_idle(&mut self, uploads: &UploadRing) {
        while self.workers.try_recv().is_some() {}
        let completed = uploads.completed();
        self.pool.maintain(&completed);
        if self.sort_pool.is_active() {
            self.sort_pool.maintain(&completed);
        }
    }

    /// The part of a frame's work that stages uploads: before the frame's
    /// `UploadRing::record`. Takes in what changed in the level, takes finished meshes
    /// from the workers, moves results towards their pages and hands out new jobs.
    /// `frame` is the frame being recorded, `camera` where the world is seen from and
    /// `view_distance` how many chunks far.
    #[allow(clippy::too_many_arguments, dead_code)]
    pub fn update(
        &mut self,
        scene: &Scene,
        camera: &CameraPose,
        view_distance: i32,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        lightmap: LightmapInputs,
        frame: u64,
    ) {
        self.update_with_frame(
            scene,
            None,
            camera,
            view_distance,
            textures,
            uploads,
            lightmap,
            frame,
        );
    }

    /// Like [`Self::update`], accepting an already-fetched `frame_state` to avoid locking
    /// `scene.frame()` when checking spectator mode for cave culling.
    #[allow(clippy::too_many_arguments)]
    pub fn update_with_frame(
        &mut self,
        scene: &Scene,
        frame_state: Option<&Frame>,
        camera: &CameraPose,
        view_distance: i32,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        lightmap: LightmapInputs,
        frame: u64,
    ) {
        profiling::scope!("world_update");
        // The terrain's memory follows the view distance (every frame: a budget made
        // smaller takes hold as pages empty).
        self.pool_envelope = pool_envelope(view_distance);
        self.pool_budget = pool_budget(view_distance, self.pool_most);
        self.pool.set_budget(self.pool_budget);
        let block = camera.position.map(|c| c.floor() as i32);
        let section: SectionKey = block.map(|b| b >> 4);
        self.camera = camera.position;
        self.tracker.set_clock(Since {
            at: Instant::now(),
            frame,
        });
        if self.visibility.as_ref().is_some_and(Visibility::is_gone) {
            // Nothing says any more what the camera reaches: without the graph every
            // section is meshed, and drawn if it is in view.
            eprintln!("[render] the visibility graph's thread is gone; cave culling is off");
            self.visibility = None;
            self.remesh_all(uploads, frame);
        }
        // What the graph reaches now, before work is handed out by it.
        if let Some(v) = &self.visibility {
            while let Some(delta) = v.poll() {
                self.tracker.reach(&delta);
                self.settled = delta.seq;
                self.stats.graph_updates += 1;
                self.stats.graph_walks += u64::from(delta.full);
                self.stats.graph_micros += u64::from(delta.micros);
                self.stats.slowest_graph_micros = self.stats.slowest_graph_micros.max(delta.micros);
            }
        }
        // What this frame learns goes to the graph in one batch, at its end.
        self.tracker.set_batch(self.batches + 1);
        self.update_lightmap(textures, uploads, lightmap);
        let completed = uploads.completed();
        self.pool.maintain(&completed);
        if self.sort_pool.is_active() || !self.sorted.is_empty() {
            self.sort_pool.maintain(&completed);
        }
        // On unified-memory GPUs, gradually evacuate sparse tail pages (1 section/frame)
        // so flight churn doesn't pin an 8 MiB page with a handful of stray meshes.
        if self.pool.is_direct() {
            self.evacuate_sparse_tail(frame);
        }
        let reserved = self.pool.reserved_bytes();
        let short = evict_bytes(&self.pool.stats(), self.pool_budget);
        if short > 0 {
            self.removed.clear();
            self.tracker
                .evict_hidden(section, short, MeshRange::bytes, &mut self.removed);
            for m in self.removed.drain(..) {
                retire(
                    &mut self.pool,
                    &mut self.sort_pool,
                    &m,
                    Users::until_frame(frame),
                );
            }
        }
        if !self.starved.is_empty() && room_again(self.starved_with, self.room()) {
            for key in self.starved.drain(..) {
                self.tracker.retry(key);
            }
        }
        if reserved > self.pool_envelope && !self.warned_envelope {
            self.warned_envelope = true;
            eprintln!(
                "[render] the terrain's buffers hold {} MiB, more than the {} MiB planned for them",
                reserved >> 20,
                self.pool_envelope >> 20
            );
        }
        if !self.indices_ready
            && self.indices_upload.is_none()
            && let Some(range) = self.pool.resolve(self.indices)
        {
            // Full for now: the next frame tries again.
            self.indices_upload = uploads
                .upload_buffer(range.buffer, range.offset, &static_indices())
                .ok();
        }
        let epoch_changed = self.tracker.sync(scene, &mut self.removed);
        // (`Options.getEffectiveRenderDistance`.)
        let server_view = frame_state.map_or(0, |f| f.server_view);
        let within = if server_view > 0 {
            view_distance.min(server_view)
        } else {
            view_distance
        };
        self.tracker.forget_left(section, within);
        for m in self.removed.drain(..) {
            retire(
                &mut self.pool,
                &mut self.sort_pool,
                &m,
                Users::until_frame(frame),
            );
        }
        if epoch_changed {
            self.reset_level_state(uploads);
        }

        while let Some(done) = self.workers.try_recv() {
            let done = match done {
                Done::Meshed(done) => *done,
                Done::Sorted(sorted) => {
                    if sorted.session == self.session {
                        self.sorted.push(PendingSort {
                            sorted,
                            deferred_frames: 0,
                            placed: None,
                        });
                    }
                    continue;
                }
                Done::MeshBroke { session, stamp } => {
                    if session == self.session && self.tracker.accept(scene, &stamp) {
                        self.mesh_broke(*stamp);
                    }
                    continue;
                }
                // (The mesh stays marked as being sorted: trying again would break again.)
                Done::SortBroke => continue,
            };
            if done.session != self.session {
                continue;
            }
            self.stats.mesh_micros += done.micros;
            self.stats.slowest_mesh_micros = self.stats.slowest_mesh_micros.max(done.micros);
            if !self.tracker.accept(scene, &done.stamp) {
                continue;
            }
            let key = done.stamp.section;
            if reaches_far(&done.block_entities) {
                self.far_block_entities.insert(key);
            } else {
                self.far_block_entities.remove(&key);
            }
            if done.block_entities.is_empty() {
                self.block_entities.remove(&key);
            } else {
                self.block_entities.insert(key, done.block_entities);
            }
            let Some(bounds) = done.mesh.bounds else {
                // Nothing to draw there: that is its mesh.
                self.note_installed(&done.mesh, 0, Instant::now());
                self.note_latency(done.urgent, done.first, done.since, frame);
                if let Some(old) = self.tracker.install(done.stamp, None) {
                    retire(
                        &mut self.pool,
                        &mut self.sort_pool,
                        &old,
                        Users::until_frame(frame),
                    );
                }
                self.tracker.connect(key, done.mesh.connectivity, true);
                continue;
            };
            // What the mesh opens is reached while it is on its way to the GPU; what
            // it closes stays reached until it is drawn.
            self.tracker.connect(key, done.mesh.connectivity, false);
            self.stats.translucent_quads += u64::from(done.mesh.translucent_quads);
            self.stats.out_of_range += u64::from(done.mesh.out_of_range);
            let bytes = done.bytes;
            self.pending.push(Pending {
                stamp: done.stamp,
                urgent: done.urgent,
                first: done.first,
                known: done.since,
                bytes: bytes.len() as u64,
                vertex_bytes: done.vertex_bytes,
                solid_quads: done.mesh.solid_quads,
                cutout_quads: done.mesh.cutout_quads,
                facings: done.mesh.facings,
                translucent_quads: done.mesh.translucent_quads,
                translucent_merged: done.mesh.translucent_merged,
                translucent_indices: done.index_count,
                centres: done.centres,
                sides: done.sides,
                sorted_at: done.sorted_at,
                sorted_from: done.sorted_from,
                bounds,
                animated: done.mesh.animated,
                connectivity: done.mesh.connectivity,
                since: Instant::now(),
                deferred_frames: 0,
                stage: Stage::Waiting(bytes),
            });
        }

        let budget_active = self.initial_load_done && uploads.phase() == UploadPhase::Gameplay;
        let shares = self.frame_spacing.shares(Instant::now());
        let mesh_cap = DISCRETIONARY_MESH_CAP * shares;
        let byte_cap = shares as u64
            * if self.pool.is_direct() {
                DISCRETIONARY_DIRECT_BYTES
            } else {
                DISCRETIONARY_STAGE_BYTES
            };
        // Pass 1: advance urgent player edits and every already-in-flight entry first so
        // edits never wait and finished worker-staging reservations are released before
        // new `Stage::Waiting` meshes ask for room.
        let mut i = 0;
        while i < self.pending.len() {
            let p = &self.pending[i];
            if !p.urgent && matches!(p.stage, Stage::Waiting(_)) {
                i += 1;
                continue;
            }
            if self.advance(i, uploads) {
                i += 1;
            } else {
                self.pending.swap_remove(i);
            }
        }
        // Pass 2: admit discretionary `Stage::Waiting` meshes. During initial load, admit
        // everything (`first` meshes ahead of remeshes). During steady gameplay, prioritise
        // oldest-deferred entries first within the smooth per-frame cap (always admitting
        // >= 1 mesh so oversized sections cannot starve) rather than dumping overdue waves.
        if !budget_active {
            for first_only in [true, false] {
                let mut i = 0;
                while i < self.pending.len() {
                    let p = &self.pending[i];
                    if !matches!(p.stage, Stage::Waiting(_)) || p.first != first_only {
                        i += 1;
                        continue;
                    }
                    if self.advance(i, uploads) {
                        i += 1;
                    } else {
                        self.pending.swap_remove(i);
                    }
                }
            }
        } else {
            let mut disc_count = 0usize;
            let mut disc_bytes = 0u64;
            while disc_count == 0 || (disc_count < mesh_cap && disc_bytes < byte_cap) {
                let best = self
                    .pending
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        matches!(p.stage, Stage::Waiting(_))
                            && (disc_count == 0 || disc_bytes.saturating_add(p.bytes) <= byte_cap)
                    })
                    .max_by_key(|(idx, p)| {
                        (
                            p.deferred_frames >= 2,
                            p.first,
                            p.deferred_frames,
                            std::cmp::Reverse(*idx),
                        )
                    })
                    .map(|(idx, _)| idx);
                let Some(idx) = best else {
                    break;
                };
                let bytes = self.pending[idx].bytes;
                if !self.advance(idx, uploads) {
                    self.pending.swap_remove(idx);
                    continue;
                }
                if matches!(self.pending[idx].stage, Stage::Waiting(_)) {
                    // Pool is growing or upload staging is full: retry next frame.
                    break;
                }
                disc_count += 1;
                disc_bytes = disc_bytes.saturating_add(bytes);
            }
            for p in &mut self.pending {
                if matches!(p.stage, Stage::Waiting(_)) {
                    p.deferred_frames = p.deferred_frames.saturating_add(1);
                }
            }
        }
        self.place_sorts(uploads, budget_active);
        if !self.initial_load_done
            && self.has_drawn_terrain
            && self.tracker.counts().2 == 0
            && self.workers.jobs_out() == 0
            && self.pending.is_empty()
        {
            self.initial_load_done = true;
        }

        let limit = self.workers.thread_count() * JOBS_PER_WORKER * shares;
        self.work_batch.clear();
        loop {
            let urgent_waiting = self.tracker.has_urgent();
            let job_cap = if urgent_waiting {
                limit + URGENT_HEADROOM
            } else {
                limit
            };
            let pending_cap = if urgent_waiting {
                MAX_PENDING * shares + URGENT_HEADROOM
            } else {
                MAX_PENDING * shares
            };
            let queued = self.workers.jobs_out() + self.work_batch.len();
            if queued >= job_cap || queued + self.pending.len() >= pending_cap {
                break;
            }
            let Some(job) = self.tracker.next_job(scene, section) else {
                break;
            };
            self.work_batch.push(Work::Mesh {
                job: Box::new(job),
                options: self.options,
                biomes: self.biomes.clone(),
                camera: camera.position,
                session: self.session,
            });
        }
        self.workers.push_batch(&mut self.work_batch);

        if let Some(v) = &self.visibility {
            // A spectator inside a solid block sees through everything.
            let inside = || {
                scene
                    .with_terrain(|t| t.probe(block))
                    .is_some_and(|p| self.table.is_solid(p.block))
            };
            let spectator = match frame_state {
                Some(f) => f.player.game_type == SPECTATOR,
                None => scene
                    .frame()
                    .is_some_and(|f| f.player.game_type == SPECTATOR),
            };
            let camera = Camera {
                position: camera.position,
                smart: !(spectator && inside()),
                view_distance,
            };
            let cell = camera.cell();
            if self.tracker.has_events() || self.cell != Some(cell) {
                self.cell = Some(cell);
                self.batches += 1;
                v.send(Batch {
                    seq: self.batches,
                    camera,
                    events: self.tracker.take_events(),
                });
            }
        }
    }

    /// The translucent quads a new order is for, if their mesh is still the one drawn
    /// (does not bump `tracker.revision`; callers maintain `VisibleCache` directly).
    fn sorting_mesh<'t>(
        tracker: &'t mut Tracker<MeshRange>,
        sorted: &Sorted,
    ) -> Option<&'t mut Translucent> {
        tracker
            .mesh_mut_quiet(sorted.key)
            .filter(|m| m.handle == sorted.mesh)
            .and_then(|m| m.translucent.as_deref_mut())
    }

    /// Gives every new order that has none a range of its own and records the copy into
    /// it: into this frame, so that the frame may draw with it. During steady gameplay,
    /// spreads discretionary re-sort bursts across frames oldest-first within a smooth cap.
    fn place_sorts(&mut self, uploads: &mut UploadRing, budget_active: bool) {
        let mut i = 0;
        while i < self.sorted.len() {
            // The mesh was replaced meanwhile: the new one came with its own order.
            if self.sorted[i].placed.is_none()
                && Self::sorting_mesh(&mut self.tracker, &self.sorted[i].sorted).is_none()
            {
                self.sorted.swap_remove(i);
            } else {
                i += 1;
            }
        }
        let mut placed_count = 0usize;
        let mut placed_bytes = 0u64;
        while !budget_active
            || placed_count == 0
            || (placed_count < DISCRETIONARY_SORT_CAP && placed_bytes < DISCRETIONARY_SORT_BYTES)
        {
            let best = self
                .sorted
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.placed.is_none()
                        && (!budget_active
                            || placed_count == 0
                            || placed_bytes.saturating_add(s.sorted.indices.len() as u64)
                                <= DISCRETIONARY_SORT_BYTES)
                })
                .max_by_key(|(idx, s)| (s.deferred_frames, std::cmp::Reverse(*idx)))
                .map(|(idx, _)| idx);
            let Some(i) = best else {
                break;
            };
            let bytes = self.sorted[i].sorted.indices.len() as u64;
            let placed = match self.sort_pool.alloc(bytes, 16) {
                Ok(handle) => {
                    let range = self.sort_pool.resolve(handle).expect("just allocated");
                    if !range.mapped.is_null() {
                        let data = &self.sorted[i].sorted.indices;
                        // SAFETY: newly allocated range in a coherent mapped pool page; no GPU work reads it yet.
                        unsafe {
                            std::ptr::copy_nonoverlapping(data.as_ptr(), range.mapped, data.len())
                        };
                        self.direct_upload_bytes += data.len() as u64;
                        Ok((handle, None))
                    } else {
                        match uploads.upload_buffer_with(
                            range.buffer,
                            range.offset,
                            &self.sorted[i].sorted.indices,
                            Urgency::Edit,
                        ) {
                            Ok(ticket) => Ok((handle, Some(ticket))),
                            Err(e) => {
                                self.sort_pool.retire(handle, Users::NONE);
                                Err(matches!(e, UploadError::Full))
                            }
                        }
                    }
                }
                Err(e) => Err(matches!(e, PoolError::Growing)),
            };
            match placed {
                Ok(placed) => {
                    let s = &mut self.sorted[i];
                    s.placed = Some(placed);
                    s.sorted.indices = Vec::new();
                    placed_count += 1;
                    placed_bytes = placed_bytes.saturating_add(bytes);
                }
                // No room this frame: the next one asks again.
                Err(true) => break,
                // No room at all: the section keeps the order it has, and is asked
                // again only when the camera has moved on.
                Err(false) => {
                    let s = self.sorted.swap_remove(i).sorted;
                    if let Some(t) = Self::sorting_mesh(&mut self.tracker, &s) {
                        t.sorting = false;
                        t.sorted_at = s.sorted_at;
                        t.sorted_from = s.sorted_from;
                    }
                }
            }
        }
        if budget_active {
            for s in &mut self.sorted {
                if s.placed.is_none() {
                    s.deferred_frames = s.deferred_frames.saturating_add(1);
                }
            }
        }
    }

    fn room(&self) -> Room {
        Room {
            free: self.pool.stats().free_bytes,
            budget: self.pool_budget,
        }
    }

    fn note_installed(&mut self, mesh: &SectionMesh, bytes: u64, since: Instant) {
        self.stats.installed += 1;
        self.stats.installed_quads += u64::from(mesh.quads());
        self.stats.installed_bytes += bytes;
        self.stats.slowest_install_ms = self
            .stats
            .slowest_install_ms
            .max(since.elapsed().as_secs_f32() * 1e3);
    }

    /// The terrain's memory is used up: the section goes without this mesh until there is
    /// more room than now.
    fn starve(&mut self, p: usize) {
        self.starved.push(self.pending[p].stamp.section);
        self.starved_with = self.room();
        self.drop_for_memory(p, "the terrain's memory budget is used up");
    }

    fn drop_for_memory(&mut self, p: usize, why: &str) {
        self.stats.dropped += 1;
        if !std::mem::replace(&mut self.warned_dropped, true) {
            eprintln!(
                "[render] a section's mesh of {} KiB is not drawn: {why}",
                self.pending[p].bytes >> 10
            );
        }
        // Its section keeps what it draws now and is not meshed again for this state
        // of the level: trying again would only fail again.
        let stamp = self.pending[p].stamp.clone();
        self.tracker.keep(stamp);
    }

    /// A section's job broke: it keeps what it draws now and is not meshed again for this
    /// state of the level, where it would only break again. What lies behind it is not
    /// left out for the want of its mesh.
    fn mesh_broke(&mut self, stamp: Stamp) {
        /// Sections named in the log at most.
        const NAMED: u32 = 20;
        self.broken_sections = self.broken_sections.saturating_add(1);
        let key = stamp.section;
        if self.broken_sections <= NAMED {
            let [x, y, z] = key.map(|s| s * 16);
            eprintln!("[render] the section at {x} {y} {z} could not be meshed");
        }
        self.tracker.keep(stamp);
        self.tracker.connect(key, Connectivity::default(), true);
    }

    /// Allocates a mesh range from the lowest terrain buffer page with room, preserving
    /// nearest-first distance-ring locality for front-to-back Early-Z / Hi-Z efficiency.
    fn alloc_mesh_range(&mut self, _key: SectionKey, size: u64) -> Result<RangeHandle, PoolError> {
        self.pool.alloc(size, VERTEX_BYTES as u64)
    }

    /// Relocates at most one meshed section off a sparse tail page onto a lower page
    /// (unified memory only) so empty pages can be released back to Vulkan.
    fn evacuate_sparse_tail(&mut self, frame: u64) {
        let Some(tail) = self.pool.sparse_tail_page(1 << 20) else {
            return;
        };
        let Some(key) = self.tracker.find_mesh_key_prefer_hidden(|m| {
            m.page == tail && m.translucent.as_ref().is_none_or(|t| !t.sorting)
        }) else {
            return;
        };
        let Some((old_handle, old_range)) = self
            .tracker
            .mesh(key)
            .and_then(|m| self.pool.resolve(m.handle).map(|r| (m.handle, r)))
        else {
            return;
        };
        if old_range.mapped.is_null() {
            return;
        }
        let Ok(new_handle) = self.pool.alloc(old_range.size, VERTEX_BYTES as u64) else {
            return;
        };
        let Some(new_range) = self.pool.resolve(new_handle) else {
            self.pool.retire(new_handle, Users::NONE);
            return;
        };
        if new_range.page >= tail || new_range.mapped.is_null() {
            self.pool.retire(new_handle, Users::NONE);
            return;
        }
        // SAFETY: both ranges are persistently mapped coherent pages; `new_range` is freshly
        // allocated and not yet referenced by any GPU command, and `old_range` is immutable.
        // Uses streaming WC loads (`VMOVNTDQA`/`MOVNTDQA`) to avoid uncached WC read stalls.
        unsafe {
            copy_wc_to_wc(old_range.mapped, new_range.mapped, old_range.size as usize);
        }
        if let Some(mesh) = self.tracker.mesh_mut_quiet(key)
            && mesh.handle == old_handle
        {
            mesh.handle = new_handle;
            mesh.buffer = new_range.buffer;
            mesh.page = new_range.page;
            mesh.first_vertex = (new_range.offset / VERTEX_BYTES as u64) as u32;
            if let Some(t) = &mut mesh.translucent
                && t.own.is_none()
            {
                let elem = if t.indices.wide { 4u64 } else { 2u64 };
                let inline_off = u64::from(t.indices.first) * elem - old_range.offset;
                t.indices.buffer = new_range.buffer;
                t.indices.first = ((new_range.offset + inline_off) / elem) as u32;
            }
            self.pool.retire(old_handle, Users::until_frame(frame));
            // Only invalidate `VisibleCache` if the relocated section is currently in `visible`.
            if self.visible_cache.is_some() {
                let (old_slot, old_gen) = (old_handle.slot(), old_handle.generation());
                if self
                    .visible_occlude
                    .iter()
                    .any(|m| m.slot == old_slot && m.generation == old_gen)
                {
                    self.visible_cache = None;
                    self.visibility_invalidations += 1;
                }
            }
            return;
        }
        self.pool.retire(new_handle, Users::NONE);
    }

    /// Moves a waiting result one stage on if it can go. `false`: it is done with (its
    /// section was given up or dropped) and leaves the list.
    fn advance(&mut self, p: usize, uploads: &mut UploadRing) -> bool {
        let urgent = self.pending[p].urgent;
        let key = self.pending[p].stamp.section;
        let urgency = if urgent {
            Urgency::Edit
        } else {
            Urgency::Normal
        };
        if let Stage::Waiting(bytes) = &mut self.pending[p].stage {
            if bytes.len() as u64 > PAGE_BYTES {
                self.drop_for_memory(p, "it is larger than a buffer page");
                return false;
            }
            // On unified-memory GPUs, write directly into the persistently mapped
            // coherent DEVICE_LOCAL page, bypassing staging and vkCmdCopyBuffer.
            if self.pool.is_direct() {
                let len = bytes.len() as u64;
                let handle = match self.alloc_mesh_range(key, len) {
                    Ok(h) => h,
                    Err(PoolError::Growing) => return true,
                    Err(PoolError::Full | PoolError::TooLarge) => {
                        self.starve(p);
                        return false;
                    }
                };
                let range = self.pool.resolve(handle).expect("just allocated");
                if !range.mapped.is_null() {
                    let Stage::Waiting(bytes) = &self.pending[p].stage else {
                        unreachable!()
                    };
                    // SAFETY: freshly allocated range in a coherent mapped pool page; no GPU work reads it yet.
                    unsafe {
                        std::ptr::copy_nonoverlapping(bytes.as_ptr(), range.mapped, bytes.len())
                    };
                    self.direct_upload_bytes += bytes.len() as u64;
                    self.pending[p].stage = Stage::Ready(handle);
                    return true;
                }
                self.pool.retire(handle, Users::NONE);
            }
            // Skip the 1-frame worker-staging round-trip for player edits and small meshes:
            // stage directly into the upload ring and record the copy in the same frame.
            let direct_stage = match &self.pending[p].stage {
                Stage::Waiting(bytes) => urgent || bytes.len() <= DIRECT_STAGE_BYTES,
                _ => false,
            };
            if direct_stage {
                let len = self.pending[p].bytes;
                let handle = match self.alloc_mesh_range(key, len) {
                    Ok(h) => h,
                    Err(PoolError::Growing) => return true,
                    Err(PoolError::Full | PoolError::TooLarge) => {
                        self.starve(p);
                        return false;
                    }
                };
                let range = self.pool.resolve(handle).expect("just allocated");
                let Stage::Waiting(bytes) = &self.pending[p].stage else {
                    unreachable!()
                };
                match uploads.upload_buffer_with(range.buffer, range.offset, bytes, urgency) {
                    Ok(ticket) => {
                        self.pending[p].stage = Stage::Copying(handle, ticket);
                        return true;
                    }
                    Err(UploadError::Full) => {
                        self.pool.retire(handle, Users::NONE);
                        return true;
                    }
                    Err(_) => {
                        self.pool.retire(handle, Users::NONE);
                        self.drop_for_memory(p, "it is larger than the staging buffer");
                        return false;
                    }
                }
            }
            let len = self.pending[p].bytes;
            match uploads.reserve(len, urgency) {
                Ok((reservation, writer)) => {
                    let Stage::Waiting(bytes) = &mut self.pending[p].stage else {
                        unreachable!()
                    };
                    let bytes = std::mem::take(bytes);
                    self.workers.push(Work::Fill { writer, bytes });
                    self.pending[p].stage = Stage::Writing(reservation);
                }
                // No slice for now: the next frame asks again.
                Err(UploadError::Full) => {}
                Err(_) => {
                    self.drop_for_memory(p, "it is larger than the staging buffer");
                    return false;
                }
            }
            return true;
        }
        if let Stage::Writing(r) = self.pending[p].stage {
            match uploads.reservation(r) {
                ReservationState::Writing => return true,
                ReservationState::Complete { .. } => self.pending[p].stage = Stage::Placing(r),
                ReservationState::Abandoned | ReservationState::Gone => {
                    uploads.release(r);
                    self.tracker.give_up(self.pending[p].stamp.section);
                    return false;
                }
            }
        }
        if let Stage::Placing(r) = self.pending[p].stage {
            let handle = match self.alloc_mesh_range(key, self.pending[p].bytes) {
                Ok(h) => h,
                // A page is on its way.
                Err(PoolError::Growing) => return true,
                Err(PoolError::Full | PoolError::TooLarge) => {
                    uploads.release(r);
                    self.starve(p);
                    return false;
                }
            };
            let range = self.pool.resolve(handle).expect("just allocated");
            match uploads.copy_reserved(r, range.buffer, range.offset, urgency) {
                Ok(ticket) => {
                    uploads.release(r);
                    self.pending[p].stage = Stage::Copying(handle, ticket);
                }
                // The batch's copy list is full: the next frame tries again.
                Err(UploadError::Full | UploadError::NotReady) => {
                    self.pool.retire(handle, Users::NONE);
                }
                Err(_) => {
                    self.pool.retire(handle, Users::NONE);
                    uploads.release(r);
                    self.tracker.give_up(self.pending[p].stamp.section);
                    return false;
                }
            }
        }
        true
    }

    /// The part of a frame's work that needs to know what the frame may read: after its
    /// `UploadRing::record`. Puts the meshes whose copies have arrived in place of their
    /// sections' old ones.
    pub fn install_ready(&mut self, scene: &Scene, uploads: &UploadRing, frame: u64) {
        if !self.indices_ready {
            self.indices_ready = self.indices_upload.is_some_and(|t| uploads.is_ready(t));
        }
        let mut i = 0;
        while i < self.pending.len() {
            let (handle, ticket) = match self.pending[i].stage {
                Stage::Ready(handle) => (handle, None),
                Stage::Copying(handle, ticket) if uploads.is_ready(ticket) => {
                    (handle, Some(ticket))
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            let p = self.pending.swap_remove(i);
            let range = self.pool.resolve(handle).expect("a live range");
            // The level may have changed since the result came back.
            if !self.tracker.accept(scene, &p.stamp) {
                let users = ticket.map_or(Users::NONE, |t| uploads.users_of(t));
                self.pool.retire(handle, users);
                continue;
            }
            let wide = p.translucent_quads as usize > sort::NARROW_QUADS;
            let mesh = MeshRange {
                handle,
                buffer: range.buffer,
                page: range.page,
                first_vertex: (range.offset / VERTEX_BYTES as u64) as u32,
                solid_quads: p.solid_quads,
                cutout_quads: p.cutout_quads,
                facings: p.facings,
                bounds: p.bounds,
                animated: p.animated,
                translucent: (p.translucent_quads > 0).then(|| {
                    let single_plane = sort::single_plane_side(&p.centres, &p.sides);
                    let plane = sort::coplanar_key(p.stamp.section, single_plane, &p.centres);
                    // A single-sided 1-quad section never resorts: drop its CPU arrays.
                    let (centres, sides) = if single_plane == Some(sort::SIDE_FRONT) {
                        (Arc::from([]), Arc::from([]))
                    } else {
                        (p.centres, p.sides)
                    };
                    Box::new(Translucent {
                        quads: p.translucent_quads,
                        merged: p.translucent_merged,
                        single_plane,
                        plane,
                        index_count: p.translucent_indices,
                        indices: IndexRange {
                            buffer: range.buffer,
                            first: ((range.offset + p.vertex_bytes) / if wide { 4 } else { 2 })
                                as u32,
                            wide,
                        },
                        own: None,
                        centres,
                        sides,
                        sorted_at: p.sorted_at,
                        sorted_from: p.sorted_from,
                        sorting: false,
                    })
                }),
            };
            self.stats.installed += 1;
            self.stats.installed_quads +=
                u64::from(p.solid_quads + p.cutout_quads + p.translucent_quads);
            self.stats.installed_bytes += p.bytes;
            self.stats.slowest_install_ms = self
                .stats
                .slowest_install_ms
                .max(p.since.elapsed().as_secs_f32() * 1e3);
            self.note_latency(p.urgent, p.first, p.known, frame);
            let key = p.stamp.section;
            let bounds = mesh.bounds;
            if let Some(old) = self
                .tracker
                .install_with_bounds(p.stamp, Some(mesh), bounds)
            {
                // Frames up to the one before this may have drawn it.
                retire(
                    &mut self.pool,
                    &mut self.sort_pool,
                    &old,
                    Users::until_frame(frame),
                );
            }
            self.tracker.connect(key, p.connectivity, true);
        }
        // New orders whose copies this frame may read (or direct-written ranges).
        let mut i = 0;
        while i < self.sorted.len() {
            let Some((handle, ticket)) = self.sorted[i]
                .placed
                .filter(|p| p.1.is_none_or(|t| uploads.is_ready(t)))
            else {
                i += 1;
                continue;
            };
            let s = self.sorted.swap_remove(i).sorted;
            let range = self.sort_pool.resolve(handle).expect("a live range");
            let Some(t) = Self::sorting_mesh(&mut self.tracker, &s) else {
                let users = ticket.map_or(Users::NONE, |t| uploads.users_of(t));
                self.sort_pool.retire(handle, users);
                continue;
            };
            let wide = t.indices.wide;
            let new_indices = IndexRange {
                buffer: range.buffer,
                first: (range.offset / if wide { 4 } else { 2 }) as u32,
                wide,
            };
            t.index_count = s.index_count;
            t.indices = new_indices;
            t.sorted_at = s.sorted_at;
            t.sorted_from = s.sorted_from;
            t.sorting = false;
            // The camera moved on while it was being sorted.
            let stale = sort::needs_sort_plane(
                self.camera,
                s.key,
                s.sorted_at,
                s.sorted_from,
                t.single_plane,
            );
            let old = t.own.replace(handle);
            if let Some(old) = old {
                self.sort_pool.retire(old, Users::until_frame(frame));
            }
            // Patch the matching `Visible::translucent` entry in place so translucent resorts
            // keep opaque `VisibleCache` (sections/draws/frustum) intact.
            if let Some(c) = &mut self.visible_cache {
                let (slot, generation) = (s.mesh.slot(), s.mesh.generation());
                if let Some(vi) = self
                    .visible_occlude
                    .iter()
                    .position(|m| m.slot == slot && m.generation == generation)
                {
                    if let Some(vt) = &mut self.visible[vi].translucent {
                        vt.index_count = s.index_count;
                        vt.indices = new_indices;
                    }
                    c.translucent_draws_cached = None;
                    c.tested_cached = None;
                }
            }
            // Only a frame that looks at every section again asks for another order.
            if stale && self.visible_cache.take().is_some() {
                self.visibility_invalidations += 1;
            }
            self.stats.sorts += 1;
        }
    }

    /// Whether the animated textures play (they do unless said otherwise); stopped, they
    /// show what they last showed.
    pub fn set_animate(&mut self, on: bool) {
        self.animate = on;
    }

    /// Plays the animated textures on and stages what changed of the atlas, before the
    /// frame's `UploadRing::record`. They move on once in a frame in which the game has
    /// ticked, however many ticks it caught up on, and not while it is frozen
    /// (`Minecraft.runTick`).
    pub fn animate(
        &mut self,
        frame: &Frame,
        extra_animated: u128,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
    ) {
        if !textures.is_ready(self.atlas) || self.animations.is_empty() {
            return;
        }
        profiling::scope!("animate_textures");
        let active = if self.has_drawn_terrain {
            self.visible_animated | extra_animated
        } else {
            u128::MAX
        };
        let now = Some((frame.epoch, frame.ticks));
        let ticked = now != self.animated_at;
        if ticked {
            self.animated_at = now;
            if self.animate && !frame.frozen {
                self.animations.tick_in(active);
                self.animated_stale = self.animations.stale_count_in(active);
                self.stats.animation_ticks += 1;
            }
        } else if (active & !self.last_animated_mask) != 0 {
            self.animated_stale = self.animations.stale_count_in(active);
        }
        self.last_animated_mask = active;
        if self.animated_stale == 0 {
            self.animated_frame = None;
            return;
        }
        let started = Instant::now();
        let since = self
            .animated_frame
            .replace(started)
            .map_or(ANIMATION_SPREAD, |last| {
                started.saturating_duration_since(last)
            });
        let left = animation_share(self.animated_stale, since);
        // Keep each piece comfortably below `MAX_IMAGE_COPIES` (1024) so many tiny
        // animated sprites don't permanently fail with `UploadError::TooLarge`.
        const MAX_BATCH_RECTS: usize = 512;
        let atlas = self.atlas;
        let writes = self.animations.write_stale_in(
            active,
            left,
            ANIMATION_PIECE,
            MAX_BATCH_RECTS,
            &mut self.animated,
            |rects, texels| {
                const STACK_CAP: usize = 64;
                let mut rest = texels;
                let result = if rects.len() <= STACK_CAP {
                    let mut stack = [(
                        ImageRegion {
                            mip: 0,
                            x: 0,
                            y: 0,
                            width: 0,
                            height: 0,
                        },
                        &[][..],
                    ); STACK_CAP];
                    for (dst, r) in stack.iter_mut().zip(rects.iter()) {
                        let (texels, after) = rest.split_at((r.width * r.height * 4) as usize);
                        rest = after;
                        *dst = (
                            ImageRegion {
                                mip: r.level,
                                x: r.x,
                                y: r.y,
                                width: r.width,
                                height: r.height,
                            },
                            texels,
                        );
                    }
                    textures.update(uploads, atlas, &stack[..rects.len()])
                } else {
                    let mut regions: Vec<(ImageRegion, &[u8])> = Vec::with_capacity(rects.len());
                    for r in rects {
                        let (texels, after) = rest.split_at((r.width * r.height * 4) as usize);
                        rest = after;
                        regions.push((
                            ImageRegion {
                                mip: r.level,
                                x: r.x,
                                y: r.y,
                                width: r.width,
                                height: r.height,
                            },
                            texels,
                        ));
                    }
                    textures.update(uploads, atlas, &regions)
                };
                match result {
                    Ok(()) => Upload::Done,
                    // No room: the next frame writes what they should show by then.
                    Err(e) if e.try_again() => Upload::NoRoom,
                    // Never (e.g. a sprite too large for the upload ring): only the
                    // sprite that can't go alone is given up, so it doesn't stall every
                    // later frame.
                    Err(_) => Upload::Never,
                }
            },
        );
        self.animated_stale = self.animated_stale.saturating_sub(writes.sprites as usize);
        let worked = writes.worked;
        self.stats.animation_waits += writes.waits;
        self.stats.animation_writes += writes.sprites;
        self.stats.animation_bytes += writes.bytes;
        if worked {
            let micros = started.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
            self.stats.slowest_animation_micros = self.stats.slowest_animation_micros.max(micros);
        }
    }

    /// What a camera is in, its near plane measured with the FOV option's `fov`
    /// degrees; `aspect` is the target's width over its height.
    pub fn medium_at(&self, scene: &Scene, camera: &CameraPose, fov: f32, aspect: f32) -> Medium {
        scene.with_terrain(|t| medium::medium_at(t, &self.table, camera, fov, aspect))
    }

    /// Gathers the block entities of the sections `view` can see into, for this frame.
    #[allow(clippy::too_many_arguments)]
    pub fn gather_block_entities(
        &mut self,
        renderer: &mut BlockEntityRenderer,
        mut marks: Option<&mut crate::block_marks::BlockMarks>,
        scene: &Scene,
        frame: &Frame,
        partial: f32,
        camera: [f64; 3],
        view: &View,
        textures: &TextureTable,
    ) {
        profiling::scope!("block_entities_gather");
        let rev = self.tracker.tracked_revision();
        if self.block_entities_revision != rev {
            self.block_entities_revision = rev;
            let tracker = &self.tracker;
            self.block_entities.retain(|key, _| tracker.tracks(*key));
            self.far_block_entities.retain(|key| tracker.tracks(*key));
        }
        if self.block_entities.is_empty() {
            return;
        }
        // Cull by 64-block view distance (a gateway's is 256), frustum, and fade outside the terrain read lock
        // so `publish_level` isn't stalled while scanning distant or off-screen sections.
        const MAX_DIST_SQ: f64 = 64.0 * 64.0;
        let now = Instant::now();
        self.visible_block_entities.clear();
        for &key in self.block_entities.keys() {
            let min_x = f64::from(key[0] << 4);
            let min_y = f64::from(key[1] << 4);
            let min_z = f64::from(key[2] << 4);
            let dx = camera[0] - camera[0].clamp(min_x, min_x + 16.0);
            let dy = camera[1] - camera[1].clamp(min_y, min_y + 16.0);
            let dz = camera[2] - camera[2].clamp(min_z, min_z + 16.0);
            let away = dx * dx + dy * dy + dz * dz;
            if away >= MAX_DIST_SQ && (away >= FAR_SQ || !self.far_block_entities.contains(&key)) {
                continue;
            }
            let low: [f32; 3] = std::array::from_fn(|i| ((key[i] << 4) - view.block[i]) as f32);
            if !view.sees(low, low.map(|c| c + 16.0)) {
                continue;
            }
            let Some(since) = self.tracker.shown_since(key) else {
                continue;
            };
            if visibility(now, since, self.fade_ms) < MIN_VISIBILITY {
                continue;
            }
            self.visible_block_entities.push(key);
        }
        if self.visible_block_entities.is_empty() {
            return;
        }
        scene.with_terrain(|terrain| {
            for &key in &self.visible_block_entities {
                let list = &self.block_entities[&key];
                renderer.gather(
                    key,
                    list,
                    terrain,
                    &self.table,
                    frame,
                    partial,
                    camera,
                    view,
                    textures,
                    marks.as_deref_mut(),
                );
            }
        });
    }

    /// Gathers the blocks pistons move, and those they have put down until their
    /// sections' meshes show them.
    #[allow(clippy::too_many_arguments)]
    pub fn gather_pistons(
        &mut self,
        renderer: &mut BlockEntityRenderer,
        scene: &Scene,
        frame: &Frame,
        partial: f32,
        camera: [f64; 3],
        view: &View,
        textures: &TextureTable,
    ) {
        if self.landed.is_idle(&frame.pistons) {
            return;
        }
        profiling::scope!("pistons_gather");
        let now = Instant::now();
        self.landed.update(&frame.pistons, now);
        // The level first and the meshes after it: a mesh made from the level as it was
        // read, or as it is later, shows the block.
        let moving = ruthenium_data::v26_3::registries::Block::MovingPiston
            .default_state()
            .block();
        let mut placed = std::collections::HashSet::new();
        scene.with_terrain(|terrain| {
            self.landed.retain(|r| {
                let state = terrain.probe(r.pos).map_or(0, |p| u32::from(p.block));
                if ruthenium_data::v26_3::blocks::BlockState::from_id(state)
                    .is_some_and(|s| s.block() != moving)
                {
                    placed.insert(r.pos);
                }
                state != 0
            });
        });
        let tracker = &self.tracker;
        self.landed.retain(|r| {
            !(placed.contains(&r.pos) && tracker.is_current(scene, r.pos.map(|c| c >> 4)))
        });
        if !textures.is_ready(self.atlas) {
            return;
        }
        scene.with_terrain(|terrain| {
            let look = crate::block_entity::renderer::BlockLook {
                terrain,
                table: &self.table,
                biomes: &self.biomes,
                smooth_lighting: self.options.smooth_lighting,
                cardinal: frame.environment.cardinal_light,
                atlas: (self.atlas, self.atlas_size),
            };
            for r in frame.pistons.iter().chain(self.landed.iter()) {
                let shown = self
                    .tracker
                    .meshed_since(r.pos.map(|c| c >> 4))
                    .is_some_and(|s| visibility(now, s, self.fade_ms) >= MIN_VISIBILITY);
                if shown {
                    renderer.add_piston(r, partial, &look, camera, view);
                }
            }
        });
    }

    /// Gathers the players in view, for this frame.
    pub fn gather_players(
        &self,
        renderer: &mut BlockEntityRenderer,
        scene: &Scene,
        frame: &Frame,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
    ) {
        profiling::scope!("players_gather");
        // The own player from a detached camera (F5) is in `frame.own`.
        if frame
            .others(seen.others)
            .iter()
            .chain(&frame.own)
            .all(|e| e.avatar.is_none())
        {
            return;
        }
        let now = Instant::now();
        scene.with_terrain(|terrain| {
            let dims = terrain.dims();
            let mut last_shown: Option<(SectionKey, bool)> = None;
            renderer.gather_players(
                frame,
                terrain,
                &self.table,
                seen,
                textures,
                self.atlas,
                |block| {
                    let key = block.map(|c| c >> 4);
                    if let Some((last_key, ok)) = last_shown
                        && last_key == key
                    {
                        return ok;
                    }
                    // Above and below the level there are no sections.
                    let ok = if !(0..dims.sections).contains(&(key[1] - dims.min_section)) {
                        true
                    } else {
                        self.tracker
                            .meshed_since(key)
                            .is_some_and(|s| visibility(now, s, self.fade_ms) >= MIN_VISIBILITY)
                    };
                    last_shown = Some((key, ok));
                    ok
                },
            );
        });
    }

    /// Gathers the entities in view that are neither avatars nor mobs, for this frame.
    pub fn gather_entities(
        &self,
        renderer: &mut BlockEntityRenderer,
        scene: &Scene,
        frame: &Frame,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
    ) {
        profiling::scope!("entities_gather");
        // (Also for the burning player's picture in its inventory, with nothing else near.)
        renderer.set_flames(
            seen.camera.axes(),
            frame.environment.cardinal_light,
            &self.table,
            self.atlas,
        );
        let has_entities = match renderer.non_avatar_partition(frame.others(seen.others)) {
            Some(has) => has,
            None => frame.others(seen.others).iter().any(|e| {
                e.avatar.is_none() && (e.look.is_some() || e.mob.is_some() || e.name.is_some())
            }),
        };
        if !has_entities && frame.bolts.is_empty() && frame.particles.pickups.is_empty() {
            return;
        }
        let now = Instant::now();
        scene.with_terrain(|terrain| {
            let dims = terrain.dims();
            let mut last_shown: Option<(SectionKey, bool)> = None;
            renderer.gather_entities(
                frame,
                terrain,
                &self.table,
                &self.biomes,
                self.options.smooth_lighting,
                seen,
                textures,
                (self.atlas, self.atlas_size),
                |block| {
                    let key = block.map(|c| c >> 4);
                    if let Some((last_key, ok)) = last_shown
                        && last_key == key
                    {
                        return ok;
                    }
                    // Above and below the level there are no sections.
                    let ok = if !(0..dims.sections).contains(&(key[1] - dims.min_section)) {
                        true
                    } else {
                        self.tracker
                            .meshed_since(key)
                            .is_some_and(|s| visibility(now, s, self.fade_ms) >= MIN_VISIBILITY)
                    };
                    last_shown = Some((key, ok));
                    ok
                },
            );
        });
    }

    /// Gathers the player's own hands, for this frame.
    /// The block atlas, which items that are blocks are drawn from.
    pub fn block_atlas(&self) -> TextureId {
        self.atlas
    }

    /// Where a block state's particle sprite lies in the block atlas
    /// (`getParticleMaterial`): `[u0, v0, u1, v1]`.
    pub(crate) fn overlay_particle_uv(&self, state: u32) -> [f32; 4] {
        self.table.models.particle(state).uv
    }

    /// Animated block-atlas bitmask for a block state's particle sprite.
    pub(crate) fn overlay_particle_animated(&self, state: u32) -> u128 {
        self.table
            .models
            .particle(state)
            .animated_sprite
            .map_or(0, |i| ruthenium_assets::anim_bit(usize::from(i)))
    }

    pub fn gather_hand(
        &self,
        renderer: &mut BlockEntityRenderer,
        scene: &Scene,
        frame: &Frame,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
        options: crate::block_entity::renderer::ViewOptions,
    ) {
        profiling::scope!("hand_gather");
        let f = self.table.fluids.fire[1];
        let fire = [f.u0, f.v0, f.u1, f.v1];
        let fire_uv = (fire[2] > fire[0] && fire[3] > fire[1]).then_some(fire);
        let fire_anim = self.table.fluids.fire_anims;
        scene.with_terrain(|terrain| {
            renderer.gather_hand(
                frame, terrain, seen, textures, self.atlas, fire_uv, fire_anim, options,
            );
        });
    }

    /// Gathers the outline of the block the crosshair is on and the cracks in the blocks
    /// being broken, for this frame.
    pub fn gather_marks(
        &self,
        marks: &mut crate::block_marks::BlockMarks,
        scene: &Scene,
        frame: &Frame,
        camera: [f64; 3],
        view: &View,
        target_width: f32,
    ) {
        profiling::scope!("marks_gather");
        if frame.player.target.is_none() && frame.breaking.is_empty() {
            marks.gather_nothing();
            return;
        }
        scene.with_terrain(|terrain| {
            marks.gather(frame, terrain, &self.table, camera, view, target_width);
        });
    }

    /// What the pieces of blocks that particles are made of are drawn from; `item_atlas`
    /// is where the pieces of items are.
    pub(crate) fn particle_sources(
        &self,
        item_atlas: Option<TextureId>,
    ) -> crate::particles::Sources<'_> {
        crate::particles::Sources {
            table: &self.table,
            biomes: &self.biomes,
            blend_radius: self.options.biome_blend,
            block_atlas: self.atlas,
            item_atlas,
        }
    }

    /// The light map and the shared quad indices (their buffer and where in it), which can
    /// be read once [`Self::ready`].
    pub fn shared(&self) -> Option<(TextureId, (vk::Buffer, u64))> {
        let range = self.pool.resolve(self.indices)?;
        Some((self.lightmap?, (range.buffer, range.offset)))
    }

    /// Whether the textures and the index buffer the draws read have arrived.
    pub fn ready(&self, textures: &TextureTable) -> bool {
        self.indices_ready
            && textures.is_ready(self.atlas)
            && self.lightmap.is_some_and(|l| textures.is_ready(l))
    }

    /// Whether the section a block of level `epoch` is in has a result to draw (a mesh,
    /// or the finding that it is air) and has faded in far enough to count as seen
    /// (`LevelRenderer.isSectionCompiledAndVisible`). Not of a level the sections are
    /// not of (yet, or any more).
    pub fn section_shows(&self, epoch: u64, block: [i32; 3], now: Instant) -> bool {
        self.tracker.epoch() == epoch && {
            let key = block.map(|b| b >> 4);
            // (One whose chunk has left, as chunks do around a player that respawns
            // where it is, keeps its mesh in the game, long faded in.)
            self.tracker.was_meshed(key)
                || self
                    .tracker
                    .meshed_since(key)
                    .is_some_and(|s| visibility(now, s, self.fade_ms) >= MIN_VISIBILITY)
        }
    }

    /// Whether the initial world mesh queue has drained at least once since join/reload.
    pub fn initial_load_done(&self) -> bool {
        self.initial_load_done
    }

    /// How far the atlas has got on its way to the GPU, 0 to 1.
    pub fn atlas_progress(&self, textures: &TextureTable) -> f32 {
        if textures.is_ready(self.atlas) {
            return 1.0;
        }
        textures.stream_progress(self.atlas).map_or(0.0, |p| {
            if p.total == 0 {
                0.0
            } else {
                p.completed as f32 / p.total as f32
            }
        })
    }

    /// Draws the sections `view` can see into `pass`, which has a depth attachment:
    /// the solid layer nearest first, then the cutout layer, in `fog`. Their translucent
    /// layer is [`Self::draw_translucent`]'s, after whatever else is opaque.
    ///
    /// With `cull`, a frame may test which sections are hidden behind others: it then
    /// draws only the sections that were seen when last tested, and leaves the rest
    /// to [`Self::draw_rest`], after the steps of [`Self::cull_steps`] have run.
    ///
    /// # Safety
    /// [`Self::ready`] holds for the frame being recorded, whose `UploadRing::record`
    /// and [`Self::install_ready`] have run; `pass` is of that frame, and so is
    /// `cull`: its slot is the frame's, given out by `FrameLoop::begin`.
    pub unsafe fn draw(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        cull: Option<Cull<'_>>,
    ) {
        profiling::scope!("world_draw");
        self.unsorted.clear();
        self.drawn = None;
        self.drawn_view = None;
        self.translucent_keys_ready = None;
        self.translucent_has_coplanar = false;
        let prev_view = self.prev_view.replace(*view);
        self.tested = None;
        self.rest_calls.clear();
        // What the frame that had this slot last found hidden, and whether this one
        // tests.
        let cull = cull.filter(|_| self.may_cull());
        let testing = match &cull {
            Some(c) => {
                // SAFETY: the caller's: the slot's last frame has finished.
                unsafe { self.take_results(c) };
                self.occluding.testing(self.occlusion, c.frame)
            }
            None => {
                self.occluding.tested.clear();
                Testing::No
            }
        };
        let tracker_revision = self.tracker.revision();
        let camera = self.camera;
        let face_culling = self.face_culling;
        let diagonal_culling = face_culling && self.options.group_diagonals;
        let steady = self.visible_cache.is_some_and(|c| {
            c.tracker_revision == tracker_revision
                && c.draws == self.draws
                && c.bands == self.bands
                && c.face_culling == face_culling
                && c.translucent == self.translucent
                && c.camera == camera
                && c.view.same_cull(view)
        });
        // The solid and cutout quads in view, those of them in sections whose boxes
        // were hidden, and the count of sections whose boxes this frame will draw.
        let (mut all_quads, mut hidden_quads) = (0u64, 0u64);
        let mut boxes_count = 0u32;
        let may_cull = self.may_cull();
        let tested = if steady {
            let cache = self.visible_cache.as_mut().expect("checked steady");
            let prev_testing = cache.last_testing;
            cache.last_testing = testing;
            cache.settled = true;
            let cached_tested = cache.tested;
            let mut first_changed = false;
            if testing == Testing::Hide
                && prev_testing == Testing::Hide
                && self.occluding.hidden_version == cache.occlude_version
                && cache.tested_cached == Some((self.visible.len(), true))
            {
                // Steady O(seen) fast path: `hidden` did not change for any section, so
                // every `!first` section stays hidden+boxed and only `cached_seen_sections`
                // (`first && !near`) need turn checks.
                let occluding = &mut self.occluding;
                let mut seen_boxes = 0u32;
                for &(_, vi) in &self.cached_seen_sections {
                    let idx = vi as usize;
                    let m = &mut self.visible_occlude[idx];
                    let boxed = if occluding.base_turn(m.slot) {
                        if m.apart == 0 {
                            let v = &self.visible[idx];
                            let eye = [
                                view.eye[0] - v.origin[0] as f32,
                                view.eye[1] - v.origin[1] as f32,
                                view.eye[2] - v.origin[2] as f32,
                            ];
                            m.apart = rounds_apart(&v.bounds, eye) as u16;
                        }
                        occluding.turn(m.slot, u32::from(m.apart))
                    } else {
                        false
                    };
                    m.boxed = boxed;
                    seen_boxes += u32::from(boxed);
                }
                boxes_count = self.cached_hidden_boxed.len() as u32 + seen_boxes;
                occluding.judge(cache.cached_hidden_quads, cache.cached_all_quads);
            } else if testing != Testing::No {
                let occluding = &mut self.occluding;
                for (m, v) in self.visible_occlude.iter_mut().zip(&self.visible) {
                    let hidden = !m.near && occluding.hidden_slot(m.slot, m.generation);
                    let quads = u64::from(m.opaque_quads);
                    all_quads += quads;
                    if hidden {
                        hidden_quads += quads;
                    }
                    let new_first = testing != Testing::Hide || !hidden;
                    if m.first != new_first {
                        m.first = new_first;
                        first_changed = true;
                    }
                    let boxed = if m.near {
                        false
                    } else if hidden || testing == Testing::Look {
                        true
                    } else if occluding.base_turn(m.slot) {
                        if m.apart == 0 {
                            let eye = [
                                view.eye[0] - v.origin[0] as f32,
                                view.eye[1] - v.origin[1] as f32,
                                view.eye[2] - v.origin[2] as f32,
                            ];
                            m.apart = rounds_apart(&v.bounds, eye) as u16;
                        }
                        occluding.turn(m.slot, u32::from(m.apart))
                    } else {
                        false
                    };
                    m.boxed = boxed;
                    boxes_count += u32::from(boxed);
                }
                cache.occlude_version = occluding.hidden_version;
                cache.cached_all_quads = all_quads;
                cache.cached_hidden_quads = hidden_quads;
                occluding.judge(hidden_quads, all_quads);
            } else if prev_testing != Testing::No {
                for m in &mut self.visible_occlude {
                    if !m.first {
                        m.first = true;
                        first_changed = true;
                    }
                    m.boxed = false;
                }
            }
            if first_changed {
                if let Some(c) = &mut self.visible_cache {
                    if c.draws_cached.take().is_some() {
                        self.visibility_invalidations += 1;
                    }
                    c.tested_cached = None;
                }
                let mut mask = 0u128;
                if self.visible_animated_masks.len() != self.visible.len() {
                    // Lazily populate animated sprite masks on the first steady-view occlusion
                    // transition so moving frames (`fly`) never pay per-section `u128` pushes.
                    self.visible_animated_masks.clear();
                    self.visible_animated_masks.reserve(self.visible.len());
                    for (m, v) in self.visible_occlude.iter().zip(&self.visible) {
                        let key = [
                            v.origin[0].wrapping_add(view.block[0]) >> 4,
                            v.origin[1].wrapping_add(view.block[1]) >> 4,
                            v.origin[2].wrapping_add(view.block[2]) >> 4,
                        ];
                        let anim = self.tracker.mesh(key).map_or(0, |mesh| mesh.animated);
                        self.visible_animated_masks.push(anim);
                        if m.first {
                            mask |= anim;
                        }
                    }
                } else {
                    for (m, &anim) in self
                        .visible_occlude
                        .iter()
                        .zip(&self.visible_animated_masks)
                    {
                        if m.first {
                            mask |= anim;
                        }
                    }
                }
                self.visible_animated = mask;
            }
            cached_tested
        } else {
            self.visible.clear();
            self.visible_occlude.clear();
            self.visible_order.clear();
            self.visible_animated_masks.clear();
            self.visible_keys.clear();
            self.visible_cache = None;
            self.visibility_invalidations += 1;
            let mut visible_animated = 0u128;
            let mut any_fading = false;
            let now = Instant::now();
            let fade_ms = self.fade_ms;
            // Precompute settled cutoff once so 95%+ of sections skip 128-bit `as_millis()` division.
            let settled_cutoff = (fade_ms > 0)
                .then(|| now.checked_sub(Duration::from_millis(u64::from(fade_ms))))
                .flatten();
            let can_sort =
                self.translucent && self.workers.sorts_out() + self.sorted.len() < MAX_SORTS;
            let is_direct = self.draws == TerrainDraws::Direct;
            let bands = self.bands;
            let mut max_page = 0usize;
            let visible = &mut self.visible;
            let visible_occlude = &mut self.visible_occlude;
            let visible_keys = &mut self.visible_keys;
            let unsorted = &mut self.unsorted;
            let occluding = &mut self.occluding;
            let tested = self
                .tracker
                .for_each_shown_in_frustum(view, |key, mesh, since| {
                    let origin = [
                        (key[0] << 4) - view.block[0],
                        (key[1] << 4) - view.block[1],
                        (key[2] << 4) - view.block[2],
                    ];
                    // From the camera to the section's middle, in blocks.
                    let dx = i64::from(origin[0] + 8);
                    let dy = i64::from(origin[1] + 8);
                    let dz = i64::from(origin[2] + 8);
                    let distance = (dx * dx + dy * dy + dz * dz).min(i64::from(u32::MAX)) as u32;
                    // The camera from the section's corner, in blocks.
                    let eye = [
                        view.eye[0] - origin[0] as f32,
                        view.eye[1] - origin[1] as f32,
                        view.eye[2] - origin[2] as f32,
                    ];
                    let shown = if face_culling {
                        facing::shown(&mesh.facings.planes, eye)
                    } else {
                        0b11_1111
                    };
                    let diagonals_shown = if diagonal_culling {
                        facing::diagonals_shown(&mesh.facings.diagonal_planes, eye)
                    } else {
                        facing::ALL_DIAGONALS
                    };
                    if can_sort
                        && let Some(t) = &mesh.translucent
                        && !t.sorting
                        && sort::needs_sort_plane(
                            camera,
                            key,
                            t.sorted_at,
                            t.sorted_from,
                            t.single_plane,
                        )
                    {
                        unsorted.push((distance, key));
                    }
                    // A section the camera is in or at is seen; compute whenever culling is
                    // possible so `Testing::No -> Testing::Look` transitions stay exact.
                    let near = may_cull
                        && eye[0] >= mesh.bounds[0][0] - OCCLUSION_NEAR
                        && eye[0] <= mesh.bounds[1][0] + OCCLUSION_NEAR
                        && eye[1] >= mesh.bounds[0][1] - OCCLUSION_NEAR
                        && eye[1] <= mesh.bounds[1][1] + OCCLUSION_NEAR
                        && eye[2] >= mesh.bounds[0][2] - OCCLUSION_NEAR
                        && eye[2] <= mesh.bounds[1][2] + OCCLUSION_NEAR;
                    let hidden = testing != Testing::No && !near && occluding.hidden(mesh.handle);
                    let opaque_quads = mesh.solid_quads + mesh.cutout_quads;
                    let quads = u64::from(opaque_quads);
                    all_quads += quads;
                    if hidden {
                        hidden_quads += quads;
                    }
                    let first = testing != Testing::Hide || !hidden;
                    if first {
                        visible_animated |= mesh.animated;
                    }
                    let vis = if fade_ms == 0 || settled_cutoff.is_some_and(|c| since <= c) {
                        1.0
                    } else {
                        visibility(now, since, fade_ms)
                    };
                    if vis < 1.0 {
                        any_fading = true;
                    }
                    let (apart, boxed) = if testing == Testing::No || near {
                        (0u16, false)
                    } else if hidden || testing == Testing::Look {
                        // Hidden sections and inactive `Testing::Look` probes are always boxed
                        // regardless of `rounds_apart`, so auto-occlusion discovers the scene's
                        // true hidden-quad fraction in one probe instead of starving during flight.
                        (0u16, true)
                    } else if occluding.base_turn(mesh.handle.slot()) {
                        let a = rounds_apart(&mesh.bounds, eye);
                        (a as u16, occluding.turn(mesh.handle.slot(), a))
                    } else {
                        (0u16, false)
                    };
                    boxes_count += u32::from(boxed);
                    let vi = visible.len() as u32;
                    let page = mesh.page as u16;
                    max_page = max_page.max(usize::from(page) + 1);
                    if is_direct {
                        const DIST_MASK: u32 = (1u32 << 28) - 1;
                        visible_keys.push(
                            (u64::from(distance.min(DIST_MASK)) << 36)
                                | ((u64::from(page) & 0xFFFF) << 20)
                                | (u64::from(vi) & 0xF_FFFF),
                        );
                    } else {
                        const DIST_MASK: u32 = (1u32 << 24) - 1;
                        let band = bands.band(i64::from(distance));
                        visible_keys.push(
                            ((band as u64) << 56)
                                | ((u64::from(page) & 0xFFF) << 44)
                                | (u64::from(distance.min(DIST_MASK)) << 20)
                                | (u64::from(vi) & 0xF_FFFF),
                        );
                    }
                    visible_occlude.push(OccludeMeta {
                        slot: mesh.handle.slot(),
                        generation: mesh.handle.generation(),
                        opaque_quads,
                        apart,
                        near,
                        first,
                        boxed,
                    });
                    visible.push(Visible {
                        distance,
                        origin,
                        visibility: vis,
                        bounds: mesh.bounds,
                        buffer: mesh.buffer,
                        first_vertex: mesh.first_vertex,
                        solid_quads: mesh.solid_quads,
                        cutout_quads: mesh.cutout_quads,
                        solid: mesh.facings.solid,
                        cutout: mesh.facings.cutout,
                        diagonals: mesh.facings.diagonals,
                        translucent: mesh.translucent.as_ref().map(|t| VisibleTranslucent {
                            index_count: t.index_count,
                            indices: t.indices,
                            merged: t.merged,
                            plane: t.plane,
                        }),
                        page,
                        shown,
                        diagonals_shown,
                    });
                });
            self.visible_animated = visible_animated;
            self.has_drawn_terrain = true;
            // The sections in view whose translucent quads are in an order made for
            // another place: the nearest are sorted again first.
            let unsorted_empty = self.unsorted.is_empty();
            if !unsorted_empty {
                let free = MAX_SORTS.saturating_sub(self.workers.sorts_out() + self.sorted.len());
                if free > 0 {
                    if self.unsorted.len() > free {
                        self.unsorted.select_nth_unstable(free);
                        self.unsorted.truncate(free);
                    }
                    self.unsorted.sort_unstable();
                    self.work_batch.clear();
                    for i in 0..self.unsorted.len() {
                        let key = self.unsorted[i].1;
                        let Some(mesh) = self.tracker.mesh_mut_quiet(key) else {
                            continue;
                        };
                        let handle = mesh.handle;
                        let Some(t) = &mut mesh.translucent else {
                            continue;
                        };
                        t.sorting = true;
                        self.work_batch.push(Work::Sort {
                            session: self.session,
                            key,
                            mesh: handle,
                            centres: t.centres.clone(),
                            sides: t.sides.clone(),
                            camera,
                        });
                    }
                    self.workers.push_batch(&mut self.work_batch);
                }
            }
            if testing != Testing::No {
                self.occluding.judge(hidden_quads, all_quads);
            }
            // Order `visible_order` without copying `Visible` structs.
            if is_direct {
                self.visible_keys.sort_unstable();
                self.visible_order
                    .extend(self.visible_keys.iter().map(|&k| (k & 0xF_FFFF) as u32));
            } else if !self.visible_keys.is_empty() {
                // Coarse distance bands first so foreground geometry populates Hi-Z even
                // when flight churn mixes near and far sections in one page; within each
                // band, page-grouped nearest-first for long MDI runs.
                //
                // Fast O(N) bucket scatter into `(band, page_rank)` buckets followed by
                // tiny L1 in-bucket sorts (~8-16 elements/bucket) avoids scanning `visible`
                // twice and eliminates 460-element global quicksort branch mispredictions.
                const MAX_BUCKETS: usize = 128;
                let band_count = bands.count();
                let slots = band_count * max_page;
                if slots <= MAX_BUCKETS && max_page <= 0xFFF {
                    let mut nearest = [u32::MAX; MAX_BUCKETS];
                    let mut slot_counts = [0u32; MAX_BUCKETS];
                    for &key in &self.visible_keys {
                        let band = (key >> 56) as usize;
                        let page = ((key >> 44) & 0xFFF) as usize;
                        let dist = ((key >> 20) & 0xFF_FFFF) as u32;
                        let slot = band * max_page + page;
                        nearest[slot] = nearest[slot].min(dist);
                        slot_counts[slot] += 1;
                    }
                    let mut slot_to_bucket = [0u8; MAX_BUCKETS];
                    let mut bucket_starts = [0usize; MAX_BUCKETS];
                    let mut bucket_ends = [0usize; MAX_BUCKETS];
                    let mut num_buckets = 0usize;
                    let mut at = 0usize;
                    for band in 0..band_count {
                        let base = band * max_page;
                        self.page_sort_scratch.clear();
                        for (p, &d) in nearest[base..base + max_page].iter().enumerate() {
                            if d != u32::MAX {
                                self.page_sort_scratch.push((d, p as u16));
                            }
                        }
                        self.page_sort_scratch.sort_unstable();
                        for &(_, p) in &self.page_sort_scratch {
                            let slot = base + usize::from(p);
                            slot_to_bucket[slot] = num_buckets as u8;
                            bucket_starts[num_buckets] = at;
                            at += slot_counts[slot] as usize;
                            bucket_ends[num_buckets] = at;
                            num_buckets += 1;
                        }
                    }
                    let n = self.visible_keys.len();
                    self.visible_bucket_buf.resize(n, 0);
                    let mut write_at = bucket_starts;
                    for &key in &self.visible_keys {
                        let band = (key >> 56) as usize;
                        let page = ((key >> 44) & 0xFFF) as usize;
                        let b = usize::from(slot_to_bucket[band * max_page + page]);
                        let dst = write_at[b];
                        write_at[b] = dst + 1;
                        self.visible_bucket_buf[dst] = key & 0x0FFF_FFFF_FFFF;
                    }
                    for b in 0..num_buckets {
                        let s = bucket_starts[b];
                        let e = bucket_ends[b];
                        if e - s > 1 {
                            self.visible_bucket_buf[s..e].sort_unstable();
                        }
                    }
                    self.visible_order.extend(
                        self.visible_bucket_buf
                            .iter()
                            .map(|&k| (k & 0xF_FFFF) as u32),
                    );
                } else {
                    let nearest = &mut self.page_order;
                    nearest.clear();
                    nearest.resize(slots, u32::MAX);
                    for &key in &self.visible_keys {
                        let band = (key >> 56) as usize;
                        let page = ((key >> 44) & 0xFFF) as usize;
                        let dist = ((key >> 20) & 0xFF_FFFF) as u32;
                        let slot = band * max_page + page;
                        nearest[slot] = nearest[slot].min(dist);
                    }
                    self.page_ranks.clear();
                    self.page_ranks.resize(slots, 0);
                    for band in 0..band_count {
                        let base = band * max_page;
                        self.page_sort_scratch.clear();
                        for (p, &d) in nearest[base..base + max_page].iter().enumerate() {
                            if d != u32::MAX {
                                self.page_sort_scratch.push((d, p as u16));
                            }
                        }
                        self.page_sort_scratch.sort_unstable();
                        for (rank, &(_, p)) in self.page_sort_scratch.iter().enumerate() {
                            self.page_ranks[base + usize::from(p)] = rank as u16;
                        }
                    }
                    for key in &mut self.visible_keys {
                        let band = (*key >> 56) as usize;
                        let page = ((*key >> 44) & 0xFFF) as usize;
                        let rank = u64::from(self.page_ranks[band * max_page + page]) & 0xFFF;
                        *key = (*key & !(0xFFFu64 << 44)) | (rank << 44);
                    }
                    self.visible_keys.sort_unstable();
                    self.visible_order
                        .extend(self.visible_keys.iter().map(|&k| (k & 0xF_FFFF) as u32));
                }
            }
            let settled_view = prev_view.is_some_and(|pv| pv.same_cull(view));
            // Populate `VisibleCache` metadata immediately on Frame 1 (`settled = settled_view`)
            // so `base`/`lobby` tick frames hit `steady == true` on Frame 2 without a second full
            // frustum cull, while gating heavy cache `Vec` copies on `c.settled`.
            if !any_fading && unsorted_empty && (can_sort || !self.translucent) {
                self.visible_cache = Some(VisibleCache {
                    view: *view,
                    tracker_revision: self.tracker.revision(),
                    draws: self.draws,
                    bands: self.bands,
                    face_culling,
                    translucent: self.translucent,
                    camera,
                    tested,
                    last_testing: testing,
                    occlude_version: self.occluding.hidden_version,
                    cached_all_quads: all_quads,
                    cached_hidden_quads: hidden_quads,
                    settled: settled_view,
                    translucent_order_count: None,
                    sections_cached: false,
                    draws_cached: None,
                    draws_nofog_bounds: (false, f32::NEG_INFINITY, f32::INFINITY),
                    translucent_draws_cached: None,
                    tested_cached: None,
                    tested_nofog_bounds: (false, f32::NEG_INFINITY, f32::INFINITY),
                });
            }
            tested
        };
        self.stats.tested = tested;
        self.stats.translucent_drawn = 0;
        self.stats.translucent_sections = 0;
        self.stats.visible = 0;
        self.stats.quads = 0;
        self.stats.draws = 0;
        self.stats.calls = 0;
        self.stats.binds = 0;
        self.stats.occluding = false;
        let (Some(lightmap), Some(indices)) = (self.lightmap, self.pool.resolve(self.indices))
        else {
            return;
        };
        // On discrete GPUs, prefix the sections with the 256-word 16x16 lightmap RGB8 LUT
        // so `terrain_vert` reads lightmap colours from L1-resident FrameWords without
        // vertex texture fetches. On integrated GPUs, hardware `textureLod` is faster.
        const LIGHTMAP_LUT_WORDS: u32 = 256;
        let lut_words = if self.use_lightmap_lut {
            LIGHTMAP_LUT_WORDS
        } else {
            0
        };
        let lut_bytes_len = lut_words as usize * 4;
        // As many section records as the frame's data has room for.
        let avail_bytes =
            (frame_data.capacity() - frame_data.used()).saturating_sub(lut_bytes_len as u64);
        let room = avail_bytes / u64::from(SECTION.bytes());
        let count = self.visible.len().min(room.saturating_sub(1) as usize);
        self.stats.overflowed += (self.visible.len() - count) as u64;
        if count == 0 {
            return;
        }
        let Some((alloc_first, all_bytes)) =
            frame_data.alloc(lut_words + count as u32 * SECTION.words(), 4)
        else {
            self.stats.overflowed += count as u64;
            return;
        };
        let (lut_bytes, bytes) = all_bytes.split_at_mut(lut_bytes_len);
        if self.use_lightmap_lut {
            // SAFETY: `[u32; 256]` is 1024 contiguous native-endian bytes matching `lut_bytes`.
            let src = unsafe {
                std::slice::from_raw_parts(
                    self.lightmap_rgb.as_ptr().cast::<u8>(),
                    self.lightmap_rgb.len() * 4,
                )
            };
            lut_bytes.copy_from_slice(src);
        }
        let first = alloc_first + lut_words;
        let full_count = count == self.visible.len();
        let cache_settled = self.visible_cache.as_ref().is_some_and(|c| c.settled);
        let section_vis = |v: &Visible| -> f32 {
            if v.translucent.is_some_and(|t| t.merged) {
                f32::from_bits(v.visibility.to_bits() | 0x8000_0000)
            } else {
                v.visibility
            }
        };
        let collect_translucent = self.translucent
            && !self
                .visible_cache
                .as_ref()
                .is_some_and(|c| c.translucent_order_count == Some(count));
        if full_count
            && self
                .visible_cache
                .as_ref()
                .is_some_and(|c| c.sections_cached)
            && self.cached_sections.len() == bytes.len()
        {
            bytes.copy_from_slice(&self.cached_sections);
        } else if full_count && cache_settled {
            self.cached_sections.resize(bytes.len(), 0);
            if collect_translucent {
                self.translucent_keys.clear();
                self.translucent_has_coplanar = false;
            }
            for (instance, (&vi, record)) in self.visible_order[..count]
                .iter()
                .zip(self.cached_sections.as_chunks_mut::<SECTION_BYTES>().0)
                .enumerate()
            {
                let v = &self.visible[vi as usize];
                write_section(record, v.origin, section_vis(v));
                if collect_translucent && let Some(t) = v.translucent {
                    self.translucent_has_coplanar |= t.plane.is_some();
                    self.translucent_keys.push((
                        std::cmp::Reverse(v.distance),
                        v.origin,
                        instance as u32,
                    ));
                }
            }
            if collect_translucent {
                self.translucent_keys_ready = Some(count);
            }
            bytes.copy_from_slice(&self.cached_sections);
            if let Some(c) = &mut self.visible_cache {
                c.sections_cached = true;
            }
        } else {
            if collect_translucent {
                self.translucent_keys.clear();
                self.translucent_has_coplanar = false;
            }
            for (instance, (&vi, record)) in self.visible_order[..count]
                .iter()
                .zip(bytes.as_chunks_mut::<SECTION_BYTES>().0)
                .enumerate()
            {
                let v = &self.visible[vi as usize];
                write_section(record, v.origin, section_vis(v));
                if collect_translucent && let Some(t) = v.translucent {
                    self.translucent_has_coplanar |= t.plane.is_some();
                    self.translucent_keys.push((
                        std::cmp::Reverse(v.distance),
                        v.origin,
                        instance as u32,
                    ));
                }
            }
            if collect_translucent {
                self.translucent_keys_ready = Some(count);
            }
        }
        let push = terrain_push(
            &view.view_projection,
            first,
            view.offset,
            fog,
            self.atlas,
            lightmap,
            self.atlas_size,
        );
        let [solid, with_holes, _] = self.shader.pipelines();
        let can_nofog = self.shader == TerrainShader::Rgss;
        let fog_start = if can_nofog {
            fog_start_distance(fog)
        } else {
            0.0
        };
        let nofog_dist_sq = nofog_threshold_sq(can_nofog, fog_start);
        let nofog_mode = NoFogMode::from_threshold(can_nofog, nofog_dist_sq);
        let (solid_nofog, cutout_nofog) = if !matches!(nofog_mode, NoFogMode::Never) {
            (
                PipelineId::TerrainRgssNoFog,
                PipelineId::TerrainRgssCutoutNoFog,
            )
        } else {
            (solid, with_holes)
        };
        self.stats.visible = count as u32;
        self.drawn = Some((push, count));
        self.drawn_view = Some((view.view_projection, view.offset));
        // The boxes that are drawn and, in a frame that leaves sections out, the
        // commands of those that wait for what their boxes say and of every translucent
        // draw. Without room for those, or with no box to draw, the frame tests nothing.
        if let (true, Some(c)) = (testing != Testing::No, &cull) {
            let boxes = if full_count {
                boxes_count
            } else {
                self.visible_order[..count]
                    .iter()
                    .filter(|&&vi| self.visible_occlude[vi as usize].boxed)
                    .count() as u32
            };
            self.tested = self.write_tested(
                frame_data,
                c,
                count,
                boxes,
                view,
                testing == Testing::Hide,
                can_nofog,
                nofog_dist_sq,
                nofog_mode,
            );
        }
        let testing = self.tested.is_some_and(|t| t.hides);
        self.stats.occluding = testing;
        let indirect = self.draws == TerrainDraws::Indirect;
        // SAFETY: the push constants are terrain.vert's and the records they point at
        // were written just above; the atlas and the light map are textures of the
        // table that have arrived (the caller's guarantee), as have the indices; every
        // mesh drawn was installed only once its copy could be read, and draws no more
        // vertices than were copied; the draw commands are written into this frame's
        // data before the calls that read them.
        let use_cached_draws = indirect
            && full_count
            && self.visible_cache.as_ref().is_some_and(|c| {
                c.draws_cached == Some(testing)
                    && nofog_bounds_valid(c.draws_nofog_bounds, can_nofog, nofog_dist_sq)
            });
        let populate_cached_draws = indirect && full_count && !use_cached_draws && cache_settled;
        unsafe {
            pass.bind_index_buffer(indices.buffer, indices.offset);
            let mut pushed = false;
            if use_cached_draws {
                let buffer = frame_data.buffer();
                for (slot_idx, (pipeline, nofog_pipeline)) in
                    [(solid, solid_nofog), (with_holes, cutout_nofog)]
                        .into_iter()
                        .enumerate()
                {
                    let cached_cmds = &self.cached_cmds[slot_idx];
                    if cached_cmds.is_empty() {
                        continue;
                    }
                    let (quads, draws, binds) = self.cached_stats[slot_idx];
                    let commands = cached_cmds.len() as u32;
                    let Some((offset, bytes)) = frame_data.alloc_draw_commands(commands) else {
                        self.stats.overflowed += u64::from(commands);
                        continue;
                    };
                    bytes.copy_from_slice(cmds_as_bytes(cached_cmds));
                    self.stats.quads += quads;
                    self.stats.draws += draws;
                    self.stats.binds += binds;
                    let mut bound_buf = vk::Buffer::null();
                    for &(vertices, first_command, call_draws, nofog) in
                        &self.cached_calls[slot_idx]
                    {
                        if vertices != bound_buf {
                            bound_buf = vertices;
                            pass.bind_vertex_buffer(vertices, 0);
                        }
                        let call_pipeline = if nofog { nofog_pipeline } else { pipeline };
                        let mut done = 0;
                        while done < call_draws {
                            let n = (call_draws - done).min(MAX_INDIRECT_DRAWS);
                            pass.draw_indexed_indirect(
                                call_pipeline.index(),
                                if pushed { &[] } else { &push },
                                buffer,
                                offset
                                    + u64::from(first_command + done)
                                        * u64::from(DRAW_COMMAND_BYTES),
                                n,
                            );
                            pushed = true;
                            self.stats.calls += 1;
                            done += n;
                        }
                    }
                }
                return;
            }
            let mut max_nofog_dist_sq = f32::NEG_INFINITY;
            let mut min_fog_dist_sq = f32::INFINITY;
            let cutout_groups = if matches!(nofog_mode, NoFogMode::Never) {
                1usize
            } else {
                2usize
            };
            if indirect {
                self.cutout_items.clear();
            }
            for (slot_idx, (pipeline, nofog_pipeline, layer)) in
                [(solid, solid_nofog, 0u8), (with_holes, cutout_nofog, 1u8)]
                    .into_iter()
                    .enumerate()
            {
                let mut bound_page = None;
                let mut bound_call = None;
                let (mut layer_quads, mut layer_draws, mut layer_binds) = (0u64, 0u32, 0u32);
                self.commands.clear();
                self.calls.clear();
                let use_cutout_order = layer == 1 && indirect;
                if use_cutout_order {
                    self.bin_cutout_items(cutout_groups);
                }
                let iter_len = if use_cutout_order {
                    self.cutout_order.len()
                } else {
                    count
                };
                for idx in 0..iter_len {
                    let instance = if use_cutout_order {
                        self.cutout_order[idx] as usize
                    } else {
                        idx
                    };
                    let vi = self.visible_order[instance] as usize;
                    if !use_cutout_order && testing && !self.visible_occlude[vi].first {
                        continue;
                    }
                    let v = &self.visible[vi];
                    if layer == 0 && indirect && v.cutout_quads > 0 {
                        let group = match nofog_mode {
                            NoFogMode::Never => 0u8,
                            NoFogMode::AllSettled => u8::from(v.visibility < 1.0),
                            NoFogMode::WithinSq(thresh_sq) => {
                                let dist_sq = section_max_dist_sq(v.origin, &v.bounds, view.offset);
                                u8::from(!(v.visibility >= 1.0 && dist_sq < thresh_sq))
                            }
                        };
                        self.cutout_items.push((group, v.page, instance as u32));
                    }
                    let (runs, layer_first) = if layer == 0 {
                        if v.solid_quads == 0 {
                            continue;
                        }
                        (
                            facing::runs_with(&v.solid, v.shown, self.drawn_through),
                            v.first_vertex,
                        )
                    } else {
                        if !use_cutout_order && v.cutout_quads == 0 {
                            continue;
                        }
                        (
                            v.cutout_runs(self.drawn_through),
                            v.first_vertex + v.solid_quads * 4,
                        )
                    };
                    let section_nofog = match nofog_mode {
                        NoFogMode::Never => false,
                        NoFogMode::AllSettled => v.visibility >= 1.0,
                        NoFogMode::WithinSq(thresh_sq) => {
                            let dist_sq = section_max_dist_sq(v.origin, &v.bounds, view.offset);
                            let nf = v.visibility >= 1.0 && dist_sq < thresh_sq;
                            if nf {
                                max_nofog_dist_sq = max_nofog_dist_sq.max(dist_sq);
                            } else {
                                min_fog_dist_sq = min_fog_dist_sq.min(dist_sq);
                            }
                            nf
                        }
                    };
                    let call_pipeline = if section_nofog {
                        nofog_pipeline
                    } else {
                        pipeline
                    };
                    for (start, quads) in runs {
                        let mut quads = quads;
                        let mut first_vertex = layer_first + start * 4;
                        if bound_page != Some(v.page) {
                            bound_page = Some(v.page);
                            self.stats.binds += 1;
                            layer_binds += 1;
                            if !indirect {
                                pass.bind_vertex_buffer(v.buffer, 0);
                            }
                        }
                        if indirect && bound_call != Some((v.page, section_nofog)) {
                            bound_call = Some((v.page, section_nofog));
                            let next = self.commands.len() as u32;
                            self.calls.push((v.buffer, next, 0, section_nofog));
                        }
                        self.stats.quads += u64::from(quads);
                        layer_quads += u64::from(quads);
                        // More quads than 16-bit indices reach: in several draws.
                        while quads > 0 {
                            let n = quads.min(QUADS_PER_DRAW);
                            if indirect {
                                self.commands.push(indirect_cmd(
                                    n * 6,
                                    0,
                                    first_vertex as i32,
                                    instance as u32,
                                ));
                                if let Some(call) = self.calls.last_mut() {
                                    call.2 += 1;
                                }
                            } else {
                                pass.draw_indexed(
                                    call_pipeline.index(),
                                    if pushed { &[] } else { &push },
                                    n * 6,
                                    0,
                                    first_vertex as i32,
                                    instance as u32,
                                );
                                pushed = true;
                                self.stats.calls += 1;
                            }
                            self.stats.draws += 1;
                            layer_draws += 1;
                            quads -= n;
                            first_vertex += n * 4;
                        }
                    }
                }
                if populate_cached_draws {
                    self.cached_cmds[slot_idx].clear();
                    self.cached_cmds[slot_idx].extend_from_slice(&self.commands);
                    self.cached_calls[slot_idx].clear();
                    self.cached_calls[slot_idx].extend_from_slice(&self.calls);
                    self.cached_stats[slot_idx] = (layer_quads, layer_draws, layer_binds);
                }
                if !indirect || self.commands.is_empty() {
                    continue;
                }
                let commands = self.commands.len() as u32;
                let Some((offset, bytes)) = frame_data.alloc_draw_commands(commands) else {
                    // No room for the layer's commands: it is not drawn this frame.
                    self.stats.overflowed += u64::from(commands);
                    self.stats.draws -= commands;
                    continue;
                };
                bytes.copy_from_slice(cmds_as_bytes(&self.commands));
                let buffer = frame_data.buffer();
                let mut bound_buf = vk::Buffer::null();
                for &(vertices, first_command, draws, nofog) in &self.calls {
                    if vertices != bound_buf {
                        bound_buf = vertices;
                        pass.bind_vertex_buffer(vertices, 0);
                    }
                    let call_pipeline = if nofog { nofog_pipeline } else { pipeline };
                    let mut done = 0;
                    while done < draws {
                        let n = (draws - done).min(MAX_INDIRECT_DRAWS);
                        pass.draw_indexed_indirect(
                            call_pipeline.index(),
                            if pushed { &[] } else { &push },
                            buffer,
                            offset
                                + u64::from(first_command + done) * u64::from(DRAW_COMMAND_BYTES),
                            n,
                        );
                        pushed = true;
                        self.stats.calls += 1;
                        done += n;
                    }
                }
            }
            if populate_cached_draws && let Some(c) = &mut self.visible_cache {
                c.draws_cached = Some(testing);
                c.draws_nofog_bounds = match nofog_mode {
                    NoFogMode::Never => (can_nofog, f32::NEG_INFINITY, 0.0),
                    NoFogMode::AllSettled => (true, f32::MAX, f32::INFINITY),
                    NoFogMode::WithinSq(_) => (true, max_nofog_dist_sq, min_fog_dist_sq),
                };
            }
        }
    }

    /// Bins pre-gathered compact cutout items `(group, page, instance)` into `cutout_order`
    /// in O(N) time without re-scanning `visible[visible_order[..]]` (64-bin fast path for
    /// single-group page order, 128-bin path for mixed fog/nofog, falling back to in-place
    /// unstable sort if `page >= 64`).
    fn bin_cutout_items(&mut self, max_groups: usize) {
        const MAX_BIN_PAGES: usize = 64;
        self.cutout_order.clear();
        let total = self.cutout_items.len();
        if total == 0 {
            return;
        }
        if max_groups <= 1 {
            let mut counts = [0u32; MAX_BIN_PAGES];
            let mut max_page = 0usize;
            let mut overflow = false;
            for &(_, page, _) in &self.cutout_items {
                let p = usize::from(page);
                if p < MAX_BIN_PAGES {
                    counts[p] += 1;
                    max_page = max_page.max(p + 1);
                } else {
                    overflow = true;
                    break;
                }
            }
            if !overflow {
                let mut offsets = [0usize; MAX_BIN_PAGES];
                let mut at = 0usize;
                for (off, &cnt) in offsets[..max_page].iter_mut().zip(&counts[..max_page]) {
                    *off = at;
                    at += cnt as usize;
                }
                self.cutout_order.resize(total, 0);
                for &(_, page, instance) in &self.cutout_items {
                    let p = usize::from(page);
                    let dst = offsets[p];
                    offsets[p] = dst + 1;
                    self.cutout_order[dst] = instance;
                }
                return;
            }
        } else {
            const MAX_BINS: usize = 2 * MAX_BIN_PAGES;
            let mut counts = [0u32; MAX_BINS];
            let mut max_bin = 0usize;
            let mut overflow = false;
            for &(group, page, _) in &self.cutout_items {
                let p = usize::from(page);
                if p < MAX_BIN_PAGES {
                    let bin = usize::from(group) * MAX_BIN_PAGES + p;
                    counts[bin] += 1;
                    max_bin = max_bin.max(bin + 1);
                } else {
                    overflow = true;
                    break;
                }
            }
            if !overflow {
                let mut offsets = [0usize; MAX_BINS];
                let mut at = 0usize;
                for (off, &cnt) in offsets[..max_bin].iter_mut().zip(&counts[..max_bin]) {
                    *off = at;
                    at += cnt as usize;
                }
                self.cutout_order.resize(total, 0);
                for &(group, page, instance) in &self.cutout_items {
                    let bin = usize::from(group) * MAX_BIN_PAGES + usize::from(page);
                    let dst = offsets[bin];
                    offsets[bin] = dst + 1;
                    self.cutout_order[dst] = instance;
                }
                return;
            }
        }
        self.cutout_items.sort_unstable();
        self.cutout_order
            .extend(self.cutout_items.iter().map(|&(_, _, inst)| inst));
    }

    /// Takes in what the frame that last had `cull`'s slot found hidden.
    ///
    /// # Safety
    /// That frame has finished.
    unsafe fn take_results(&mut self, cull: &Cull<'_>) {
        let o = &mut self.occluding;
        if o.tested.len() <= cull.slot {
            o.tested.resize_with(cull.slot + 1, Default::default);
        }
        let (mut tested, count) = std::mem::take(&mut o.tested[cull.slot]);
        if !tested.is_empty() {
            // SAFETY: the caller's; the frame set this many results with this slot.
            unsafe {
                cull.occlusion
                    .read_results(cull.slot, count, &mut o.results);
            }
            (self.stats.occluded, self.stats.occluded_quads) = o.learn(&tested);
            tested.clear();
            if o.keep == Some(cull.slot) {
                o.keep = None;
                o.kept = Some(o.results.clone());
            }
        }
        o.tested[cull.slot] = (tested, 0);
    }

    /// Writes what a frame that tests needs: into the frame's data the box of each of
    /// the first `count` visible sections whose box is drawn and, if the frame
    /// `hides`, the commands that get the boxes' answers, which are the solid and
    /// cutout draws of the sections not drawn first and every translucent draw; and
    /// into the steps' results what each section's is before its box is drawn.
    /// `None`, with nothing written, if no box is drawn or there is no room.
    #[allow(clippy::too_many_arguments)]
    fn write_tested(
        &mut self,
        frame_data: &mut FrameData,
        cull: &Cull<'_>,
        count: usize,
        boxes: u32,
        view: &View,
        hides: bool,
        can_nofog: bool,
        nofog_dist_sq: f32,
        nofog_mode: NoFogMode,
    ) -> Option<Tested> {
        if boxes == 0 || count as u32 > cull.occlusion.capacity() {
            return None;
        }
        let full_count = count == self.visible.len();
        let cache_settled = self.visible_cache.as_ref().is_some_and(|c| c.settled);
        let use_cached = full_count
            && self.visible_cache.as_ref().is_some_and(|c| {
                c.tested_cached == Some((count, hides))
                    && nofog_bounds_valid(c.tested_nofog_bounds, can_nofog, nofog_dist_sq)
            });
        let commands = if use_cached {
            let cmds = self.cached_tested_cmds.len() as u32;
            let bytes = u64::from(boxes) * u64::from(CULL_BOX.bytes())
                + u64::from(cmds) * u64::from(DRAW_COMMAND_BYTES)
                + 2 * u64::from(DRAW_COMMAND_BYTES);
            if frame_data.used() + bytes > frame_data.capacity() {
                self.rest_calls.clear();
                return None;
            }
            self.rest_calls.clear();
            self.rest_calls.extend_from_slice(&self.cached_rest_calls);
            if hides {
                self.translucent_calls.clear();
                self.translucent_calls
                    .extend_from_slice(&self.cached_tested_translucent_calls);
            }
            cmds
        } else {
            let populate_cache = full_count && cache_settled;
            self.commands.clear();
            self.rest_solid_items.clear();
            self.rest_cutout_items.clear();
            self.cull_boxes.clear();
            self.cull_boxes.reserve(boxes as usize);
            if populate_cache {
                self.cached_seen_sections.clear();
                self.cached_initial_base.clear();
                self.cached_initial_base.reserve(count);
            }
            if self.occluding.tested.len() <= cull.slot {
                self.occluding
                    .tested
                    .resize_with(cull.slot + 1, Default::default);
            }
            self.occluding.initial.clear();
            self.occluding.initial.reserve(count);
            let mut quads = 0u64;
            let mut max_nofog_dist_sq = f32::NEG_INFINITY;
            let mut min_fog_dist_sq = f32::INFINITY;
            let rest_groups = if matches!(nofog_mode, NoFogMode::Never) {
                1usize
            } else {
                2usize
            };
            // Fused pass 0: build `o.initial`, pack all `CULL_BOX`es (`[u32; 7]` into L1
            // scratch), populate `tested.0`, and gather compact page-grouped occluded solid
            // and cutout items in one `0..count` scan.
            {
                let tested = &mut self.occluding.tested[cull.slot];
                tested.0.clear();
                tested.0.reserve(boxes as usize);
                tested.1 = count as u32;
                let initial = &mut self.occluding.initial;
                for (instance, &vi) in self.visible_order[..count].iter().enumerate() {
                    let idx = vi as usize;
                    let m = self.visible_occlude[idx];
                    initial.push(u32::from(!m.boxed));
                    if m.first {
                        if populate_cache {
                            self.cached_initial_base.push(1);
                            if !m.near {
                                self.cached_seen_sections.push((instance as u32, vi));
                            }
                        }
                        if !m.boxed {
                            continue;
                        }
                        let v = &self.visible[idx];
                        self.cull_boxes
                            .push(pack_cull_box(v.origin, &v.bounds, instance as u32));
                        tested.0.push(Boxed {
                            section: instance as u32,
                            slot: m.slot,
                            generation: m.generation,
                            quads: 0,
                            waited: false,
                        });
                        continue;
                    }
                    if populate_cache {
                        self.cached_initial_base.push(u32::from(!m.boxed));
                    }
                    let v = &self.visible[idx];
                    let boxed_idx = if m.boxed {
                        let b_idx = tested.0.len() as u32;
                        self.cull_boxes
                            .push(pack_cull_box(v.origin, &v.bounds, instance as u32));
                        tested.0.push(Boxed {
                            section: instance as u32,
                            slot: m.slot,
                            generation: m.generation,
                            quads: 0,
                            waited: true,
                        });
                        b_idx
                    } else {
                        u32::MAX
                    };
                    if v.solid_quads > 0 || v.cutout_quads > 0 {
                        let group = match nofog_mode {
                            NoFogMode::Never => 0u8,
                            NoFogMode::AllSettled => u8::from(v.visibility < 1.0),
                            NoFogMode::WithinSq(thresh_sq) => {
                                let dist_sq = section_max_dist_sq(v.origin, &v.bounds, view.offset);
                                let nf = v.visibility >= 1.0 && dist_sq < thresh_sq;
                                if nf {
                                    max_nofog_dist_sq = max_nofog_dist_sq.max(dist_sq);
                                } else {
                                    min_fog_dist_sq = min_fog_dist_sq.min(dist_sq);
                                }
                                u8::from(!nf)
                            }
                        };
                        if v.solid_quads > 0 {
                            self.rest_solid_items
                                .push((group, v.page, instance as u32, boxed_idx));
                        }
                        if v.cutout_quads > 0 {
                            self.rest_cutout_items.push((
                                group,
                                v.page,
                                instance as u32,
                                boxed_idx,
                            ));
                        }
                    }
                }
            }
            // Pass 1 (occluded solid, page-grouped so `draw_rest` issues <= 1 MDI call per
            // live page instead of `bands * pages`):
            if !self.rest_solid_items.is_empty() {
                bin_rest_items(
                    &mut self.rest_solid_items,
                    &mut self.rest_order,
                    rest_groups,
                );
                let tested = &mut self.occluding.tested[cull.slot];
                let mut bound = None;
                for &(instance, boxed_idx) in &self.rest_order {
                    let vi = self.visible_order[instance as usize] as usize;
                    let v = &self.visible[vi];
                    let section_nofog = match nofog_mode {
                        NoFogMode::Never => false,
                        NoFogMode::AllSettled => v.visibility >= 1.0,
                        NoFogMode::WithinSq(thresh_sq) => {
                            v.visibility >= 1.0
                                && section_max_dist_sq(v.origin, &v.bounds, view.offset) < thresh_sq
                        }
                    };
                    let rest_layer = if section_nofog { 2u8 } else { 0u8 };
                    let mut solid_run_quads = 0u32;
                    // Collapse occluded (`!first`) section facing runs to 1 contiguous draw per
                    // `(section, layer)` via `u32::MAX` (`CullWrite` zeroes >99% of them, and
                    // hardware backface culling keeps any 1-frame un-occlusion pixel-exact).
                    for (start, run) in facing::runs_with(&v.solid, v.shown, u32::MAX) {
                        if bound != Some((v.page, section_nofog)) {
                            bound = Some((v.page, section_nofog));
                            let next = self.commands.len() as u32;
                            self.rest_calls.push((rest_layer, v.buffer, next, 0));
                        }
                        solid_run_quads += run;
                        let (mut left, mut first_vertex) = (run, v.first_vertex + start * 4);
                        while left > 0 {
                            let n = left.min(QUADS_PER_DRAW);
                            self.commands.push(indirect_cmd(
                                n * 6,
                                0,
                                first_vertex as i32,
                                instance,
                            ));
                            if let Some(call) = self.rest_calls.last_mut() {
                                call.3 += 1;
                            }
                            left -= n;
                            first_vertex += n * 4;
                        }
                    }
                    quads += u64::from(solid_run_quads);
                    if boxed_idx != u32::MAX {
                        tested.0[boxed_idx as usize].quads += solid_run_quads;
                    }
                }
            }
            // Pass 2 (occluded cutout, page-grouped):
            if !self.rest_cutout_items.is_empty() {
                bin_rest_items(
                    &mut self.rest_cutout_items,
                    &mut self.rest_order,
                    rest_groups,
                );
                let tested = &mut self.occluding.tested[cull.slot];
                let mut bound = None;
                for &(instance, boxed_idx) in &self.rest_order {
                    let vi = self.visible_order[instance as usize] as usize;
                    let v = &self.visible[vi];
                    let section_nofog = match nofog_mode {
                        NoFogMode::Never => false,
                        NoFogMode::AllSettled => v.visibility >= 1.0,
                        NoFogMode::WithinSq(thresh_sq) => {
                            v.visibility >= 1.0
                                && section_max_dist_sq(v.origin, &v.bounds, view.offset) < thresh_sq
                        }
                    };
                    let rest_layer = if section_nofog { 3u8 } else { 1u8 };
                    let layer_first = v.first_vertex + v.solid_quads * 4;
                    let mut cutout_run_quads = 0u32;
                    for (start, run) in v.cutout_runs(u32::MAX) {
                        if bound != Some((v.page, section_nofog)) {
                            bound = Some((v.page, section_nofog));
                            let next = self.commands.len() as u32;
                            self.rest_calls.push((rest_layer, v.buffer, next, 0));
                        }
                        cutout_run_quads += run;
                        let (mut left, mut first_vertex) = (run, layer_first + start * 4);
                        while left > 0 {
                            let n = left.min(QUADS_PER_DRAW);
                            self.commands.push(indirect_cmd(
                                n * 6,
                                0,
                                first_vertex as i32,
                                instance,
                            ));
                            if let Some(call) = self.rest_calls.last_mut() {
                                call.3 += 1;
                            }
                            left -= n;
                            first_vertex += n * 4;
                        }
                    }
                    quads += u64::from(cutout_run_quads);
                    if boxed_idx != u32::MAX {
                        tested.0[boxed_idx as usize].quads += cutout_run_quads;
                    }
                }
            }
            let rest = self.commands.len() as u32;
            let use_cached_translucent = hides
                && self.translucent
                && full_count
                && self
                    .visible_cache
                    .as_ref()
                    .is_some_and(|c| c.translucent_draws_cached == Some(count));
            let translucent_est = if use_cached_translucent {
                self.cached_translucent_cmds.len() as u32
            } else if hides && self.translucent {
                if self.translucent_keys_ready == Some(count) {
                    self.translucent_keys.len() as u32
                } else {
                    self.visible_order[..count]
                        .iter()
                        .filter(|&&vi| self.visible[vi as usize].translucent.is_some())
                        .count() as u32
                }
            } else {
                0
            };
            // Room for all of it, and for where each part has to start.
            let bytes = u64::from(boxes) * u64::from(CULL_BOX.bytes())
                + u64::from(rest + translucent_est) * u64::from(DRAW_COMMAND_BYTES)
                + 2 * u64::from(DRAW_COMMAND_BYTES);
            if frame_data.used() + bytes > frame_data.capacity() {
                self.rest_calls.clear();
                let tested = &mut self.occluding.tested[cull.slot];
                tested.0.clear();
                tested.1 = 0;
                return None;
            }
            let before_quads = self.stats.quads;
            let before_draws = self.stats.draws;
            let before_binds = self.stats.binds;
            let before_t_drawn = self.stats.translucent_drawn;
            if use_cached_translucent {
                self.translucent_calls.clear();
                self.translucent_calls.extend(
                    self.cached_translucent_calls
                        .iter()
                        .map(|&(buf, idx, first, n)| (buf, idx, first + rest, n)),
                );
                self.commands
                    .extend_from_slice(&self.cached_translucent_cmds);
                let (sections, t_quads, t_draws, t_binds) = self.cached_translucent_stats;
                self.stats.translucent_sections = sections;
                self.stats.translucent_drawn += t_quads;
                self.stats.quads += t_quads;
                self.stats.draws += t_draws;
                self.stats.binds += t_binds;
            } else if translucent_est > 0 {
                self.translucent_commands(count);
                if populate_cache {
                    self.cached_translucent_cmds.clear();
                    self.cached_translucent_cmds
                        .extend_from_slice(&self.commands[rest as usize..]);
                    self.cached_translucent_calls.clear();
                    self.cached_translucent_calls.extend(
                        self.translucent_calls
                            .iter()
                            .map(|&(buf, idx, first, n)| (buf, idx, first - rest, n)),
                    );
                    self.cached_translucent_stats = (
                        self.stats.translucent_sections,
                        self.stats.translucent_drawn - before_t_drawn,
                        self.stats.draws - before_draws,
                        self.stats.binds - before_binds,
                    );
                    if let Some(c) = &mut self.visible_cache {
                        c.translucent_draws_cached = Some(count);
                    }
                }
            } else if hides {
                self.translucent_calls.clear();
            }
            let total_quads = quads + (self.stats.quads - before_quads);
            let total_draws = rest + (self.stats.draws - before_draws);
            let total_binds = self.stats.binds - before_binds;
            let total_t_drawn = self.stats.translucent_drawn - before_t_drawn;
            let t_sections = if translucent_est > 0 {
                self.stats.translucent_sections
            } else {
                0
            };
            self.stats.quads += quads;
            self.stats.draws += rest;
            if populate_cache {
                self.cached_tested_cmds.clear();
                self.cached_tested_cmds.extend_from_slice(&self.commands);
                self.cached_rest_calls.clear();
                self.cached_rest_calls.extend_from_slice(&self.rest_calls);
                self.cached_tested_translucent_calls.clear();
                if hides {
                    self.cached_tested_translucent_calls
                        .extend_from_slice(&self.translucent_calls);
                }
                self.cached_tested_stats = (
                    total_quads,
                    total_draws,
                    total_binds,
                    t_sections,
                    total_t_drawn,
                );
                // Extract `!first` hidden `CULL_BOX`es and `Boxed` records directly from the
                // already-built L1 buffers (zero re-packing or duplicate `facing::runs_with`).
                self.cached_hidden_boxes.clear();
                self.cached_hidden_boxed.clear();
                for (&box_rec, &b) in self
                    .cull_boxes
                    .iter()
                    .zip(&self.occluding.tested[cull.slot].0)
                {
                    if b.waited {
                        self.cached_hidden_boxes.push(box_rec);
                        self.cached_hidden_boxed.push(b);
                    }
                }
                if let Some(c) = &mut self.visible_cache {
                    c.tested_cached = Some((count, hides));
                    c.tested_nofog_bounds = match nofog_mode {
                        NoFogMode::Never => (can_nofog, f32::NEG_INFINITY, 0.0),
                        NoFogMode::AllSettled => (true, f32::MAX, f32::INFINITY),
                        NoFogMode::WithinSq(_) => (true, max_nofog_dist_sq, min_fog_dist_sq),
                    };
                }
            }
            self.commands.len() as u32
        };
        let Some((first_box, bytes)) = frame_data.alloc(boxes * CULL_BOX.words(), 4) else {
            if !use_cached {
                let tested = &mut self.occluding.tested[cull.slot];
                tested.0.clear();
                tested.1 = 0;
            }
            self.rest_calls.clear();
            return None;
        };
        // What the results will be of, when they are read back, and what they are
        // until a box's fragment says otherwise: hidden for a section whose box is
        // drawn, seen for any other.
        let o = &mut self.occluding;
        if use_cached {
            if o.tested.len() <= cull.slot {
                o.tested.resize_with(cull.slot + 1, Default::default);
            }
            let tested = &mut o.tested[cull.slot];
            tested.0.clear();
            tested.1 = count as u32;
            o.initial.clear();
            o.initial.extend_from_slice(&self.cached_initial_base);
            tested.0.extend_from_slice(&self.cached_hidden_boxed);
            let hidden_slice = cull_boxes_as_bytes(&self.cached_hidden_boxes);
            if !hidden_slice.is_empty() {
                bytes[..hidden_slice.len()].copy_from_slice(hidden_slice);
            }
            let mut records = bytes[hidden_slice.len()..]
                .as_chunks_mut::<{ CULL_BOX.bytes() as usize }>()
                .0
                .iter_mut();
            for &(section, vi) in &self.cached_seen_sections {
                let idx = vi as usize;
                let m = self.visible_occlude[idx];
                if !m.boxed {
                    continue;
                }
                o.initial[section as usize] = 0;
                let Some(record) = records.next() else {
                    break;
                };
                let v = &self.visible[idx];
                let packed = pack_cull_box(v.origin, &v.bounds, section);
                record.copy_from_slice(cull_boxes_as_bytes(std::slice::from_ref(&packed)));
                tested.0.push(Boxed {
                    section,
                    slot: m.slot,
                    generation: m.generation,
                    quads: 0,
                    waited: false,
                });
            }
        } else {
            debug_assert_eq!(self.cull_boxes.len(), boxes as usize);
            let box_bytes = cull_boxes_as_bytes(&self.cull_boxes);
            bytes[..box_bytes.len()].copy_from_slice(box_bytes);
        }
        // SAFETY: the slot's last frame has finished and its results were read
        // (`take_results`, at this frame's start); `count` is within the capacity.
        unsafe { cull.occlusion.set_results(cull.slot, &o.initial) };
        let mut offset = 0;
        if commands > 0 {
            let (at, bytes) = frame_data.alloc_draw_commands(commands)?;
            if use_cached {
                bytes.copy_from_slice(cmds_as_bytes(&self.cached_tested_cmds));
            } else {
                bytes.copy_from_slice(cmds_as_bytes(&self.commands));
            }
            offset = at;
        }
        if use_cached {
            let (q, d, b, ts, td) = self.cached_tested_stats;
            self.stats.quads += q;
            self.stats.draws += d;
            self.stats.binds += b;
            if hides && self.translucent {
                self.stats.translucent_sections = ts;
                self.stats.translucent_drawn += td;
            }
        }
        // The steps' push constants (cull.glsl): mat4 view_projection (64 B),
        // vec3 camera_offset (12 B), and 5 u32 metadata words (20 B) = 96 B.
        let mut push = [0u8; CULL_PUSH_BYTES];
        for (i, c) in view.view_projection.iter().enumerate() {
            put(&mut push, i * 4, c.to_ne_bytes());
        }
        for (i, c) in view.offset.iter().enumerate() {
            put(&mut push, 64 + i * 4, c.to_ne_bytes());
        }
        let words = [
            first_box,
            cull.occlusion.results_word(cull.slot),
            (offset / 4) as u32,
            commands,
            1,
        ];
        for (i, word) in words.iter().enumerate() {
            put(&mut push, 76 + i * 4, word.to_ne_bytes());
        }
        Some(Tested {
            push,
            boxes,
            hides,
            commands,
            offset,
        })
    }

    /// Development (the occlusion probe): if the frame just drawn, which had `slot`,
    /// tested which sections are hidden, keeps its results for
    /// [`Self::take_kept_results`] when they are read back, and says so.
    pub(crate) fn keep_results(&mut self, slot: usize) -> bool {
        let tested = self
            .occluding
            .tested
            .get(slot)
            .is_some_and(|t| !t.0.is_empty());
        self.occluding.kept = None;
        self.occluding.keep = tested.then_some(slot);
        tested
    }

    /// The results [`Self::keep_results`] asked for, once they are there: a word a
    /// section the frame drew ([`Self::drawn_sections`]), 0 for hidden.
    pub(crate) fn take_kept_results(&mut self) -> Option<Vec<u32>> {
        self.occluding.kept.take()
    }

    /// The steps to run after [`Self::draw`] and before [`Self::draw_rest`], if the
    /// frame tests which sections are hidden.
    pub(crate) fn cull_steps(&self) -> Option<CullSteps> {
        let indices = self.pool.resolve(self.indices)?;
        self.tested.map(|t| CullSteps {
            push: t.push,
            boxes: t.boxes,
            commands: t.commands,
            cube_indices: (indices.buffer, indices.offset + INDEX_BYTES),
        })
    }

    /// Draws the solid and the cutout layer of the sections [`Self::draw`] left to be
    /// tested: those the steps found that may be seen.
    ///
    /// # Safety
    /// As [`Self::draw`], which has run for this frame and this `pass`, and the steps
    /// of [`Self::cull_steps`] after it.
    pub unsafe fn draw_rest(&mut self, pass: &mut Pass<'_>, frame_data: &FrameData) {
        let (Some(tested), Some((push, _))) = (self.tested.filter(|t| t.hides), &self.drawn) else {
            return;
        };
        let Some(indices) = self.pool.resolve(self.indices) else {
            return;
        };
        let [solid, with_holes, _] = self.shader.pipelines();
        let (solid_nofog, cutout_nofog) = if self.shader == TerrainShader::Rgss {
            (
                PipelineId::TerrainRgssNoFog,
                PipelineId::TerrainRgssCutoutNoFog,
            )
        } else {
            (solid, with_holes)
        };
        let buffer = frame_data.buffer();
        let mut pushed = false;
        let mut bound_buf = vk::Buffer::null();
        // SAFETY: as in `draw`; the commands were written into this frame's data by
        // `write_tested`, and their instance counts by the steps since.
        unsafe {
            pass.bind_index_buffer(indices.buffer, indices.offset);
            for &(layer, vertices, first_command, draws) in &self.rest_calls {
                let pipeline = match layer {
                    0 => solid,
                    1 => with_holes,
                    2 => solid_nofog,
                    _ => cutout_nofog,
                };
                if vertices != bound_buf {
                    bound_buf = vertices;
                    pass.bind_vertex_buffer(vertices, 0);
                    self.stats.binds += 1;
                }
                let mut done = 0;
                while done < draws {
                    let n = (draws - done).min(MAX_INDIRECT_DRAWS);
                    pass.draw_indexed_indirect(
                        pipeline.index(),
                        if pushed { &[] } else { push },
                        buffer,
                        tested.offset
                            + u64::from(first_command + done) * u64::from(DRAW_COMMAND_BYTES),
                        n,
                    );
                    pushed = true;
                    self.stats.calls += 1;
                    done += n;
                }
            }
        }
    }
}

/// Bins pre-gathered occluded `(group, page, instance, boxed_idx)` items into `order`
/// in O(N) time so `write_tested` emits page-grouped `rest` solid and cutout calls
/// (`<= 1` MDI call per live page) while updating `Boxed::quads` in one pass.
fn bin_rest_items(
    items: &mut [(u8, u16, u32, u32)],
    order: &mut Vec<(u32, u32)>,
    max_groups: usize,
) {
    const MAX_BIN_PAGES: usize = 64;
    order.clear();
    let total = items.len();
    if total == 0 {
        return;
    }
    if max_groups <= 1 {
        let mut counts = [0u32; MAX_BIN_PAGES];
        let mut max_page = 0usize;
        let mut overflow = false;
        for &(_, page, _, _) in items.iter() {
            let p = usize::from(page);
            if p < MAX_BIN_PAGES {
                counts[p] += 1;
                max_page = max_page.max(p + 1);
            } else {
                overflow = true;
                break;
            }
        }
        if !overflow {
            let mut offsets = [0usize; MAX_BIN_PAGES];
            let mut at = 0usize;
            for (off, &cnt) in offsets[..max_page].iter_mut().zip(&counts[..max_page]) {
                *off = at;
                at += cnt as usize;
            }
            order.resize(total, (0, 0));
            for &(_, page, instance, boxed_idx) in items.iter() {
                let p = usize::from(page);
                let dst = offsets[p];
                offsets[p] = dst + 1;
                order[dst] = (instance, boxed_idx);
            }
            return;
        }
    } else {
        const MAX_BINS: usize = 2 * MAX_BIN_PAGES;
        let mut counts = [0u32; MAX_BINS];
        let mut max_bin = 0usize;
        let mut overflow = false;
        for &(group, page, _, _) in items.iter() {
            let p = usize::from(page);
            if p < MAX_BIN_PAGES {
                let bin = usize::from(group) * MAX_BIN_PAGES + p;
                counts[bin] += 1;
                max_bin = max_bin.max(bin + 1);
            } else {
                overflow = true;
                break;
            }
        }
        if !overflow {
            let mut offsets = [0usize; MAX_BINS];
            let mut at = 0usize;
            for (off, &cnt) in offsets[..max_bin].iter_mut().zip(&counts[..max_bin]) {
                *off = at;
                at += cnt as usize;
            }
            order.resize(total, (0, 0));
            for &(group, page, instance, boxed_idx) in items.iter() {
                let bin = usize::from(group) * MAX_BIN_PAGES + usize::from(page);
                let dst = offsets[bin];
                offsets[bin] = dst + 1;
                order[dst] = (instance, boxed_idx);
            }
            return;
        }
    }
    items.sort_unstable();
    order.extend(
        items
            .iter()
            .map(|&(_, _, inst, boxed_idx)| (inst, boxed_idx)),
    );
}

type CoplanarSortKey = (u64, u64, bool, std::cmp::Reverse<u32>, [i32; 3], u32);

/// Reorders contiguous back-to-front runs of sections that lie on the exact same
/// axis-aligned translucent plane (such as flat ocean water at sea level) by their
/// `(vertex_buffer, index_buffer, wide)` bind tuple. Disjoint tiles on one plane never
/// overlap on screen, so grouping them preserves pixel-exact blending while collapsing
/// per-section buffer binds and indirect draw calls.
fn coalesce_coplanar_translucent_with(
    visible: &[Visible],
    visible_order: &[u32],
    order: &mut [u32],
    scratch_keys: &mut Vec<CoplanarSortKey>,
) {
    use vk::Handle as _;
    let mut start = 0;
    while start < order.len() {
        let Some(plane) = visible[visible_order[order[start] as usize] as usize]
            .translucent
            .and_then(|t| t.plane)
        else {
            start += 1;
            continue;
        };
        let mut end = start + 1;
        while end < order.len()
            && visible[visible_order[order[end] as usize] as usize]
                .translucent
                .and_then(|t| t.plane)
                == Some(plane)
        {
            end += 1;
        }
        if end - start > 1 {
            // Pre-extract sort keys once per section instead of double-indirect random
            // gathers inside every `sort_unstable_by_key` comparison.
            scratch_keys.clear();
            scratch_keys.extend(order[start..end].iter().map(|&i| {
                let v = &visible[visible_order[i as usize] as usize];
                let t = v.translucent.expect("translucent section");
                (
                    v.buffer.as_raw(),
                    t.indices.buffer.as_raw(),
                    t.indices.wide,
                    std::cmp::Reverse(v.distance),
                    v.origin,
                    i,
                )
            }));
            scratch_keys.sort_unstable();
            for (dst, &key) in order[start..end].iter_mut().zip(scratch_keys.iter()) {
                *dst = key.5;
            }
        }
        start = end;
    }
}

#[cfg(test)]
fn coalesce_coplanar_translucent(visible: &[Visible], visible_order: &[u32], order: &mut [u32]) {
    let mut scratch = Vec::new();
    coalesce_coplanar_translucent_with(visible, visible_order, order, &mut scratch);
}

/// Projects a section's 3D AABB (`v.origin + v.bounds`) into NDC `[min_x, max_x, min_y, max_y]`.
/// Returns a full-screen barrier if any corner is behind or near the camera plane (`w <= 1e-3`).
/// Pre-factors column products (18 muls vs 96), early-rejects on `min_w`, uses a 4-corner
/// fast path for flat horizontal water (`bounds[0][1] == bounds[1][1]`), and vectorizes
/// perspective divides 4-wide via SSE2 on `x86_64`.
#[inline]
fn screen_aabb(v: &Visible, vp: &[f32; 16], offset: [f32; 3]) -> [f32; 4] {
    let ox = v.origin[0] as f32 + offset[0];
    let oy = v.origin[1] as f32 + offset[1];
    let oz = v.origin[2] as f32 + offset[2];
    let min_x0 = ox + v.bounds[0][0];
    let min_y0 = oy + v.bounds[0][1];
    let min_z0 = oz + v.bounds[0][2];
    let max_x0 = ox + v.bounds[1][0];
    let max_y0 = oy + v.bounds[1][1];
    let max_z0 = oz + v.bounds[1][2];

    let wx0 = vp[3] * min_x0;
    let wx1 = vp[3] * max_x0;
    let wy0 = vp[7] * min_y0;
    let wy1 = vp[7] * max_y0;
    let wz0 = vp[11] * min_z0 + vp[15];
    let wz1 = vp[11] * max_z0 + vp[15];
    if wx0.min(wx1) + wy0.min(wy1) + wz0.min(wz1) <= 1e-3 {
        return [-1e9, 1e9, -1e9, 1e9];
    }

    let xx0 = vp[0] * min_x0;
    let xx1 = vp[0] * max_x0;
    let xy0 = vp[4] * min_y0;
    let xy1 = vp[4] * max_y0;
    let xz0 = vp[8] * min_z0 + vp[12];
    let xz1 = vp[8] * max_z0 + vp[12];

    let yx0 = vp[1] * min_x0;
    let yx1 = vp[1] * max_x0;
    let yy0 = vp[5] * min_y0;
    let yy1 = vp[5] * max_y0;
    let yz0 = vp[9] * min_z0 + vp[13];
    let yz1 = vp[9] * max_z0 + vp[13];

    let flat_y = v.bounds[0][1] == v.bounds[1][1];
    const EPS: f32 = 1e-3;

    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is guaranteed on all x86_64 targets.
        unsafe {
            let one = _mm_set1_ps(1.0);
            let x_xz = _mm_setr_ps(xx0 + xz0, xx1 + xz0, xx0 + xz1, xx1 + xz1);
            let y_xz = _mm_setr_ps(yx0 + yz0, yx1 + yz0, yx0 + yz1, yx1 + yz1);
            let w_xz = _mm_setr_ps(wx0 + wz0, wx1 + wz0, wx0 + wz1, wx1 + wz1);

            let inv_w0 = _mm_div_ps(one, _mm_add_ps(w_xz, _mm_set1_ps(wy0)));
            let nx0 = _mm_mul_ps(_mm_add_ps(x_xz, _mm_set1_ps(xy0)), inv_w0);
            let ny0 = _mm_mul_ps(_mm_add_ps(y_xz, _mm_set1_ps(yy0)), inv_w0);
            let (min_xv, max_xv, min_yv, max_yv) = if flat_y {
                (nx0, nx0, ny0, ny0)
            } else {
                let inv_w1 = _mm_div_ps(one, _mm_add_ps(w_xz, _mm_set1_ps(wy1)));
                let nx1 = _mm_mul_ps(_mm_add_ps(x_xz, _mm_set1_ps(xy1)), inv_w1);
                let ny1 = _mm_mul_ps(_mm_add_ps(y_xz, _mm_set1_ps(yy1)), inv_w1);
                (
                    _mm_min_ps(nx0, nx1),
                    _mm_max_ps(nx0, nx1),
                    _mm_min_ps(ny0, ny1),
                    _mm_max_ps(ny0, ny1),
                )
            };
            let hmin = |v: __m128| -> f32 {
                let shuf = _mm_movehl_ps(v, v);
                let m = _mm_min_ps(v, shuf);
                let shuf2 = _mm_shuffle_ps::<0x55>(m, m);
                _mm_cvtss_f32(_mm_min_ss(m, shuf2))
            };
            let hmax = |v: __m128| -> f32 {
                let shuf = _mm_movehl_ps(v, v);
                let m = _mm_max_ps(v, shuf);
                let shuf2 = _mm_shuffle_ps::<0x55>(m, m);
                _mm_cvtss_f32(_mm_max_ss(m, shuf2))
            };
            [
                hmin(min_xv) - EPS,
                hmax(max_xv) + EPS,
                hmin(min_yv) - EPS,
                hmax(max_yv) + EPS,
            ]
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        );
        let mut project = |x: f32, y: f32, w: f32| {
            let inv_w = 1.0 / w;
            let nx = x * inv_w;
            let ny = y * inv_w;
            min_x = min_x.min(nx);
            max_x = max_x.max(nx);
            min_y = min_y.min(ny);
            max_y = max_y.max(ny);
        };
        let x_terms = [(xx0, yx0, wx0), (xx1, yx1, wx1)];
        let z_terms = [(xz0, yz0, wz0), (xz1, yz1, wz1)];
        if flat_y {
            for (xz, yz, wz) in z_terms {
                let x_yz = xy0 + xz;
                let y_yz = yy0 + yz;
                let w_yz = wy0 + wz;
                for (xx, yx, wx) in x_terms {
                    project(xx + x_yz, yx + y_yz, wx + w_yz);
                }
            }
        } else {
            let y_terms = [(xy0, yy0, wy0), (xy1, yy1, wy1)];
            for (xz, yz, wz) in z_terms {
                for (xy, yy, wy) in y_terms {
                    let x_yz = xy + xz;
                    let y_yz = yy + yz;
                    let w_yz = wy + wz;
                    for (xx, yx, wx) in x_terms {
                        project(xx + x_yz, yx + y_yz, wx + w_yz);
                    }
                }
            }
        }
        [min_x - EPS, max_x + EPS, min_y - EPS, max_y + EPS]
    }
}

#[inline]
fn aabb_overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[1] && b[0] <= a[1] && a[2] <= b[3] && b[2] <= a[3]
}

/// Reusable scratch storage for [`coalesce_disjoint_translucent`] and
/// [`coalesce_coplanar_translucent_with`].
#[derive(Default)]
struct TranslucentCoalesceScratch {
    coplanar_keys: Vec<CoplanarSortKey>,
    aabbs: Vec<[f32; 4]>,
    /// Compact 16-byte bind key `(index_buffer_raw, vertex_page, wide)`.
    keys: Vec<(u64, u16, bool)>,
    placed: Vec<bool>,
    out: Vec<u32>,
    blockers: Vec<[f32; 4]>,
}

/// Pulls matching `(vertex_buffer, index_buffer, wide)` translucent sections forward past
/// intermediate sections whose projected 2D screen AABBs are strictly disjoint. Because
/// non-overlapping sections never touch a shared pixel, relative order among all overlapping
/// sections remains strictly back-to-front while collapsing buffer binds and MDI calls.
fn coalesce_disjoint_translucent(
    visible: &[Visible],
    visible_order: &[u32],
    order: &mut Vec<u32>,
    vp: &[f32; 16],
    offset: [f32; 3],
    scratch: &mut TranslucentCoalesceScratch,
) {
    use vk::Handle as _;
    let n = order.len();
    if n < 3 {
        return;
    }
    scratch.aabbs.clear();
    scratch.keys.clear();
    scratch.aabbs.reserve(n);
    scratch.keys.reserve(n);
    for &i in order.iter() {
        let v = &visible[visible_order[i as usize] as usize];
        let t = v.translucent.expect("translucent section");
        scratch.aabbs.push(screen_aabb(v, vp, offset));
        scratch
            .keys
            .push((t.indices.buffer.as_raw(), v.page, t.indices.wide));
    }
    scratch.placed.clear();
    scratch.placed.resize(n, false);
    scratch.out.clear();
    scratch.out.reserve(n);
    for i in 0..n {
        if scratch.placed[i] {
            continue;
        }
        scratch.placed[i] = true;
        scratch.out.push(order[i]);
        let batch_key = scratch.keys[i];
        scratch.blockers.clear();
        let mut union = [
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        let limit = (i + 32).min(n);
        for j in (i + 1)..limit {
            if scratch.placed[j] {
                continue;
            }
            let box_j = scratch.aabbs[j];
            if scratch.keys[j] == batch_key {
                let blocked = !scratch.blockers.is_empty()
                    && aabb_overlaps(box_j, union)
                    && scratch.blockers.iter().any(|&b| aabb_overlaps(box_j, b));
                if !blocked {
                    scratch.placed[j] = true;
                    scratch.out.push(order[j]);
                    continue;
                }
            }
            // A full-screen barrier blocks every subsequent candidate unconditionally.
            if box_j[0] < -1e8 {
                break;
            }
            union[0] = union[0].min(box_j[0]);
            union[1] = union[1].max(box_j[1]);
            union[2] = union[2].min(box_j[2]);
            union[3] = union[3].max(box_j[3]);
            scratch.blockers.push(box_j);
            if scratch.blockers.len() >= 24 {
                break;
            }
        }
    }
    std::mem::swap(order, &mut scratch.out);
}

impl WorldRenderer {
    /// The sections the last [`Self::draw`] drew, for the occlusion probe.
    pub(crate) fn drawn_sections(&self) -> Vec<crate::occlusion_probe::DrawnSection> {
        let count = self.drawn.as_ref().map_or(0, |d| d.1);
        self.visible_order[..count]
            .iter()
            .map(|&vi| {
                let v = &self.visible[vi as usize];
                crate::occlusion_probe::DrawnSection {
                    min: std::array::from_fn(|i| v.origin[i] as f32 + v.bounds[0][i]),
                    max: std::array::from_fn(|i| v.origin[i] as f32 + v.bounds[1][i]),
                    quads: facing::runs_with(&v.solid, v.shown, self.drawn_through)
                        .chain(v.cutout_runs(self.drawn_through))
                        .map(|run| run.1)
                        .sum(),
                }
            })
            .collect()
    }

    /// Puts the first `count` visible sections that have translucent quads in the order
    /// they are drawn in: farthest first. `false` if there are none.
    fn order_translucent(&mut self, count: usize) -> bool {
        if self
            .visible_cache
            .as_ref()
            .is_some_and(|c| c.translucent_order_count == Some(count))
        {
            self.stats.translucent_sections = self.translucent_order.len() as u32;
            return !self.translucent_order.is_empty();
        }
        let visible = &self.visible;
        let visible_order = &self.visible_order[..count];
        let has_coplanar = if self.translucent_keys_ready != Some(count) {
            self.translucent_keys.clear();
            let mut coplanar = false;
            for (i, &vi) in visible_order.iter().enumerate() {
                let v = &visible[vi as usize];
                if let Some(t) = v.translucent {
                    coplanar |= t.plane.is_some();
                    self.translucent_keys
                        .push((std::cmp::Reverse(v.distance), v.origin, i as u32));
                }
            }
            self.translucent_has_coplanar = coplanar;
            coplanar
        } else {
            self.translucent_has_coplanar
        };
        // Farthest first. Two sections as far are told apart by where they are, not by
        // where their meshes happen to be in memory: the same picture every run.
        self.translucent_keys.sort_unstable();
        self.translucent_order.clear();
        self.translucent_order
            .extend(self.translucent_keys.iter().map(|&(_, _, i)| i));
        if has_coplanar {
            coalesce_coplanar_translucent_with(
                visible,
                visible_order,
                &mut self.translucent_order,
                &mut self.translucent_scratch.coplanar_keys,
            );
        }
        // On discrete GPUs, skip screen-AABB translucent coalescing while the camera moves
        // (zero per-frame CPU overhead in flight) and run it once when the view settles so
        // `VisibleCache` amortises the work; on integrated GPUs it pays back even while moving.
        let cache_settled = self.visible_cache.as_ref().is_some_and(|c| c.settled);
        if (cache_settled || !self.use_lightmap_lut)
            && let Some((vp, offset)) = self.drawn_view
        {
            coalesce_disjoint_translucent(
                visible,
                visible_order,
                &mut self.translucent_order,
                &vp,
                offset,
                &mut self.translucent_scratch,
            );
        }
        if let Some(c) = &mut self.visible_cache
            && c.settled
        {
            c.translucent_order_count = Some(count);
        }
        self.stats.translucent_sections = self.translucent_order.len() as u32;
        !self.translucent_order.is_empty()
    }

    /// Adds the commands of the translucent draws to the scratch commands, in the order
    /// they are drawn in, and notes the calls that read them.
    fn translucent_commands(&mut self, count: usize) {
        self.translucent_calls.clear();
        if !self.order_translucent(count) {
            return;
        }
        let visible = &self.visible;
        let visible_order = &self.visible_order[..count];
        let mut bound = None;
        for &i in &self.translucent_order {
            let v = &visible[visible_order[i as usize] as usize];
            let Some(t) = v.translucent else {
                continue;
            };
            let index_count = t.index_count;
            let indices = t.indices;
            let first_vertex = v.first_vertex + (v.solid_quads + v.cutout_quads) * 4;
            let buffers = (v.buffer, indices.buffer, indices.wide);
            if bound != Some(buffers) {
                bound = Some(buffers);
                self.stats.binds += 1;
                let next = self.commands.len() as u32;
                self.translucent_calls.push((v.buffer, indices, next, 0));
            }
            let quads = u64::from(index_count / 6);
            self.stats.translucent_drawn += quads;
            self.stats.quads += quads;
            self.stats.draws += 1;
            self.commands.push(indirect_cmd(
                index_count,
                indices.first,
                first_vertex as i32,
                i,
            ));
            if let Some(call) = self.translucent_calls.last_mut() {
                call.3 += 1;
            }
        }
    }

    /// Draws the translucent layer of the sections [`Self::draw`] drew, over what is in
    /// `pass` by now: the farthest section first, each section's quads in the order
    /// they were last sorted in. A fragment less than a tenth opaque is left out; the
    /// others are blended over what is behind them, and write their depth. In a frame
    /// that tested which sections are hidden, those are left out.
    ///
    /// # Safety
    /// As [`Self::draw`], which has run for this frame and this `pass`, and after it,
    /// if the frame tests, the steps of [`Self::cull_steps`].
    pub unsafe fn draw_translucent(&mut self, pass: &mut Pass<'_>, frame_data: &mut FrameData) {
        profiling::scope!("world_draw_translucent");
        // A frame that only looked wrote no commands of its own for this layer.
        let tested = self.tested.take().filter(|t| t.hides);
        let Some((push, count)) = self.drawn.take() else {
            return;
        };
        if !self.translucent {
            return;
        }
        let pipeline = self.shader.pipelines()[2];
        let mut pushed = false;
        // SAFETY: as in `draw`: the records and push constants are this frame's; every
        // mesh's indices were copied with its vertices, or into a range of their own
        // whose copy this frame may read (`install_ready`), and name only the mesh's
        // translucent vertices.
        unsafe {
            let offset = match tested {
                // Their commands were written with the tested sections', and have the
                // tests' answers.
                Some(t) => t.offset,
                None if self.draws == TerrainDraws::Indirect => {
                    let full_count = count == self.visible.len();
                    let cache_settled = self.visible_cache.as_ref().is_some_and(|c| c.settled);
                    let use_cached = full_count
                        && self
                            .visible_cache
                            .as_ref()
                            .is_some_and(|c| c.translucent_draws_cached == Some(count));
                    if use_cached {
                        if self.cached_translucent_cmds.is_empty() {
                            return;
                        }
                        let commands = self.cached_translucent_cmds.len() as u32;
                        let Some((offset, bytes)) = frame_data.alloc_draw_commands(commands) else {
                            self.stats.overflowed += u64::from(commands);
                            return;
                        };
                        bytes.copy_from_slice(cmds_as_bytes(&self.cached_translucent_cmds));
                        let (sections, quads, draws, binds) = self.cached_translucent_stats;
                        self.stats.translucent_sections = sections;
                        self.stats.translucent_drawn += quads;
                        self.stats.quads += quads;
                        self.stats.draws += draws;
                        self.stats.binds += binds;
                        let buffer = frame_data.buffer();
                        let mut bound_vb = vk::Buffer::null();
                        let mut bound_ib: Option<(vk::Buffer, bool)> = None;
                        for &(vertices, indices, first_command, call_draws) in
                            &self.cached_translucent_calls
                        {
                            if vertices != bound_vb {
                                bound_vb = vertices;
                                pass.bind_vertex_buffer(vertices, 0);
                            }
                            let ib = (indices.buffer, indices.wide);
                            if bound_ib != Some(ib) {
                                bound_ib = Some(ib);
                                pass.bind_index_buffer_of(indices.buffer, 0, indices.wide);
                            }
                            let mut done = 0;
                            while done < call_draws {
                                let n = (call_draws - done).min(MAX_INDIRECT_DRAWS);
                                pass.draw_indexed_indirect(
                                    pipeline.index(),
                                    if pushed { &[] } else { &push },
                                    buffer,
                                    offset
                                        + u64::from(first_command + done)
                                            * u64::from(DRAW_COMMAND_BYTES),
                                    n,
                                );
                                pushed = true;
                                self.stats.calls += 1;
                                done += n;
                            }
                        }
                        return;
                    }
                    let before_drawn = self.stats.translucent_drawn;
                    let before_draws = self.stats.draws;
                    let before_binds = self.stats.binds;
                    self.commands.clear();
                    self.translucent_commands(count);
                    if full_count && cache_settled {
                        self.cached_translucent_cmds.clear();
                        self.cached_translucent_cmds
                            .extend_from_slice(&self.commands);
                        self.cached_translucent_calls.clear();
                        self.cached_translucent_calls
                            .extend_from_slice(&self.translucent_calls);
                        self.cached_translucent_stats = (
                            self.stats.translucent_sections,
                            self.stats.translucent_drawn - before_drawn,
                            self.stats.draws - before_draws,
                            self.stats.binds - before_binds,
                        );
                        if let Some(c) = &mut self.visible_cache {
                            c.translucent_draws_cached = Some(count);
                        }
                    }
                    if self.commands.is_empty() {
                        return;
                    }
                    let commands = self.commands.len() as u32;
                    let Some((offset, bytes)) = frame_data.alloc_draw_commands(commands) else {
                        self.stats.overflowed += u64::from(commands);
                        self.stats.draws -= commands;
                        return;
                    };
                    bytes.copy_from_slice(cmds_as_bytes(&self.commands));
                    offset
                }
                None => {
                    if !self.order_translucent(count) {
                        return;
                    }
                    let visible = &self.visible;
                    let visible_order = &self.visible_order[..count];
                    let mut bound_vb = vk::Buffer::null();
                    let mut bound_ib: Option<(vk::Buffer, bool)> = None;
                    for &i in &self.translucent_order {
                        let v = &visible[visible_order[i as usize] as usize];
                        let Some(t) = v.translucent else {
                            continue;
                        };
                        let index_count = t.index_count;
                        let indices = t.indices;
                        let first_vertex = v.first_vertex + (v.solid_quads + v.cutout_quads) * 4;
                        let mut rebound = false;
                        if v.buffer != bound_vb {
                            bound_vb = v.buffer;
                            pass.bind_vertex_buffer(v.buffer, 0);
                            rebound = true;
                        }
                        let ib = (indices.buffer, indices.wide);
                        if bound_ib != Some(ib) {
                            bound_ib = Some(ib);
                            pass.bind_index_buffer_of(indices.buffer, 0, indices.wide);
                            rebound = true;
                        }
                        if rebound {
                            self.stats.binds += 1;
                        }
                        let quads = u64::from(index_count / 6);
                        self.stats.translucent_drawn += quads;
                        self.stats.quads += quads;
                        self.stats.draws += 1;
                        pass.draw_indexed(
                            pipeline.index(),
                            if pushed { &[] } else { &push },
                            index_count,
                            indices.first,
                            first_vertex as i32,
                            i,
                        );
                        pushed = true;
                        self.stats.calls += 1;
                    }
                    return;
                }
            };
            let buffer = frame_data.buffer();
            let mut bound_vb = vk::Buffer::null();
            let mut bound_ib: Option<(vk::Buffer, bool)> = None;
            for &(vertices, indices, first_command, draws) in &self.translucent_calls {
                if vertices != bound_vb {
                    bound_vb = vertices;
                    pass.bind_vertex_buffer(vertices, 0);
                }
                let ib = (indices.buffer, indices.wide);
                if bound_ib != Some(ib) {
                    bound_ib = Some(ib);
                    pass.bind_index_buffer_of(indices.buffer, 0, indices.wide);
                }
                let mut done = 0;
                while done < draws {
                    let n = (draws - done).min(MAX_INDIRECT_DRAWS);
                    pass.draw_indexed_indirect(
                        pipeline.index(),
                        if pushed { &[] } else { &push },
                        buffer,
                        offset + u64::from(first_command + done) * u64::from(DRAW_COMMAND_BYTES),
                        n,
                    );
                    pushed = true;
                    self.stats.calls += 1;
                    done += n;
                }
            }
        }
    }
}

impl Drop for WorldRenderer {
    fn drop(&mut self) {
        self.workers.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_leaves_sections_out_when_told_to_or_when_enough_are_hidden() {
        let mut o = Occluding::default();
        assert_eq!(o.testing(TerrainOcclusion::Off, 0), Testing::No);
        assert_eq!(o.testing(TerrainOcclusion::On, 3), Testing::Hide);
        // By itself it only looks, every so often, until enough is hidden.
        assert_eq!(o.testing(TerrainOcclusion::Auto, 0), Testing::Look);
        assert_eq!(o.testing(TerrainOcclusion::Auto, 1), Testing::No);
        assert_eq!(
            o.testing(TerrainOcclusion::Auto, OCCLUSION_TRY_EVERY),
            Testing::Look
        );
        o.judge(11, 100);
        assert_eq!(o.testing(TerrainOcclusion::Auto, 1), Testing::No);
        o.judge(12, 100);
        assert_eq!(o.testing(TerrainOcclusion::Auto, 1), Testing::Hide);
        // Between too little and enough it goes on as it is.
        for _ in 0..3 * OCCLUSION_PATIENCE {
            o.judge(6, 100);
        }
        assert_eq!(o.testing(TerrainOcclusion::Auto, 1), Testing::Hide);
        // Too little stops it only after as many frames in a row.
        for _ in 0..OCCLUSION_PATIENCE - 1 {
            o.judge(5, 100);
        }
        o.judge(6, 100);
        for _ in 0..OCCLUSION_PATIENCE - 1 {
            o.judge(0, 0);
        }
        assert_eq!(o.testing(TerrainOcclusion::Auto, 1), Testing::Hide);
        o.judge(5, 100);
        assert_eq!(o.testing(TerrainOcclusion::Auto, 1), Testing::No);
        assert_eq!(o.testing(TerrainOcclusion::On, 1), Testing::Hide);
    }

    #[test]
    fn every_section_taken_to_be_seen_has_its_turn_once_in_its_rounds() {
        let mut o = Occluding::default();
        for apart in [1, 2, OCCLUSION_SLOWEST] {
            for slot in [0u32, 5, 1000, u32::MAX] {
                let mut turns = 0;
                for _ in 0..OCCLUSION_ROUND * apart {
                    turns += u32::from(o.turn(slot, apart));
                    o.judge(0, 1);
                }
                assert_eq!(turns, 1, "slot {slot}, {apart} rounds apart");
            }
        }
    }

    #[test]
    fn a_box_that_is_large_in_the_picture_waits_more_rounds_for_its_turn() {
        // A whole section's box, its diagonal about 27.7 blocks, seen from along x.
        let bounds = [[0.0; 3], [16.0; 3]];
        let from = |away: f32| rounds_apart(&bounds, [16.0 + away, 8.0, 8.0]);
        assert_eq!(from(200.0), 1);
        assert_eq!(from(112.0), 1);
        assert_eq!(from(100.0), 2);
        assert_eq!(from(50.0), 4);
        assert_eq!(from(20.0), 8);
        assert_eq!(from(10.0), 16);
        assert_eq!(from(1.0), OCCLUSION_SLOWEST);
        // The distance is to the box, not to its middle, and none from inside it.
        assert_eq!(rounds_apart(&bounds, [8.0; 3]), OCCLUSION_SLOWEST);
        assert_eq!(rounds_apart(&bounds, [-50.0, -50.0, 8.0]), 2);
        // A thin mesh is as large as its own box.
        let slab = [[0.0, 3.0, 0.0], [4.0, 3.5, 4.0]];
        assert_eq!(rounds_apart(&slab, [2.0, 30.0, 2.0]), 1);
        assert_eq!(rounds_apart(&slab, [2.0, 20.0, 2.0]), 2);
    }

    #[test]
    fn a_hidden_box_marks_its_mesh_until_its_box_is_seen() {
        let mut o = Occluding::default();
        let boxed = |section, slot, generation, waited| Boxed {
            section,
            slot,
            generation,
            quads: 10,
            waited,
        };
        // Sections 0 and 2 are hidden; only 0 was left out for it.
        o.results = vec![0, 1, 0];
        let left_out = o.learn(&[
            boxed(0, 7, 3, true),
            boxed(1, 8, 0, true),
            boxed(2, 2, 1, false),
        ]);
        assert_eq!(left_out, (1, 10));
        assert_eq!((o.hidden[7], o.hidden[8], o.hidden[2]), (4, 0, 2));
        // Seen again, the mark goes; a new mesh in a slot is marked for itself.
        o.results = vec![1, 0];
        assert_eq!(
            o.learn(&[boxed(0, 7, 3, true), boxed(1, 2, 5, true)]),
            (1, 10)
        );
        assert_eq!((o.hidden[7], o.hidden[2]), (0, 6));
        // What an older mesh's box said does not unmark the newer one.
        o.results = vec![1];
        o.learn(&[boxed(0, 2, 1, true)]);
        assert_eq!(o.hidden[2], 6);
        // A section the results do not reach is left as it is.
        assert_eq!(o.learn(&[boxed(9, 2, 5, true)]), (0, 0));
        assert_eq!(o.hidden[2], 6);
    }

    #[test]
    fn frames_further_apart_take_more_meshes_each() {
        let after = |frames: &[u64]| {
            let (mut s, mut now) = (FrameSpacing::default(), Instant::now());
            let mut shares = s.shares(now);
            for ms in frames {
                now += Duration::from_millis(*ms);
                shares = s.shares(now);
            }
            shares
        };
        assert_eq!(after(&[]), 1);
        assert_eq!(after(&[1; 50]), 1);
        // 240, 144 and 60 Hz, and slower than that.
        assert_eq!(after(&[4; 50]), 1);
        assert_eq!(after(&[7; 50]), 2);
        assert_eq!(after(&[16; 50]), 4);
        assert_eq!(after(&[200; 50]), 4);
        // A single long frame is not the usual one.
        let mut frames = [1; 50];
        frames[49] = 100;
        assert_eq!(after(&frames), 1);
    }

    #[test]
    fn short_frames_share_a_ticks_animations() {
        let share = |ms: f64| animation_share(40, Duration::from_secs_f64(ms / 1000.0));
        assert_eq!(share(1.0), 2);
        assert_eq!(share(0.4), 1);
        assert_eq!(share(0.0001), 1);
        // A frame at 50 FPS or slower, or a stall, writes them all.
        assert_eq!(share(20.0), 40);
        assert_eq!(share(500.0), 40);
        assert_eq!(animation_share(0, Duration::from_millis(1)), 0);
    }

    #[test]
    fn quads_are_two_triangles_over_the_first_diagonal() {
        let bytes = quad_indices();
        assert_eq!(bytes.len() as u64, INDEX_BYTES);
        let index = |i: usize| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        assert_eq!(
            (0..12).map(index).collect::<Vec<_>>(),
            [0, 1, 2, 2, 3, 0, 4, 5, 6, 6, 7, 4]
        );
        // The last quad's last corner is the last vertex 16 bits can name.
        assert_eq!(index(QUADS_PER_DRAW as usize * 6 - 2), u16::MAX);
    }

    #[test]
    fn records_are_written_where_the_shaders_read_them() {
        let mut record = [0u8; 16];
        write_section(&mut record, [-3, 64, 1_000_000], 0.25);
        let word = |i: usize| u32::from_ne_bytes(record[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!(word(0) as i32, -3);
        assert_eq!(word(1), 64);
        assert_eq!(word(2), 1_000_000);
        assert_eq!(f32::from_bits(word(3)), 0.25);
        // The push constants (84 bytes): matrix offset, first section offset, packed
        // view_projection, fog colour, camera offset, sections, fog lines, atlas texel,
        // unpacked atlas TextureId, and packed (lightmap, log2(w), log2(h)).
        let fog = Fog {
            colour: [0.1, 0.2, 0.3, 1.0],
            environmental: [4.0, 5.0],
            render_distance: [6.0, 7.0],
            sky_end: 8.0,
        };
        let vp: [f32; 16] = std::array::from_fn(|i| i as f32 + 1.0);
        let push = terrain_push(
            &vp,
            30,
            [0.5, 0.25, 0.125],
            &fog,
            TextureId::MISSING,
            TextureId::MISSING,
            [1024.0, 512.0],
        );
        assert_eq!(push.len(), 128);
        let pushed = |at: usize| f32::from_ne_bytes(push[at..at + 4].try_into().unwrap());
        let pushed_u32 = |at: usize| u32::from_ne_bytes(push[at..at + 4].try_into().unwrap());
        assert_eq!(pushed(0), 1.0);
        assert_eq!(pushed(60), 16.0);
        assert_eq!([pushed(64), pushed(68), pushed(72), pushed(76)], fog.colour);
        assert_eq!([pushed(80), pushed(84), pushed(88)], [0.5, 0.25, 0.125]);
        assert_eq!(pushed_u32(92), 30);
        assert_eq!([pushed(96), pushed(100)], [1.0, -4.0]);
        assert_eq!([pushed(104), pushed(108)], [1.0, -6.0]);
        assert_eq!([pushed(112), pushed(116)], [1.0 / 1024.0, 1.0 / 512.0]);
        assert_eq!(pushed_u32(120), 0);
        assert_eq!(pushed_u32(124), (10 << 16) | (9 << 24));
        // The world record: the camera's offset, the atlas's size and the light map.
        let mut world = [0u8; WORLD.bytes() as usize];
        write_world_record(
            &mut world,
            [0.5, 0.25, 0.125],
            [1024.0, 512.0],
            TextureId::MISSING,
        );
        let float = |i: usize| f32::from_ne_bytes(world[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([float(0), float(1), float(2)], [0.5, 0.25, 0.125]);
        assert_eq!([float(3), float(4)], [1024.0, 512.0]);
        assert_eq!(world[20..24], TextureId::MISSING.index().to_ne_bytes());
        assert_eq!(world[24..28], VANILLA_HURT_COLOUR.to_ne_bytes());
        assert_eq!(argb_to_abgr(0x4DFF_0000), VANILLA_HURT_COLOUR);
        assert_eq!(argb_to_abgr(0x8011_2233), 0x8033_2211);
        write_world_record_with_hurt(
            &mut world,
            [0.5, 0.25, 0.125],
            [1024.0, 512.0],
            TextureId::MISSING,
            0x8033_2211,
        );
        assert_eq!(world[24..28], 0x8033_2211u32.to_ne_bytes());
    }

    #[test]
    fn a_section_fades_in_from_its_first_mesh() {
        let since = Instant::now();
        let after = |ms: u64| since + std::time::Duration::from_millis(ms);
        assert_eq!(visibility(since, since, 750), 0.0);
        assert_eq!(visibility(after(375), since, 750), 0.5);
        assert_eq!(visibility(after(749), since, 750), 749.0 / 750.0);
        assert_eq!(visibility(after(750), since, 750), 1.0);
        assert_eq!(visibility(after(60_000), since, 750), 1.0);
        // Whole milliseconds, as the game counts them.
        assert_eq!(
            visibility(since + std::time::Duration::from_micros(1_900), since, 750),
            1.0 / 750.0
        );
        // No fade: there at once.
        assert_eq!(visibility(since, since, 0), 1.0);
        // A clock read before the mesh was noted is no time at all.
        assert_eq!(visibility(since, after(5), 750), 0.0);
    }

    #[test]
    fn every_shader_has_a_name_of_its_own_and_two_pipelines() {
        for s in TerrainShader::ALL {
            assert_eq!(TerrainShader::parse(s.name()), Some(s));
            let [solid, cutout, translucent] = s.pipelines();
            assert_ne!(solid, cutout);
            assert_ne!(cutout, translucent);
            assert!(
                [solid, cutout, translucent]
                    .iter()
                    .all(|p| p.terrain_stages().is_some())
            );
        }
        assert_eq!(TerrainShader::parse("fancy"), None);
        assert_eq!(TerrainShader::default(), TerrainShader::Rgss);
        // No two draw with the same pipelines, and each with those of its name.
        let names: Vec<[&str; 3]> = TerrainShader::ALL
            .iter()
            .map(|s| s.pipelines().map(|p| p.terrain_stages().unwrap().0))
            .collect();
        assert_eq!(
            names,
            [
                [
                    "terrain_rgss",
                    "terrain_rgss_cutout",
                    "terrain_rgss_translucent"
                ],
                [
                    "terrain_rgss_reference",
                    "terrain_rgss_reference_cutout",
                    "terrain_rgss_reference_translucent"
                ],
                [
                    "terrain_nearest",
                    "terrain_nearest_cutout",
                    "terrain_nearest_translucent"
                ],
                [
                    "terrain_plain",
                    "terrain_plain_cutout",
                    "terrain_plain_translucent"
                ],
            ]
        );
    }

    #[test]
    fn stopping_workers_resets_in_flight_counts_for_remesh() {
        let table = super::super::testing::table();
        let chunks: Vec<(i32, i32)> = (-1..=1)
            .flat_map(|cz| (-1..=1).map(move |cx| (cx, cz)))
            .collect();
        let mut world = super::super::testing::World::new(&chunks);
        world.set(0, 0, 0, super::super::testing::stone());
        world.publish();
        let neighbourhood = world
            .scene
            .pin_if_surrounded([0, 0, 0])
            .expect("surrounded section");

        let mut pool = ruthenium_gpu::RangePool::new(PoolConfig {
            page_bytes: 1024,
            granule: 64,
            budget_bytes: 1024,
            high_watermark: 1024,
            low_watermark: 0,
            release_after: 0,
        });
        pool.add_page();
        let mesh_handle = pool.alloc(64, 64).expect("test handle");

        let mut workers = Workers::start(&table, 1);
        for _ in 0..8 {
            workers.push(Work::Mesh {
                job: Box::new(Job {
                    neighbourhood: neighbourhood.clone(),
                    urgent: false,
                    first: true,
                    since: Since {
                        at: Instant::now(),
                        frame: 0,
                    },
                }),
                options: MeshOptions {
                    shades: [1.0; 6],
                    smooth_lighting: true,
                    biome_blend: 2,
                    cutout_leaves: true,
                    greedy_merge: false,
                    group_diagonals: false,
                },
                biomes: Arc::new(BiomeTints::default()),
                camera: [0.0; 3],
                session: 1,
            });
        }
        workers.push(Work::Sort {
            session: 1,
            key: [0, 0, 0],
            mesh: mesh_handle,
            centres: Arc::new([[0.5; 3]]),
            sides: Arc::new([sort::SIDE_FRONT]),
            camera: [0.0; 3],
        });
        assert_eq!(workers.jobs_out(), 8);
        assert_eq!(workers.sorts_out(), 1);

        // Stopping mid-batch (as when Biome Blend or another remesh option changes
        // while jobs are in flight) discards queued and unread work and resets counts.
        workers.stop();
        assert_eq!(workers.jobs_out(), 0);
        assert_eq!(workers.sorts_out(), 0);
        assert!(workers.try_recv().is_none());

        // Restarted workers accept and finish new jobs cleanly.
        workers = Workers::start(&table, 1);
        workers.push(Work::Mesh {
            job: Box::new(Job {
                neighbourhood,
                urgent: false,
                first: true,
                since: Since {
                    at: Instant::now(),
                    frame: 1,
                },
            }),
            options: MeshOptions {
                shades: [1.0; 6],
                smooth_lighting: true,
                biome_blend: 4,
                cutout_leaves: true,
                greedy_merge: false,
                group_diagonals: false,
            },
            biomes: Arc::new(BiomeTints::default()),
            camera: [0.0; 3],
            session: 2,
        });
        assert_eq!(workers.jobs_out(), 1);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut received = None;
        while Instant::now() < deadline {
            if let Some(done) = workers.try_recv() {
                received = Some(done);
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(received, Some(Done::Meshed(m)) if m.session == 2));
        assert_eq!(workers.jobs_out(), 0);
        workers.stop();
    }

    /// A job that breaks is counted as come back, says which section it was for, and
    /// leaves the thread to mesh the next.
    #[test]
    fn a_job_that_breaks_costs_its_section_and_not_the_thread() {
        let table = super::super::testing::table();
        let chunks: Vec<(i32, i32)> = (-1..=1)
            .flat_map(|cz| (-1..=1).map(move |cx| (cx, cz)))
            .collect();
        let mut world = super::super::testing::World::new(&chunks);
        world.set(0, 0, 0, super::super::testing::stone());
        world.publish();
        let neighbourhood = world
            .scene
            .pin_if_surrounded([0, 0, 0])
            .expect("surrounded section");
        let mut workers = Workers::start(&table, 1);
        let mesh = |workers: &mut Workers, session| {
            workers.push(Work::Mesh {
                job: Box::new(Job {
                    neighbourhood: neighbourhood.clone(),
                    urgent: false,
                    first: true,
                    since: Since {
                        at: Instant::now(),
                        frame: 0,
                    },
                }),
                options: MeshOptions {
                    shades: [1.0; 6],
                    smooth_lighting: true,
                    biome_blend: 2,
                    cutout_leaves: true,
                    greedy_merge: false,
                    group_diagonals: false,
                },
                biomes: Arc::new(BiomeTints::default()),
                camera: [0.0; 3],
                session,
            });
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(done) = workers.try_recv() {
                    break done;
                }
                assert!(Instant::now() < deadline, "no answer to session {session}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let broke = mesh(&mut workers, BROKEN_SESSION);
        assert!(matches!(
            broke,
            Done::MeshBroke { session: BROKEN_SESSION, stamp } if stamp.section == [0, 0, 0]
        ));
        assert_eq!(workers.jobs_out(), 0);
        assert!(matches!(mesh(&mut workers, 2), Done::Meshed(m) if m.session == 2));
        workers.stop();
    }

    #[test]
    fn terrain_bands_for_device_selects_integrated_and_discrete_defaults() {
        assert_eq!(
            TerrainBands::for_device(vk::PhysicalDeviceType::INTEGRATED_GPU),
            TerrainBands::Eight
        );
        assert_eq!(
            TerrainBands::for_device(vk::PhysicalDeviceType::DISCRETE_GPU),
            TerrainBands::Four
        );
    }

    #[test]
    fn coalesce_coplanar_translucent_groups_contiguous_plane_runs_only() {
        use vk::Handle as _;
        let up = sort::side_of(1, 14);
        let sea_c = [[0.5, 14.888_889, 0.5]];
        let sea = sort::coplanar_key([0, 3, 0], sort::single_plane_side(&sea_c, &[up]), &sea_c);
        let lake_c = [[0.5, 14.5, 0.5]];
        let lake = sort::coplanar_key([0, 3, 0], sort::single_plane_side(&lake_c, &[up]), &lake_c);
        let make = |dist: u32, buf: u64, plane: Option<sort::CoplanarKey>| Visible {
            distance: dist,
            origin: [dist as i32, 0, 0],
            visibility: 1.0,
            bounds: [[0.0; 3]; 2],
            buffer: vk::Buffer::from_raw(buf),
            first_vertex: 0,
            solid_quads: 0,
            cutout_quads: 0,
            solid: [0; 7],
            cutout: [0; 7],
            diagonals: [0; 4],
            translucent: Some(VisibleTranslucent {
                index_count: 6,
                indices: IndexRange {
                    buffer: vk::Buffer::from_raw(buf),
                    first: 0,
                    wide: false,
                },
                merged: false,
                plane,
            }),
            page: buf as u16,
            shown: 0,
            diagonals_shown: 0,
        };
        // Back-to-front order: [0: sea/B, 1: sea/A, 2: sea/B, 3: non-coplanar/A, 4: sea/B, 5: lake/A, 6: sea/A]
        let visible = vec![
            make(700, 2, sea),
            make(600, 1, sea),
            make(500, 2, sea),
            make(400, 1, None),
            make(300, 2, sea),
            make(200, 1, lake),
            make(100, 1, sea),
        ];
        let visible_order: Vec<u32> = (0..visible.len() as u32).collect();
        let mut order: Vec<u32> = (0..visible.len() as u32).collect();
        coalesce_coplanar_translucent(&visible, &visible_order, &mut order);
        // Contiguous run 0..3 coalesces buffer 1 before buffer 2 (preserving 0 before 2 within buf 2).
        // Barriers at 3 (None) and 5 (different plane) stay at their exact positions.
        assert_eq!(order, vec![1, 0, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn copy_wc_to_wc_matches_exact_bytes_across_alignments_and_sizes() {
        let mut src = vec![0u8; 70_000];
        for (i, b) in src.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(131) ^ (i >> 3)) & 0xFF) as u8;
        }
        let mut dst = vec![0xAAu8; 70_000];
        for &src_off in &[0usize, 1, 7, 16, 17, 31, 32] {
            for &dst_off in &[0usize, 3, 16, 32] {
                for &len in &[
                    0usize, 1, 15, 16, 17, 31, 32, 48, 63, 64, 65, 127, 128, 4096, 65549,
                ] {
                    dst[dst_off..dst_off + len].fill(0x55);
                    // SAFETY: disjoint vectors with in-bounds offsets and lengths.
                    unsafe {
                        copy_wc_to_wc(
                            src.as_ptr().add(src_off),
                            dst.as_mut_ptr().add(dst_off),
                            len,
                        );
                    }
                    assert_eq!(
                        &dst[dst_off..dst_off + len],
                        &src[src_off..src_off + len],
                        "mismatch for src_off={src_off} dst_off={dst_off} len={len}"
                    );
                }
            }
        }
    }

    #[test]
    fn factored_screen_aabb_matches_naive_8_corner_projection() {
        let view = View::new(
            &CameraPose {
                position: [12.3, 70.5, -8.7],
                y_rot: 35.0,
                x_rot: 22.0,
                fov: 70.0,
            },
            16.0 / 9.0,
        );
        let naive = |v: &Visible, vp: &[f32; 16], offset: [f32; 3]| -> [f32; 4] {
            let min = [
                v.origin[0] as f32 + v.bounds[0][0] + offset[0],
                v.origin[1] as f32 + v.bounds[0][1] + offset[1],
                v.origin[2] as f32 + v.bounds[0][2] + offset[2],
            ];
            let max = [
                v.origin[0] as f32 + v.bounds[1][0] + offset[0],
                v.origin[1] as f32 + v.bounds[1][1] + offset[1],
                v.origin[2] as f32 + v.bounds[1][2] + offset[2],
            ];
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
            );
            for c in 0..8 {
                let x = if c & 1 == 0 { min[0] } else { max[0] };
                let y = if c & 2 == 0 { min[1] } else { max[1] };
                let z = if c & 4 == 0 { min[2] } else { max[2] };
                let w = vp[3] * x + vp[7] * y + vp[11] * z + vp[15];
                if w <= 1e-3 {
                    return [-1e9, 1e9, -1e9, 1e9];
                }
                let inv_w = 1.0 / w;
                let nx = (vp[0] * x + vp[4] * y + vp[8] * z + vp[12]) * inv_w;
                let ny = (vp[1] * x + vp[5] * y + vp[9] * z + vp[13]) * inv_w;
                min_x = min_x.min(nx);
                max_x = max_x.max(nx);
                min_y = min_y.min(ny);
                max_y = max_y.max(ny);
            }
            const EPS: f32 = 1e-3;
            [min_x - EPS, max_x + EPS, min_y - EPS, max_y + EPS]
        };
        let cases = [
            // 3D box ahead
            ([-16, -16, 32], [[0.0, 0.0, 0.0], [16.0, 16.0, 16.0]]),
            // Flat water plane ahead
            ([-32, -8, 48], [[0.0, 14.888, 0.0], [16.0, 14.888, 16.0]]),
            // Straddling camera near plane (full-screen barrier)
            ([-8, -8, -8], [[0.0, 0.0, 0.0], [16.0, 16.0, 16.0]]),
        ];
        for (origin, bounds) in cases {
            let v = Visible {
                distance: 100,
                origin,
                visibility: 1.0,
                bounds,
                buffer: vk::Buffer::null(),
                first_vertex: 0,
                solid_quads: 0,
                cutout_quads: 0,
                solid: [0; 7],
                cutout: [0; 7],
                diagonals: [0; 4],
                translucent: None,
                page: 0,
                shown: 0,
                diagonals_shown: 0,
            };
            let fast = screen_aabb(&v, &view.view_projection, view.offset);
            let want = naive(&v, &view.view_projection, view.offset);
            for (&f, &w) in fast.iter().zip(&want) {
                assert!(
                    (f - w).abs() <= 1e-5,
                    "origin={origin:?} bounds={bounds:?} fast={fast:?} want={want:?}"
                );
            }
        }
    }

    #[test]
    fn fog_start_distance_matches_fog_line_semantics() {
        // Fog::NONE (start = f32::MAX) -> infinite unfogged range.
        assert_eq!(fog_start_distance(&Fog::NONE), f32::INFINITY);

        // Zero alpha disables fog even when start/end are tight.
        let zero_alpha = Fog {
            colour: [0.5, 0.6, 0.7, 0.0],
            environmental: [0.0, 10.0],
            render_distance: [0.0, 10.0],
            sky_end: 10.0,
        };
        assert_eq!(fog_start_distance(&zero_alpha), f32::INFINITY);

        // NaN alpha conservatively disables NoFog.
        let nan_alpha = Fog {
            colour: [0.5, 0.6, 0.7, f32::NAN],
            ..Fog::NONE
        };
        assert_eq!(fog_start_distance(&nan_alpha), f32::NEG_INFINITY);
        assert_eq!(
            nofog_threshold_sq(true, fog_start_distance(&nan_alpha)),
            0.0
        );

        // Steep step (`end <= start`) STILL enables fog immediately past `start`!
        let steep = Fog {
            colour: [0.5, 0.6, 0.7, 1.0],
            environmental: [32.0, 32.0],
            render_distance: [f32::MAX, f32::MAX],
            sky_end: 32.0,
        };
        assert_eq!(fog_start_distance(&steep), 32.0);
        assert_eq!(
            nofog_threshold_sq(true, fog_start_distance(&steep)),
            (32.0 - NOFOG_MARGIN).powi(2)
        );

        // `end == +inf` disables that line, leaving the other line's start.
        let inf_env = Fog {
            colour: [0.5, 0.6, 0.7, 1.0],
            environmental: [10.0, f32::INFINITY],
            render_distance: [160.0, 192.0],
            sky_end: 192.0,
        };
        assert_eq!(fog_start_distance(&inf_env), 160.0);

        // Minimum of both lines wins (e.g. underwater/rain environmental closer than render distance).
        let underwater = Fog {
            colour: [0.1, 0.2, 0.5, 1.0],
            environmental: [-8.0, 96.0],
            render_distance: [160.0, 192.0],
            sky_end: 96.0,
        };
        assert_eq!(fog_start_distance(&underwater), -8.0);
        assert_eq!(
            nofog_threshold_sq(true, fog_start_distance(&underwater)),
            0.0
        );

        // Non-RGSS shader disables NoFog even with Fog::NONE.
        assert_eq!(nofog_threshold_sq(false, f32::INFINITY), 0.0);
    }

    #[test]
    fn section_max_dist_sq_bounds_all_eight_corners_including_protrusions() {
        let origin = [32, -16, 48];
        let bounds = [[-2.0, 0.0, -1.0], [18.0, 16.5, 17.0]];
        let offset = [-0.75, 0.25, -0.5];
        let bound_sq = section_max_dist_sq(origin, &bounds, offset);
        let mut exact_max_sq = 0.0f32;
        for c in 0..8 {
            let x = origin[0] as f32 + bounds[c & 1][0] + offset[0];
            let y = origin[1] as f32 + bounds[(c >> 1) & 1][1] + offset[1];
            let z = origin[2] as f32 + bounds[(c >> 2) & 1][2] + offset[2];
            exact_max_sq = exact_max_sq.max(x * x + y * y + z * z);
        }
        assert!((bound_sq - exact_max_sq).abs() <= 1e-4);
    }

    #[test]
    fn nofog_bounds_valid_tracks_shader_and_fog_threshold_crossings() {
        // Mixed partition: NoFog up to 9000.0, fogged starting at 11000.0.
        let mixed = (true, 9000.0, 11000.0);
        assert!(nofog_bounds_valid(mixed, true, 10000.0));
        assert!(nofog_bounds_valid(mixed, true, 11000.0));
        assert!(!nofog_bounds_valid(mixed, true, 9000.0));
        assert!(!nofog_bounds_valid(mixed, true, 11000.1));
        assert!(!nofog_bounds_valid(mixed, false, 0.0));

        // All fogged (e.g. underwater with min_fog = 2500.0).
        let all_fog = (true, f32::NEG_INFINITY, 2500.0);
        assert!(nofog_bounds_valid(all_fog, true, 0.0));
        assert!(nofog_bounds_valid(all_fog, true, 2500.0));
        assert!(!nofog_bounds_valid(all_fog, true, 2501.0));

        // All NoFog (e.g. Fog::NONE with max_nofog = 10000.0).
        let all_nofog = (true, 10000.0, f32::INFINITY);
        assert!(nofog_bounds_valid(all_nofog, true, f32::INFINITY));
        assert!(nofog_bounds_valid(all_nofog, true, 12000.0));
        assert!(!nofog_bounds_valid(all_nofog, true, 10000.0));
        assert!(!nofog_bounds_valid(all_nofog, true, 0.0));

        // Non-RGSS shader cache ignores fog threshold until shader switches to RGSS.
        let non_rgss = (false, f32::NEG_INFINITY, f32::INFINITY);
        assert!(nofog_bounds_valid(non_rgss, false, 0.0));
        assert!(!nofog_bounds_valid(non_rgss, true, f32::INFINITY));
    }

    /// Meshes out of reach are kept for the camera's return while the pool may still grow,
    /// and then only as many go as make room for a page's worth.
    #[test]
    fn hidden_meshes_go_only_when_there_is_no_more_room() {
        let pool = |pages: u64, free: u64, retiring: u64| PoolStats {
            reserved_bytes: pages * PAGE_BYTES,
            free_bytes: free,
            retiring_bytes: retiring,
            ..PoolStats::default()
        };
        // Past what is planned for, with pages to come.
        let planned = POOL_ENVELOPE / PAGE_BYTES + 1;
        assert_eq!(evict_bytes(&pool(planned, 0, 0), POOL_BUDGET), 0);
        let most = POOL_BUDGET / PAGE_BYTES;
        assert_eq!(evict_bytes(&pool(most - 1, 0, 0), POOL_BUDGET), 0);
        assert_eq!(evict_bytes(&pool(most, 0, 0), POOL_BUDGET), PAGE_BYTES);
        assert_eq!(
            evict_bytes(&pool(most, 1 << 20, 2 << 20), POOL_BUDGET),
            PAGE_BYTES - (3 << 20)
        );
        assert_eq!(evict_bytes(&pool(most, PAGE_BYTES, 0), POOL_BUDGET), 0);
        // A farther view has a larger budget: the same pool keeps what is hidden.
        let far = pool_budget(24, u64::MAX);
        assert_eq!(evict_bytes(&pool(most, 0, 0), far), 0);
        assert_eq!(evict_bytes(&pool(far / PAGE_BYTES, 0, 0), far), PAGE_BYTES);
    }

    /// A mesh too large for what is free is tried again when the pool may grow, which it
    /// does not of itself while there is room for smaller ones.
    #[test]
    fn a_mesh_that_found_no_room_is_tried_again_when_there_may_be_some() {
        const KIB: u64 = 1 << 10;
        let page = 4096 * KIB;
        let mut pool = ruthenium_gpu::RangePool::new(PoolConfig {
            page_bytes: page,
            granule: VERTEX_BYTES as u64,
            budget_bytes: page,
            low_watermark: page / 4,
            high_watermark: page + page / 2,
            release_after: 0,
        });
        pool.set_min_largest_free(512 * KIB);
        pool.add_page();
        let align = VERTEX_BYTES as u64;
        pool.alloc(2048 * KIB, align).expect("half of the page");
        let mesh = 2560 * KIB;
        assert_eq!(pool.alloc(mesh, align), Err(PoolError::Full));
        let room = |pool: &ruthenium_gpu::RangePool, budget| Room {
            free: pool.stats().free_bytes,
            budget,
        };
        let then = room(&pool, page);
        assert!(!room_again(then, room(&pool, page)));
        // A smaller budget is no reason.
        assert!(!room_again(then, room(&pool, page / 2)));
        // A farther view: nothing changes in the pool until a mesh asks.
        pool.set_budget_bytes(2 * page);
        assert!(!pool.wants_page());
        assert!(room_again(then, room(&pool, 2 * page)));
        assert_eq!(pool.alloc(mesh, align), Err(PoolError::Growing));
        assert!(pool.wants_page());
        pool.add_page();
        assert!(pool.alloc(mesh, align).is_ok());
        // Meshes that went are another.
        let then = Room {
            free: 0,
            budget: page,
        };
        let freed = |free| Room { free, budget: page };
        assert!(!room_again(then, freed(STARVED_ROOM - 1)));
        assert!(room_again(then, freed(STARVED_ROOM)));
    }

    /// The terrain's memory is planned by the columns in view, and held under half
    /// the GPU's own.
    #[test]
    fn the_terrains_memory_follows_the_view_distance() {
        // As it was up to 12 chunks, and no less under them.
        for chunks in [-1, 0, 2, 8, 12] {
            assert_eq!(pool_envelope(chunks), POOL_ENVELOPE, "{chunks}");
            assert_eq!(pool_budget(chunks, u64::MAX), POOL_BUDGET, "{chunks}");
        }
        // 49 x 49 columns against 25 x 25, and 65 x 65.
        assert_eq!(pool_envelope(24), POOL_ENVELOPE * 2401 / 625);
        assert_eq!(pool_envelope(32), POOL_ENVELOPE * 4225 / 625);
        assert_eq!(pool_budget(32, u64::MAX), 2 * pool_envelope(32));
        assert!(pool_envelope(13) > POOL_ENVELOPE);
        // What no server sends plans no more than 64 chunks do.
        assert_eq!(pool_envelope(i32::MAX), pool_envelope(64));
        // Half of a 2 GiB card's memory holds the budget of 32 chunks down, not that
        // of 16; a card with less than the budget at 12 chunks keeps that one.
        let most = 1 << 30;
        assert_eq!(pool_budget(32, most), most);
        assert_eq!(pool_budget(16, most), 2 * pool_envelope(16));
        assert_eq!(pool_budget(32, 64 << 20), POOL_BUDGET);
        assert_eq!(pool_budget(12, 64 << 20), POOL_BUDGET);
    }
}
