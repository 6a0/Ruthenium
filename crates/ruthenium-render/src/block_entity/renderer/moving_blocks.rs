//! Blocks drawn out of their place (`MovingBlockFeatureRenderer`): the ones that fall
//! (`FallingBlockRenderer`, from [`super::entities`]) and the ones pistons move, with the
//! pistons' own heads and bases (`PistonHeadRenderer`).

use std::time::{Duration, Instant};

use ruthenium_assets::model::Layer;
use ruthenium_sim::block::state;
use ruthenium_sim::block_entity::PistonRecord;
use ruthenium_sim::blocks::offset as block_offset;
use ruthenium_sim::environment::CardinalLight;

use super::entities::{falling_quad_shade, shaded_tint, world_block_tint};
use super::*;
use crate::terrain::BiomeTints;
use crate::terrain::mesher::STEPS;
use crate::terrain::smooth::{self, Cell, Face};
use crate::terrain::table::StateInfo;

/// A block to draw somewhere else than its place in the level.
pub(super) struct MovingBlock {
    pub state: u32,
    /// The place it is lit and tinted as at (`MovingBlockRenderState.blockPos`), and the
    /// one its model is picked by.
    pub pos: [i32; 3],
    pub seed_pos: [i32; 3],
    /// Its low corner, from the camera.
    pub at: [f32; 3],
}

/// What the look of a moving block comes from.
#[derive(Clone, Copy)]
pub(crate) struct BlockLook<'a> {
    pub terrain: &'a Terrain,
    pub table: &'a BlockTable,
    pub biomes: &'a BiomeTints,
    pub smooth_lighting: bool,
    pub cardinal: CardinalLight,
    /// The block atlas and its size.
    pub atlas: (TextureId, [f32; 2]),
}

/// How far from the camera a block a piston moves is drawn
/// (`PistonHeadRenderer.getViewDistance`).
const PISTON_REACH: f64 = 68.0;

/// One of a piston's blocks: its state, the place it is lit at, and how far it is from the
/// record's place.
type PistonBlock = (u32, [i32; 3], [f32; 3]);

/// The blocks a piston's record is drawn as, `progress` of the way there
/// (`PistonHeadRenderer.extractRenderState`). The second one is the base a head goes back
/// into.
fn piston_blocks(r: &PistonRecord, progress: f32) -> [Option<PistonBlock>; 2] {
    if r.moved == 0 {
        return [None; 2];
    }
    let (from, offset) = (r.from(), r.offset(progress));
    if state::is(r.moved, "minecraft:piston_head") {
        let head = state::set_bool(r.moved, "short", progress <= 0.5);
        return [Some((head, from, offset)), None];
    }
    if r.source && !r.extending {
        let kind = if state::is(r.moved, "minecraft:sticky_piston") {
            "sticky"
        } else {
            "normal"
        };
        let facing = state::get_dir(r.moved, "facing").unwrap_or(r.direction);
        let head = state::set(state::default_of("minecraft:piston_head"), "type", kind);
        let head = state::set_dir(head, "facing", facing);
        let head = state::set_bool(head, "short", progress >= 0.5);
        let base = state::set_bool(r.moved, "extended", true);
        return [Some((head, from, offset)), Some((base, r.pos, [0.0; 3]))];
    }
    [Some((r.moved, from, offset)), None]
}

/// How long a block that has arrived is drawn at most while its section's mesh is not
/// there yet.
const LANDED_FOR: Duration = Duration::from_millis(250);

/// The blocks pistons have put down whose sections' meshes don't show them yet: without
/// them a block would be gone for the frames between its arrival and its mesh's.
#[derive(Debug, Default)]
pub(crate) struct Landed {
    /// The last frame's records.
    last: Vec<PistonRecord>,
    landed: Vec<(PistonRecord, Instant)>,
}

impl Landed {
    /// Nothing moves, and nothing did.
    pub fn is_idle(&self, moving: &[PistonRecord]) -> bool {
        moving.is_empty() && self.last.is_empty() && self.landed.is_empty()
    }

    /// Takes in a frame's records: those that are gone since the last have landed.
    pub fn update(&mut self, moving: &[PistonRecord], now: Instant) {
        let moves = |pos| moving.iter().any(|m| m.pos == pos);
        self.landed
            .retain(|(r, since)| now.duration_since(*since) < LANDED_FOR && !moves(r.pos));
        for r in self.last.iter().filter(|r| !moves(r.pos)) {
            let r = PistonRecord {
                old: 1.0,
                now: 1.0,
                ..*r
            };
            self.landed.push((r, now));
        }
        self.last.clear();
        self.last.extend_from_slice(moving);
    }

    /// Keeps what `still` says of.
    pub fn retain(&mut self, mut still: impl FnMut(&PistonRecord) -> bool) {
        self.landed.retain(|(r, _)| still(r));
    }

