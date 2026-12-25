//! Particles: squares that face the camera, each showing a sprite of the particle atlas
//! or a piece of a block's or an item's picture, lit by the light map where the particle
//! is, drawn between where it was a tick ago and where it is.
//!
//! The game thread publishes the particles once a tick ([`ParticleSnapshot`]). When a
//! new snapshot arrives its records are written out once, as the GPU reads them, into
//! two lists kept from tick to tick: what is drawn with the world's solid things
//! (vanilla's opaque particle layers) and what is blended over the translucent terrain
//! (its translucent layers). A frame copies the lists into its data and draws each
//! with one instanced draw; where a particle lies between its two places, and how far a
//! growing one has grown, is the vertex shader's work. So a frame's cost is a copy, and
//! nothing is allocated once the lists have grown to their size.
//!
//! A record names its sheet (the particle atlas, the block atlas or the items'), so
//! one draw mixes them.

use std::collections::HashMap;
use std::sync::Arc;

use ruthenium_assets::model::ParticleSprite;
use ruthenium_assets::particle::{ParticleSprites, PieceSheet};
use ruthenium_data::v26_3::registries::Block;
use ruthenium_gpu::{
    DynamicBuffer, FrameData, Gpu, MAX_FRAMES_IN_FLIGHT, Pass, TextureDesc, TextureId,
    TextureTable, UploadRing, vk,
};
use ruthenium_sim::particle::{Facing, ParticleRecord, ParticleSnapshot, Sprite};
use ruthenium_sim::scene::{Frame, Scene};

use crate::atmosphere::Fog;
use crate::pipelines::PipelineId;
use crate::terrain::table::{BlockTable, Tint};
use crate::terrain::tint::{BiomeColour, BiomeTints, TintScratch};

/// Bytes of a per-instance particle vertex (`PARTICLE_VERTEX` stride in `pipelines.rs`).
const RECORD_BYTES: usize = 104;

/// Biome colours kept for the blocks whose pieces fly: more than a fight breaks.
const MAX_TINTS: usize = 4096;

/// How many particles the last frame drew, and how many it left out for want of room
/// in the frame's data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParticleStats {
    pub drawn: u32,
    pub left_out: u32,
}

/// The sheets a record's picture can be in, and what block pieces are made from.
pub(crate) struct Sources<'a> {
    pub table: &'a BlockTable,
    pub biomes: &'a BiomeTints,
    pub blend_radius: u8,
    pub block_atlas: TextureId,
    pub item_atlas: Option<TextureId>,
}

/// The frame's camera as the particles' shader takes it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ParticleCamera {
    pub position: [f64; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub partial_tick: f32,
}

type OpaqueBucket = (u32, bool, Vec<(f32, [u8; RECORD_BYTES])>);

#[derive(Debug)]
struct ParticleBufSlot {
    buf: DynamicBuffer,
    /// Snapshot identity (`ParticleRenderer::built`) currently resident in `buf`.
    built: Option<(usize, u64, u64)>,
    opaque_count: u32,
    translucent_count: u32,
    underused_frames: u16,
}

/// 2-slot persistent per-instance particle vertex buffer keyed by `FrameData::slot()`.
/// Eliminates per-frame `FrameData` copies by uploading `opaque` + `translucent` instances
/// once per tick snapshot per frame-in-flight slot.
#[derive(Debug, Default)]
struct CachedParticleBuf {
    slots: [Option<ParticleBufSlot>; MAX_FRAMES_IN_FLIGHT],
}

impl CachedParticleBuf {
    fn invalidate(&mut self) {
        for slot in self.slots.iter_mut().flatten() {
            slot.built = None;
            slot.opaque_count = 0;
            slot.translucent_count = 0;
        }
    }

    fn ensure(
        &mut self,
        gpu: &Arc<Gpu>,
        slot_idx: usize,
        needed_bytes: u64,
        allow_shrink: bool,
    ) -> Option<&mut ParticleBufSlot> {
        let slot = &mut self.slots[slot_idx];
        let mut shrink = false;
        if allow_shrink && let Some(s) = slot.as_mut() {
            if s.buf.capacity() > (64 << 10) && needed_bytes <= s.buf.capacity() / 4 {
                s.underused_frames = s.underused_frames.saturating_add(1);
                if s.underused_frames >= 240 {
                    shrink = true;
                }
            } else {
                s.underused_frames = 0;
            }
        }
        let needs_alloc = shrink
            || slot
                .as_ref()
                .is_none_or(|s| s.buf.capacity() < needed_bytes);
        if needs_alloc {
            let cap = needed_bytes.next_power_of_two().max(16 << 10);
            let buf = DynamicBuffer::new(Arc::clone(gpu), cap, vk::BufferUsageFlags::VERTEX_BUFFER)
                .ok()?;
            *slot = Some(ParticleBufSlot {
                buf,
                built: None,
                opaque_count: 0,
                translucent_count: 0,
                underused_frames: 0,
            });
        }
        slot.as_mut()
    }
}

#[derive(Debug)]
pub(crate) struct ParticleRenderer {
    /// Device handle used to allocate per-slot persistent particle vertex buffers.
    gpu: Option<Arc<Gpu>>,
    /// The particle atlas.
    sheet: TextureId,
    /// By particle type: its pictures in the atlas.
    sets: Vec<Vec<[f32; 4]>>,
    /// By item: where its pieces come from.
    items: Vec<Option<(PieceSheet, ParticleSprite)>>,
    on: bool,
    /// The snapshot the lists were written from (which one, and its number), and the
    /// level it was of.
    built: Option<(usize, u64, u64)>,
    /// The block the records' places are counted from.
    origin: [i32; 3],
    opaque: Vec<u8>,
    /// Contiguous `(texture_id, solid, first_record, count)` runs in `opaque`, grouped by
    /// `(texture, solid)` with `solid` (no `discard`) first so Early-Z/HiZ stay active and
    /// every draw uses a dynamically uniform texture index (no `nonuniformEXT`).
    opaque_runs: Vec<(u32, bool, u32, u32)>,
    translucent: Vec<u8>,
    /// Contiguous `(texture_id, first_record, count)` runs in `translucent` preserving exact
    /// snapshot draw order.
    translucent_runs: Vec<(u32, u32, u32)>,
    /// Persistent 2-slot vertex buffers holding `[opaque, translucent]` per-instance data.
    gpu_buf: CachedParticleBuf,
    /// Scratch buckets `(texture_id, solid, records)` used when grouping opaque records during
    /// `prepare`. Each entry stores `(dist_sq, record_bytes)` so dense solid buckets can
    /// sort front-to-back for Early-Z culling.
    opaque_buckets: Vec<OpaqueBucket>,
    /// Where the camera was when the lists were written, and how far from there the
    /// farthest particle of each is at most until they are written again.
    seen_from: [f64; 3],
    max_opaque_dist: f32,
    max_translucent_dist: f32,
    /// Biome colours by block and kind, as far as pieces have asked for them, and the
    /// level and the terrain (its stamp) they were read from.
    tints: HashMap<([i32; 3], u8), u32>,
    tints_read: Option<(u64, u64)>,
    scratch: TintScratch,
    active_block_animated: u128,
    stats: ParticleStats,
}

/// The sprites' sheet as a texture, to arrive in the next frame.
pub(crate) fn sheet_texture(
    textures: &mut TextureTable,
    uploads: &mut UploadRing,
    sprites: &ParticleSprites,
) -> Result<TextureId, ruthenium_gpu::Error> {
    let atlas = &sprites.atlas;
    textures.create_with(
        uploads,
        TextureDesc::rgba8(atlas.width, atlas.height),
        &[&atlas.levels[0].to_rgba8()],
        ruthenium_gpu::Arrival::NextFrame,
    )
}