    pub fn iter(&self) -> impl Iterator<Item = &PistonRecord> {
        self.landed.iter().map(|(r, _)| r)
    }

    pub fn clear(&mut self) {
        self.last.clear();
        self.landed.clear();
    }
}

impl BlockEntityRenderer {
    /// Adds the blocks of a piston's record, if they are near enough and in view.
    pub(crate) fn add_piston(
        &mut self,
        r: &PistonRecord,
        partial: f32,
        look: &BlockLook<'_>,
        camera: [f64; 3],
        view: &View,
    ) {
        let away: [f64; 3] = std::array::from_fn(|i| f64::from(r.pos[i]) - camera[i]);
        if away.iter().map(|d| (d + 0.5).powi(2)).sum::<f64>() >= PISTON_REACH * PISTON_REACH {
            return;
        }
        // The block it goes to and the one it comes from.
        let low: [f32; 3] =
            std::array::from_fn(|i| (r.pos[i].min(r.from()[i]) - view.block[i]) as f32);
        let high = std::array::from_fn(|i| (r.pos[i].max(r.from()[i]) + 1 - view.block[i]) as f32);
        if !view.sees(low, high) {
            return;
        }
        for (state, pos, offset) in piston_blocks(r, r.progress(partial)).into_iter().flatten() {
            let block = MovingBlock {
                state,
                pos,
                seed_pos: pos,
                at: std::array::from_fn(|i| away[i] as f32 + offset[i]),
            };
            self.add_moving_block(&block, look);
        }
        self.stats.drawn += 1;
    }