impl ParticleRenderer {
    /// Takes the device handle, the sprites, and their sheet's texture ([`sheet_texture`]).
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        sheet: TextureId,
        sprites: ParticleSprites,
    ) -> ParticleRenderer {
        ParticleRenderer {
            gpu: Some(Arc::clone(gpu)),
            sheet,
            sets: sprites.sets,
            items: sprites.items,
            on: true,
            built: None,
            origin: [0; 3],
            opaque: Vec::new(),
            opaque_runs: Vec::new(),
            translucent: Vec::new(),
            translucent_runs: Vec::new(),
            gpu_buf: CachedParticleBuf::default(),
            opaque_buckets: Vec::new(),
            seen_from: [0.0; 3],
            max_opaque_dist: 0.0,
            max_translucent_dist: 0.0,
            tints: HashMap::new(),
            tints_read: None,
            scratch: TintScratch::default(),
            active_block_animated: 0,
            stats: ParticleStats::default(),
        }
    }

    /// Takes a resource reload's pictures (and their sheet's texture) in place of the
    /// ones it has.
    pub(crate) fn replace(
        &mut self,
        textures: &mut TextureTable,
        sheet: TextureId,
        sprites: ParticleSprites,
    ) {
        textures.destroy(std::mem::replace(&mut self.sheet, sheet));
        self.sets = sprites.sets;
        self.items = sprites.items;
        self.forget();
    }

    /// The pictures go with the renderer.
    pub fn destroy(self, textures: &mut TextureTable) {
        textures.destroy(self.sheet);
    }

    /// Whether particles are drawn (a development switch).
    pub fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    pub fn stats(&self) -> ParticleStats {
        self.stats
    }

    /// Whether there are any opaque or translucent particles prepared to draw this frame.
    pub fn has_any(&self) -> bool {
        self.on && (!self.opaque.is_empty() || !self.translucent.is_empty())
    }

    /// Bitmask of animated block-atlas sprite indices referenced by current particles.
    pub fn active_block_animated(&self) -> u128 {
        self.active_block_animated
    }

    /// The session is over: what was written goes, and the buffers it was drawn from.
    pub fn forget_level(&mut self) {
        self.forget();
        self.gpu_buf = CachedParticleBuf::default();
    }

    /// What was written is of other pictures or another level: written again.
    fn forget(&mut self) {
        self.built = None;
        self.tints.clear();
        self.tints_read = None;
        self.opaque.clear();
        self.opaque_runs.clear();
        self.translucent.clear();
        self.translucent_runs.clear();
        self.gpu_buf.invalidate();
        self.active_block_animated = 0;
    }

    /// Before a frame's draws: takes in the frame's snapshot if it is another than the
    /// lists were written from.
    pub fn prepare(
        &mut self,
        frame: &Frame,
        scene: &Scene,
        sources: &Sources<'_>,
        camera: [f64; 3],
        textures: &TextureTable,
    ) {
        profiling::scope!("particles_prepare");
        let snapshot: &ParticleSnapshot = &frame.particles;
        let identity = (
            std::ptr::from_ref(snapshot) as usize,
            snapshot.sequence,
            frame.epoch,
        );
        if self.built == Some(identity) {
            return;
        }
        let terrain = scene.with_terrain(|t| t.stamp());
        self.keep_tints_of(frame.epoch, terrain);
        self.built = Some(identity);
        self.opaque.clear();
        self.opaque_runs.clear();
        self.translucent.clear();
        self.translucent_runs.clear();
        self.max_opaque_dist = 0.0;
        self.max_translucent_dist = 0.0;
        self.seen_from = camera;
        for (_, _, buf) in &mut self.opaque_buckets {
            buf.clear();
        }
        self.active_block_animated = 0;
        if !self.on || snapshot.records.is_empty() {
            return;
        }
        self.origin = camera.map(|c| c.floor() as i32);
        let items = sources.item_atlas.filter(|t| textures.is_ready(*t));
        for r in &snapshot.records {
            let Some(look) = self.look(r, scene, sources, items) else {
                continue;
            };
            let tex = look.texture.index();
            let dx = (r.position[0] - camera[0]) as f32;
            let dy = (r.position[1] - camera[1]) as f32;
            let dz = (r.position[2] - camera[2]) as f32;
            let dist_sq = dx * dx + dy * dy + dz * dz;
            // (It is drawn between where it was a tick ago and where it is.)
            let old: f64 = (0..3).map(|i| (r.old[i] - camera[i]).powi(2)).sum();
            let bound = dist_sq.max(old as f32).sqrt() + r.size.max(r.size_end) * 2.0 + 4.0;
            if look.translucent {
                self.max_translucent_dist = self.max_translucent_dist.max(bound);
                let idx = (self.translucent.len() / RECORD_BYTES) as u32;
                let at = self.translucent.len();
                self.translucent.resize(at + RECORD_BYTES, 0);
                let record = <&mut [u8; RECORD_BYTES]>::try_from(&mut self.translucent[at..])
                    .expect("its size");
                write_record(record, r, &look, self.origin);
                if let Some(last) = self.translucent_runs.last_mut().filter(|r| r.0 == tex) {
                    last.2 += 1;
                } else {
                    self.translucent_runs.push((tex, idx, 1));
                }
            } else {
                self.max_opaque_dist = self.max_opaque_dist.max(bound);
                let solid = look.opaque && r.colour[3] >= 0.1 && r.colour_end[3] >= 0.1;
                let bucket = if let Some(pos) = self
                    .opaque_buckets
                    .iter()
                    .position(|b| b.0 == tex && b.1 == solid)
                {
                    &mut self.opaque_buckets[pos].2
                } else {
                    self.opaque_buckets.push((tex, solid, Vec::new()));
                    &mut self.opaque_buckets.last_mut().expect("pushed").2
                };
                let mut record = [0u8; RECORD_BYTES];
                write_record(&mut record, r, &look, self.origin);
                bucket.push((dist_sq, record));
            }
        }
        // Pack opaque buckets contiguously into `self.opaque`, emitting `solid` runs first
        // (sorted front-to-back when dense) so they populate Early-Z/HiZ before occluded
        // particles behind them and before any `discard`-based cutout particles.
        let mut cursor = 0u32;
        for pass_solid in [true, false] {
            for (tex, solid, buf) in &mut self.opaque_buckets {
                if *solid != pass_solid || buf.is_empty() {
                    continue;
                }
                if *solid && buf.len() > 16 {
                    buf.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                }
                let count = buf.len() as u32;
                self.opaque.reserve(buf.len() * RECORD_BYTES);
                for (_, rec) in buf.iter() {
                    self.opaque.extend_from_slice(rec);
                }
                self.opaque_runs.push((*tex, *solid, cursor, count));
                cursor += count;
            }
        }
    }

    /// Forgets the biome colours read from other terrain than the level `epoch`'s at
    /// stamp `terrain`: another level's, or this one's before anything changed in it.
    /// Biomes filled or sent anew, and chunks come or gone, change the blends; new
    /// pieces are coloured as the terrain is now, as the game colours each piece when
    /// it is made.
    fn keep_tints_of(&mut self, epoch: u64, terrain: u64) {
        if self.tints_read != Some((epoch, terrain)) || self.tints.len() > MAX_TINTS {
            self.tints.clear();
            self.tints_read = Some((epoch, terrain));
        }
    }

    /// Which sheet a particle's picture is in, where, what it is multiplied by and
    /// whether it is blended. `None` for a picture that is not there (an item's, while
    /// the items' atlas has not arrived).
    fn look(
        &mut self,
        r: &ParticleRecord,
        scene: &Scene,
        sources: &Sources<'_>,
        items: Option<TextureId>,
    ) -> Option<Look> {
        match r.sprite {
            Sprite::Sheet { set, pick } => {
                let set = self.sets.get(set as usize)?;
                let uv = *set.get(pick.index(set.len()))?;
                Some(Look {
                    texture: self.sheet,
                    uv,
                    colour: r.colour,
                    colour_end: r.colour_end,
                    translucent: r.translucent,
                    opaque: false,
                })
            }
            Sprite::Block {
                state,
                tint_at,
                piece,
            } => {
                let sprite = sources.table.models.particle(state);
                if let Some(i) = sprite.animated_sprite {
                    self.active_block_animated |= ruthenium_assets::anim_bit(usize::from(i));
                }
                let tint = self.block_tint(scene, sources, state, tint_at);
                let scale = |c: f32, shift: u32| c * (((tint >> shift) & 0xFF) as f32 / 255.0);
                let tinted = |[red, green, blue, alpha]: [f32; 4]| {
                    [scale(red, 16), scale(green, 8), scale(blue, 0), alpha]
                };
                Some(Look {
                    texture: sources.block_atlas,
                    uv: piece_uv(sprite.uv, piece),
                    colour: tinted(r.colour),
                    colour_end: tinted(r.colour_end),
                    translucent: sprite.translucent,
                    opaque: sprite.opaque,
                })
            }
            Sprite::Item { item, piece } => {
                let (sheet, sprite) = (*self.items.get(usize::try_from(item).ok()?)?)?;
                let texture = match sheet {
                    PieceSheet::Blocks => {
                        if let Some(i) = sprite.animated_sprite {
                            self.active_block_animated |=
                                ruthenium_assets::anim_bit(usize::from(i));
                        }
                        sources.block_atlas
                    }
                    PieceSheet::Items => items?,
                };
                Some(Look {
                    texture,
                    uv: piece_uv(sprite.uv, piece),
                    colour: r.colour,
                    colour_end: r.colour_end,
                    translucent: sprite.translucent,
                    opaque: sprite.opaque,
                })
            }
            // A block marker: the whole picture, untinted, blended as the picture says
            // (`Layer.bySprite`).
            Sprite::BlockWhole { state } => {
                if state as usize >= sources.table.states.len() {
                    return None;
                }
                let sprite = sources.table.models.particle(state);
                if let Some(i) = sprite.animated_sprite {
                    self.active_block_animated |= ruthenium_assets::anim_bit(usize::from(i));
                }
                Some(Look {
                    texture: sources.block_atlas,
                    uv: sprite.uv,
                    colour: r.colour,
                    colour_end: r.colour_end,
                    translucent: sprite.translucent,
                    opaque: sprite.opaque,
                })
            }
            Sprite::SheetPiece { set, piece } => {
                let uv = *self.sets.get(set as usize)?.first()?;
                Some(Look {
                    texture: self.sheet,
                    uv: piece_uv(uv, piece),
                    colour: r.colour,
                    colour_end: r.colour_end,
                    translucent: r.translucent,
                    opaque: false,
                })
            }
        }
    }

    /// What a block's pieces are multiplied by (`colorAsTerrainParticle` of its first
    /// tint layer), 0xRRGGBB: white for a block that is not coloured, and for grass
    /// blocks, whose pieces are of their dirt.
    fn block_tint(
        &mut self,
        scene: &Scene,
        sources: &Sources<'_>,
        state: u32,
        at: [i32; 3],
    ) -> u32 {
        const WHITE: u32 = 0xFF_FFFF;
        if state as usize >= sources.table.states.len() {
            return WHITE;
        }
        let info = sources.table.state(state);
        let (first, count) = info.tints;
        if count == 0 || u32::from(info.block) == Block::GrassBlock as u32 {
            return WHITE;
        }
        let (kind, dy, hand) = match sources.table.tints.get(first as usize) {
            Some(&Tint::Constant(c)) => return c & WHITE,
            Some(&Tint::Biome { kind, dy, hand }) => (kind, dy, hand),
            None => return WHITE,
        };
        let block = [at[0], at[1] + i32::from(dy), at[2]];
        if let Some(&known) = self.tints.get(&(block, kind as u8)) {
            return known;
        }
        let colour = self
            .biome_colour(scene, sources, kind, block)
            .unwrap_or(hand)
            & WHITE;
        self.tints.insert((block, kind as u8), colour);
        colour
    }

    /// A biome colour at a block, blended as the terrain's.
    fn biome_colour(
        &mut self,
        scene: &Scene,
        sources: &Sources<'_>,
        kind: BiomeColour,
        block: [i32; 3],
    ) -> Option<u32> {
        let section = block.map(|c| c >> 4);
        let neighbourhood = scene.pin(section)?;
        self.scratch.clear();
        self.scratch.colour(
            &neighbourhood,
            sources.biomes,
            sources.blend_radius,
            kind,
            [block[0] & 15, block[1] & 15, block[2] & 15],
        )
    }

    /// The fog a list is drawn in, seen from `camera`: none if all of it is nearer than
    /// where the fog starts. The lists are written once a tick, and not at all while the
    /// server has the game frozen: the camera goes on meanwhile.
    fn fog_for<'a>(&self, fog: &'a Fog, camera: [f64; 3], translucent: bool) -> &'a Fog {
        let farthest = if translucent {
            self.max_translucent_dist
        } else {
            self.max_opaque_dist
        };
        let moved: f64 = (0..3)
            .map(|i| (camera[i] - self.seen_from[i]).powi(2))
            .sum();
        let start = fog.environmental[0].min(fog.render_distance[0]);
        if fog.colour[3] > 0.0 && farthest + (moved.sqrt() as f32) < start {
            &Fog::NONE
        } else {
            fog
        }
    }

    /// Draws one of the two lists: the particles drawn with the world's solid things, or
    /// (`translucent`) those blended over what is behind them. `records` are the word
    /// offsets of the frame's WORLD_MATRIX and WORLD records.
    ///
    /// # Safety
    /// `pass` is of the frame being recorded and has a depth attachment, the records were
    /// written this frame, and the block atlas and the light map have arrived.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        records: (u32, u32),
        textures: &TextureTable,
        fog: &Fog,
        camera: &ParticleCamera,
        translucent: bool,
        indices: (ruthenium_gpu::vk::Buffer, u64),
    ) {
        let list = if translucent {
            &self.translucent
        } else {
            self.stats = ParticleStats::default();
            &self.opaque
        };
        if list.is_empty() || !self.on || !textures.is_ready(self.sheet) {
            return;
        }
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        let opaque_len = self.opaque.len();
        let total_bytes = opaque_len + self.translucent.len();
        // Only allow idle buffer shrinking on the first particle draw of this frame: a
        // buffer replaced after it would be written a second time for the translucent pass.
        let allow_shrink = !translucent || opaque_len == 0;
        let Some(slot) =
            self.gpu_buf
                .ensure(gpu, frame_data.slot(), total_bytes as u64, allow_shrink)
        else {
            self.stats.left_out += (list.len() / RECORD_BYTES) as u32;
            return;
        };
        if slot.built != self.built || self.built.is_none() {
            let dst = slot.buf.as_mut_slice(total_bytes);
            dst[..opaque_len].copy_from_slice(&self.opaque);
            dst[opaque_len..].copy_from_slice(&self.translucent);
            slot.built = self.built;
            slot.opaque_count = (opaque_len / RECORD_BYTES) as u32;
            slot.translucent_count = (self.translucent.len() / RECORD_BYTES) as u32;
        }
        let buf_raw = slot.buf.raw();
        let opaque_count = slot.opaque_count;
        let count_u32 = if translucent {
            slot.translucent_count
        } else {
            opaque_count
        };
        if count_u32 == 0 {
            return;
        }
        self.stats.drawn += count_u32;
        let draw_fog = self.fog_for(fog, camera.position, translucent);
        let mut push = particle_push(records, 0, draw_fog, camera, self.origin, 0);
        // SAFETY: `buf_raw` holds `[opaque, translucent]` 104-byte per-instance records for
        // this frame-in-flight slot, and the shared quad index buffer has >= 6 u16 indices.
        unsafe {
            pass.bind_vertex_buffer(buf_raw, 0);
            pass.bind_index_buffer(indices.0, indices.1);
        }
        if translucent {
            let pipeline = PipelineId::ParticleTranslucent.index();
            for &(tex, run_start, run_count) in &self.translucent_runs {
                if run_start >= count_u32 {
                    break;
                }
                let draw_count = run_count.min(count_u32 - run_start);
                push[92..96].copy_from_slice(&tex.to_ne_bytes());
                // SAFETY: `buf_raw` holds all opaque + translucent instances; every instance in
                // this run uses `tex`, which arrived before being added to `runs`.
                unsafe {
                    pass.draw_indexed_instances(
                        pipeline,
                        &push,
                        6,
                        0,
                        0,
                        opaque_count + run_start,
                        draw_count,
                    );
                };
            }
        } else {
            for &(tex, solid, run_start, run_count) in &self.opaque_runs {
                if run_start >= count_u32 {
                    break;
                }
                let draw_count = run_count.min(count_u32 - run_start);
                push[92..96].copy_from_slice(&tex.to_ne_bytes());
                let pipeline = if solid {
                    PipelineId::ParticleSolid.index()
                } else {
                    PipelineId::ParticleOpaque.index()
                };
                // SAFETY: `buf_raw` holds all opaque instances; every instance in this run uses
                // `tex`, which arrived before being added to `runs`.
                unsafe {
                    pass.draw_indexed_instances(pipeline, &push, 6, 0, 0, run_start, draw_count);
                };
            }
        }
    }
}