    /// Adds a moving block's quads, lit by the level's light with nothing but air around
    /// it (`MovingBlockRenderState`). False if its model has none.
    pub(super) fn add_moving_block(&mut self, block: &MovingBlock, look: &BlockLook<'_>) -> bool {
        let &MovingBlock {
            state,
            pos,
            seed_pos,
            at,
        } = block;
        let &BlockLook {
            terrain,
            table,
            biomes,
            smooth_lighting,
            cardinal,
            atlas: (atlas_tex, atlas_size),
        } = look;
        let info = table.state(state);
        let seed = ruthenium_sim::blocks::seed(seed_pos[0], seed_pos[1], seed_pos[2]);
        let mut block_parts = Vec::new();
        table.models.parts(state, seed, &mut block_parts);
        if block_parts.is_empty() {
            return false;
        }
        let offset = table
            .offsets
            .get(usize::from(info.offset))
            .filter(|_| info.offset != 0)
            .map_or([0.0; 3], |o| {
                block_offset(pos, o.vertical, o.max_horizontal, o.max_vertical).map(|c| c as f32)
            });
        let origin: [f32; 3] = std::array::from_fn(|i| at[i] + offset[i]);
        let biome = terrain.biome_at(pos);
        let use_ao =
            smooth_lighting && info.light_emission == 0 && block_parts[0].ambient_occlusion;
        let emissive = info.flags & StateInfo::EMISSIVE != 0;
        let collision_full = info.flags & StateInfo::COLLISION_FULL != 0;
        let self_flags = (if info.flags & StateInfo::DARK != 0 {
            Cell::DARK
        } else {
            0
        }) | (if info.flags & StateInfo::PERMEABLE != 0 {
            Cell::PERMEABLE
        } else {
            0
        }) | (if info.flags & StateInfo::SOLID_RENDER != 0 {
            Cell::SOLID
        } else {
            0
        });
        // `MovingBlockRenderState`: returns `this.blockState` at `pos` and
        // `Blocks.AIR` everywhere else, while reading the real world light.
        let cell = |d: [i32; 3]| -> Cell {
            let p = [pos[0] + d[0], pos[1] + d[1], pos[2] + d[2]];
            let is_self = d == [0, 0, 0];
            let (block, sky) = if is_self && emissive {
                (15, 15)
            } else {
                let (b, s) = terrain
                    .probe(p)
                    .map_or((0, 15), |pr| (pr.block_light, pr.sky_light));
                if is_self {
                    (b.max(info.light_emission), s)
                } else {
                    (b, s)
                }
            };
            Cell {
                block,
                sky,
                flags: if is_self { self_flags } else { Cell::PERMEABLE },
            }
        };
        for part in &block_parts {
            for q in part.all() {
                if let Some(i) = q.animated_sprite {
                    self.active_block_animated |= ruthenium_assets::anim_bit(usize::from(i));
                }
                let dir = usize::from(q.direction.min(5));
                let shade = falling_quad_shade(q, cardinal);
                let tint = world_block_tint(table, biomes, biome, info.tints, q.tint_index, pos);
                let q_pos = q.positions();
                let (brightness, lights) = if use_ao {
                    let face = Face::of(&q_pos, dir, collision_full);
                    let lit = smooth::smooth(&face, dir, shade, cell);
                    let ls = lit.light.map(|l| {
                        let [b, s] = smooth::with_emission(l, q.light_emission);
                        u16::from(b) | (u16::from(s) << 8)
                    });
                    (lit.grey.map(|g| f32::from(g) / 255.0), ls)
                } else {
                    let face = Face::of(&q_pos, dir, collision_full);
                    let at = if face.cubic { STEPS[dir] } else { [0; 3] };
                    let c = cell(at);
                    let [b, s] =
                        smooth::with_emission([c.block << 4, c.sky << 4], q.light_emission);
                    let packed = u16::from(b) | (u16::from(s) << 8);
                    ([shade; 4], [packed; 4])
                };
                let bucket = match q.layer {
                    Layer::Solid => LIT_BLOCK_SOLID,
                    Layer::Cutout => LIT_BLOCK_CUTOUT,
                    Layer::Translucent => LIT_BLOCK_TRANSLUCENT,
                };
                self.lit_quads[bucket].push(LitQuad {
                    corners: q_pos.map(|p| [p[0] + origin[0], p[1] + origin[1], p[2] + origin[2]]),
                    uvs: q.uvs().map(|[u, v]| [u / atlas_size[0], v / atlas_size[1]]),
                    colours: brightness.map(|b| shaded_tint(tint, b)),
                    lights,
                    texture: atlas_tex,
                });
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_sim::direction::Direction;

    fn record(moved: u32, extending: bool, source: bool) -> PistonRecord {
        PistonRecord {
            pos: [4, 5, 6],
            moved,
            direction: Direction::East,
            extending,
            source,
            old: 0.0,
            now: 0.5,
        }
    }

    #[test]
    fn a_head_comes_out_short_and_then_long() {
        let head = state::set_dir(
            state::default_of("minecraft:piston_head"),
            "facing",
            Direction::East,
        );
        let r = record(head, true, true);
        assert_eq!(r.progress(0.5), 0.25);
        let [Some((shown, from, offset)), None] = piston_blocks(&r, 0.25) else {
            panic!("a head alone");
        };
        assert!(state::get_bool(shown, "short"));
        assert_eq!((from, offset), ([3, 5, 6], [-0.75, 0.0, 0.0]));
        let [Some((shown, ..)), None] = piston_blocks(&r, 0.75) else {
            panic!("a head alone");
        };
        assert!(!state::get_bool(shown, "short"));
    }

    #[test]
    fn a_piston_going_back_is_its_head_and_its_open_base() {
        let base = state::set_dir(
            state::default_of("minecraft:sticky_piston"),
            "facing",
            Direction::East,
        );
        let [Some(head), Some(shown)] = piston_blocks(&record(base, false, true), 0.25) else {
            panic!("a head and a base");
        };
        assert!(state::is(head.0, "minecraft:piston_head"));
        assert_eq!(state::get(head.0, "type"), Some("sticky"));
        assert_eq!(state::get_dir(head.0, "facing"), Some(Direction::East));
        assert!(!state::get_bool(head.0, "short"));
        assert_eq!((head.1, head.2), ([5, 5, 6], [0.75, 0.0, 0.0]));
        assert!(state::get_bool(shown.0, "extended"));
        assert_eq!((shown.1, shown.2), ([4, 5, 6], [0.0; 3]));
        // Nearly in, the head is short.
        let [Some(head), _] = piston_blocks(&record(base, false, true), 0.5) else {
            panic!("a head and a base");
        };
        assert!(state::get_bool(head.0, "short"));
    }

    #[test]
    fn a_pulled_block_comes_from_further_out() {
        let stone = state::default_of("minecraft:stone");
        assert_eq!(
            piston_blocks(&record(stone, false, false), 0.5),
            [Some((stone, [5, 5, 6], [0.5, 0.0, 0.0])), None]
        );
        assert_eq!(piston_blocks(&record(0, true, false), 0.5), [None; 2]);
    }

    #[test]
    fn a_landed_block_waits_for_its_mesh_but_not_for_ever() {
        let stone = state::default_of("minecraft:stone");
        let r = record(stone, true, false);
        let start = Instant::now();
        let mut landed = Landed::default();
        assert!(landed.is_idle(&[]));
        landed.update(&[r], start);
        assert_eq!(landed.iter().count(), 0);
        landed.update(&[], start);
        let kept: Vec<_> = landed.iter().copied().collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].offset(kept[0].progress(0.0)), [0.0; 3]);
        // Moved again from there: the new record is drawn instead.
        let mut again = Landed::default();
        again.update(&[r], start);
        again.update(&[], start);
        again.update(&[r], start);
        assert_eq!(again.iter().count(), 0);
        landed.update(&[], start + LANDED_FOR);
        assert!(landed.is_idle(&[]));
    }
}