/// A particle's picture and colour, found.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    texture: TextureId,
    /// Left, top, right, bottom.
    uv: [f32; 4],
    colour: [f32; 4],
    colour_end: [f32; 4],
    translucent: bool,
    opaque: bool,
}

/// The quarter of a picture a piece shows (`TerrainParticle.getU0` and its like):
/// `piece` quarters in from the picture's left and top, mirrored sideways.
fn piece_uv([u0, v0, u1, v1]: [f32; 4], [uo, vo]: [f32; 2]) -> [f32; 4] {
    let u = |offset: f32| u0 + (u1 - u0) * offset;
    let v = |offset: f32| v0 + (v1 - v0) * offset;
    [
        u((uo + 1.0) / 4.0),
        v(vo / 4.0),
        u(uo / 4.0),
        v((vo + 1.0) / 4.0),
    ]
}

/// Writes one 104-byte per-instance particle vertex (`PARTICLE_VERTEX`).
fn write_record(out: &mut [u8; RECORD_BYTES], r: &ParticleRecord, look: &Look, origin: [i32; 3]) {
    let from_origin = |p: [f64; 3]| [0, 1, 2].map(|i| (p[i] - f64::from(origin[i])) as f32);
    let (old, position) = (from_origin(r.old), from_origin(r.position));
    let (age, lifetime) = r
        .grow
        .map_or((0.0, 0.0), |(age, lifetime)| (age as f32, lifetime as f32));
    // `ARGB.colorFromFloat`'s whole 255ths, red in the low byte.
    let colour = |c: [f32; 4]| {
        let packed = ruthenium_sim::particle::pack_colour(c);
        (packed & 0xFF00_FF00) | (packed >> 16 & 0xFF) | (packed & 0xFF) << 16
    };
    let (facing, turn, turn_end) = match r.facing {
        Facing::Camera { roll } => (0u32, [roll[0], 0.0, 0.0, 0.0], [roll[1], 0.0, 0.0, 0.0]),
        Facing::Upright { roll } => (1u32, [roll[0], 0.0, 0.0, 0.0], [roll[1], 0.0, 0.0, 0.0]),
        Facing::Fixed { rotation } => (2u32, rotation[0], rotation[1]),
    };
    let pack_light = |l: u32| (l & 0xFF) | (((l >> 16) & 0xFF) << 8);
    let packed_lights = pack_light(r.light) | (pack_light(r.light_end) << 16);
    let words = [
        // loc 0 (offset 0): old_size = [old.x, old.y, old.z, size]
        old[0].to_bits(),
        old[1].to_bits(),
        old[2].to_bits(),
        r.size.to_bits(),
        // loc 1 (offset 16): pos_size_end = [pos.x, pos.y, pos.z, size_end]
        position[0].to_bits(),
        position[1].to_bits(),
        position[2].to_bits(),
        r.size_end.to_bits(),
        // loc 2 (offset 32): uv = [u0, v0, u1, v1]
        look.uv[0].to_bits(),
        look.uv[1].to_bits(),
        look.uv[2].to_bits(),
        look.uv[3].to_bits(),
        // loc 3 (offset 48): col_light_facing = [colour, colour_end, packed_lights, facing & 3]
        colour(look.colour),
        colour(look.colour_end),
        packed_lights,
        facing & 3,
        // loc 4 (offset 64): turn
        turn[0].to_bits(),
        turn[1].to_bits(),
        turn[2].to_bits(),
        turn[3].to_bits(),
        // loc 5 (offset 80): turn_end
        turn_end[0].to_bits(),
        turn_end[1].to_bits(),
        turn_end[2].to_bits(),
        turn_end[3].to_bits(),
        // loc 6 (offset 96): grow = [age, lifetime]
        age.to_bits(),
        lifetime.to_bits(),
    ];
    let (out, _) = out.as_chunks_mut::<4>();
    for (w, o) in words.iter().zip(out) {
        *o = w.to_ne_bytes();
    }
}

/// Bytes of `particle.vert`'s and `particle.frag`'s push constants.
const PUSH_BYTES: usize = 96;

fn particle_push(
    records: (u32, u32),
    first: u32,
    fog: &Fog,
    camera: &ParticleCamera,
    origin: [i32; 3],
    texture: u32,
) -> [u8; PUSH_BYTES] {
    let mut push = [0u8; PUSH_BYTES];
    let mut put = |at: usize, word: [u8; 4]| push[at..at + 4].copy_from_slice(&word);
    put(0, records.0.to_ne_bytes());
    put(4, records.1.to_ne_bytes());
    put(8, first.to_ne_bytes());
    put(12, 1u32.to_ne_bytes());
    for (i, c) in fog.colour.iter().enumerate() {
        put(16 + i * 4, c.to_ne_bytes());
    }
    let [environmental, render_distance] = fog.lines();
    put(32, environmental[0].to_ne_bytes());
    put(36, environmental[1].to_ne_bytes());
    put(40, render_distance[0].to_ne_bytes());
    put(44, render_distance[1].to_ne_bytes());
    for i in 0..3 {
        put(48 + i * 4, camera.right[i].to_ne_bytes());
        put(64 + i * 4, camera.up[i].to_ne_bytes());
        let from_camera = (f64::from(origin[i]) - camera.position[i]) as f32;
        put(80 + i * 4, from_camera.to_ne_bytes());
    }
    put(60, camera.partial_tick.to_ne_bytes());
    put(92, texture.to_ne_bytes());
    push
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_data::v26_3::registries::ParticleType;
    use ruthenium_sim::particle::Pick;

    fn record() -> ParticleRecord {
        ParticleRecord {
            old: [10.25, 64.0, -3.5],
            position: [10.5, 64.5, -3.0],
            size: 0.15,
            size_end: 0.25,
            grow: Some((3, 12)),
            colour: [1.0, 0.6, 0.0, 0.5],
            colour_end: [0.0, 0.0, 1.0, 1.0],
            light: 7 << 4 | 15 << 20,
            light_end: 200 | 16 << 16,
            facing: Facing::Fixed {
                rotation: [[0.0, 0.5, 0.0, 0.75], [1.0, 0.0, 0.0, 0.0]],
            },
            sprite: Sprite::Sheet {
                set: ParticleType::Crit,
                pick: Pick::First,
            },
            translucent: false,
        }
    }

    fn word_at(bytes: &[u8], byte_offset: usize) -> u32 {
        u32::from_ne_bytes(bytes[byte_offset..byte_offset + 4].try_into().unwrap())
    }

    #[test]
    fn a_record_is_written_where_the_shader_reads_it() {
        let look = Look {
            texture: TextureId::MISSING,
            uv: [0.25, 0.5, 0.75, 1.0],
            colour: [1.0, 0.6, 0.0, 0.5],
            colour_end: [0.0, 0.0, 1.0, 1.0],
            translucent: false,
            opaque: true,
        };
        let mut out = [0u8; RECORD_BYTES];
        write_record(&mut out, &record(), &look, [10, 64, -4]);
        assert_eq!(RECORD_BYTES, 104);
        assert_eq!(
            RECORD_BYTES as u32,
            crate::pipelines::PARTICLE_VERTEX.stride
        );
        // loc 0 (0..16): old_size
        assert_eq!(f32::from_bits(word_at(&out, 0)), 0.25);
        assert_eq!(f32::from_bits(word_at(&out, 12)), 0.15);
        // loc 1 (16..32): pos_size_end
        assert_eq!(f32::from_bits(word_at(&out, 16)), 0.5);
        assert_eq!(f32::from_bits(word_at(&out, 24)), 1.0);
        assert_eq!(f32::from_bits(word_at(&out, 28)), 0.25);
        // loc 2 (32..48): uv
        assert_eq!(f32::from_bits(word_at(&out, 32)), 0.25);
        assert_eq!(f32::from_bits(word_at(&out, 44)), 1.0);
        // loc 3 (48..64): col_light_facing
        // Red in the low byte: 255, 153, 0, and half alpha rounded down.
        assert_eq!(word_at(&out, 48), 0x7F00_99FF);
        assert_eq!(word_at(&out, 52), 0xFFFF_0000);
        // packed_lights: (block=112) | (sky=240 << 8) | (block_end=200 << 16) | (sky_end=16 << 24)
        assert_eq!(
            word_at(&out, 56),
            112 | (240 << 8) | (200 << 16) | (16 << 24)
        );
        assert_eq!(word_at(&out, 60), 2);
        // loc 4 (64..80): turn
        assert_eq!(f32::from_bits(word_at(&out, 68)), 0.5);
        assert_eq!(f32::from_bits(word_at(&out, 76)), 0.75);
        // loc 5 (80..96): turn_end
        assert_eq!(f32::from_bits(word_at(&out, 80)), 1.0);
        // loc 6 (96..104): grow = [age, lifetime]
        assert_eq!(f32::from_bits(word_at(&out, 96)), 3.0);
        assert_eq!(f32::from_bits(word_at(&out, 100)), 12.0);
        // One that does not grow has no lifetime.
        let still = ParticleRecord {
            grow: None,
            ..record()
        };
        write_record(&mut out, &still, &look, [0; 3]);
        assert_eq!(f32::from_bits(word_at(&out, 100)), 0.0);
    }

    #[test]
    fn a_piece_is_a_quarter_of_its_picture_mirrored() {
        // A picture from 0.5 to 0.75 across and 0 to 0.5 down; a piece two quarters in
        // across and none down.
        let uv = piece_uv([0.5, 0.0, 0.75, 0.5], [2.0, 0.0]);
        assert_eq!(uv, [0.6875, 0.0, 0.625, 0.125]);
        // Its left is to the right of its right: mirrored.
        assert!(uv[0] > uv[2]);
    }

    #[test]
    fn the_push_constants_are_laid_out_as_the_shader_declares_them() {
        let camera = ParticleCamera {
            position: [10.75, 65.0, -3.5],
            right: [1.0, 2.0, 3.0],
            up: [4.0, 5.0, 6.0],
            partial_tick: 0.25,
        };
        let push = particle_push((7, 9), 11, &Fog::NONE, &camera, [10, 64, -4], 17);
        let word = |at: usize| u32::from_ne_bytes(push[at..at + 4].try_into().unwrap());
        assert_eq!([word(0), word(4), word(8), word(12)], [7, 9, 11, 1]);
        assert_eq!(word(92), 17);
        assert_eq!(f32::from_bits(word(48)), 1.0);
        assert_eq!(f32::from_bits(word(60)), 0.25);
        assert_eq!(f32::from_bits(word(72)), 6.0);
        // The origin from the camera.
        assert_eq!(
            [80, 84, 88].map(|at| f32::from_bits(word(at))),
            [-0.75, -1.0, -0.5]
        );
    }

    /// A renderer without a GPU or pictures.
    fn empty() -> ParticleRenderer {
        ParticleRenderer {
            gpu: None,
            sheet: TextureId::MISSING,
            sets: Vec::new(),
            items: Vec::new(),
            on: true,
            built: None,
            origin: [0; 3],
            opaque: Vec::new(),
            opaque_runs: Vec::new(),
            translucent: Vec::new(),
            translucent_runs: Vec::new(),
            gpu_buf: CachedParticleBuf::default(),
            opaque_buckets: Vec::new(),
            seen_from: [0.0; 3],
            max_opaque_dist: 0.0,
            max_translucent_dist: 0.0,
            tints: HashMap::new(),
            tints_read: None,
            scratch: TintScratch::default(),
            active_block_animated: 0,
            stats: ParticleStats::default(),
        }
    }

    /// The lists are written once a tick, and not again while the game is frozen: the
    /// fog reaches particles the camera has moved away from since.
    #[test]
    fn particles_are_fogged_by_where_the_camera_is_now() {
        let mut renderer = empty();
        renderer.seen_from = [100.0, 64.0, 100.0];
        (renderer.max_opaque_dist, renderer.max_translucent_dist) = (6.0, 12.0);
        let fog = Fog {
            colour: [0.2, 0.0, 0.0, 1.0],
            environmental: [10.0, 96.0],
            render_distance: [180.0, 200.0],
            sky_end: 96.0,
        };
        let there = [100.0, 64.0, 100.0];
        assert_eq!(*renderer.fog_for(&fog, there, false), Fog::NONE);
        assert_eq!(*renderer.fog_for(&fog, there, true), fog);
        let away = [100.0, 64.0, 130.0];
        assert_eq!(*renderer.fog_for(&fog, away, false), fog);
    }

    /// Leaves fall to pieces in plains, the biome all around becomes swamp, and more
    /// leaves fall at the same block: the new pieces take the swamp's colour, as the
    /// terrain does, not the plains' colour read for the first ones.
    #[test]
    fn pieces_made_after_a_biome_changed_take_its_colour() {
        use crate::terrain::testing;
        use crate::terrain::tint::tests::{tints, world};
        let table = testing::table();
        let biomes = tints();
        let sources = Sources {
            table: &table,
            biomes: &biomes,
            blend_radius: 2,
            block_atlas: TextureId::MISSING,
            item_atlas: None,
        };
        let mut renderer = empty();
        let chunks: Vec<(i32, i32)> = (-1..=1)
            .flat_map(|x| (-1..=1).map(move |z| (x, z)))
            .collect();
        let mut w = world(1, &chunks);
        w.publish();
        let (grass, at) = (testing::grass(), [8, 5, 8]);
        let stamp = |w: &testing::World| w.scene.with_terrain(|t| t.stamp());
        renderer.keep_tints_of(1, stamp(&w));
        let plains = renderer.block_tint(&w.scene, &sources, grass, at);
        assert_eq!(plains, 0x79_C05A);
        // `/fillbiome` over the blend's reach and more: swamp (the made-up game's 3).
        w.level.fill_biome([-16, -16, -16], [31, 47, 31], 3);
        w.publish();
        renderer.keep_tints_of(1, stamp(&w));
        let swamp = renderer.block_tint(&w.scene, &sources, grass, at);
        assert!(
            [0x4C_763C, 0x6A_7039].contains(&swamp),
            "{swamp:06x} is a swamp's grass"
        );
        // While nothing changes, what was read is kept.
        renderer.keep_tints_of(1, stamp(&w));
        assert_eq!(renderer.tints.len(), 1);
    }
}
