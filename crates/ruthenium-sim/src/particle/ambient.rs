//! What the level makes around the player every tick without being told to: vanilla's
//! `ClientLevel.animateTick` (blocks', fluids' and biomes' particles at random places near
//! the player, drips under fluids, the markers of barriers and lights in creative), the
//! client ticks of block entities that make particles, and rain's splashes
//! (`ClientLevel.tickWeatherEffects`).
//!
//! Generators: the places are drawn from the level's generator
//! ([`ParticleEngine::level_random`]), as vanilla's `ClientLevel.random` draws them; what
//! each block does there from a generator made anew every tick
//! (`RandomSource.createThreadLocalInstance`), seeded here from the engine's seeds. Neither
//! is shared with the server, so only the draws' order matters, and that is vanilla's.
//! Where vanilla plays a sound it draws the sound's seed from the level's generator
//! (`playLocalSound`); the sounds are not played here, but their draws are made, so the
//! particles after them land where vanilla's would.
//!
//! Cost: 1334 random blocks a tick, each read once from the level; a block's own work is
//! picked from a table by block id built once from the block classes the exporter
//! lists.

use std::sync::Arc;

use ruthenium_data::v26_3::registries::ParticleType;
use ruthenium_javamath::mth;
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};
use serde_json::Value;

use super::ambient_blocks::{Animate, animate_of};
use super::engine::ParticleEngine;
use super::piece::World;
use crate::blocks::Blocks;
use crate::direction::Direction;
use crate::environment::Environment;
use crate::fluid::{Fluid, FluidState};
use crate::player::Env;
use crate::shape::Aabb;
use crate::weather::Sky;

/// `animateTick`'s rounds: each tries one block within 16 and one within 32 of the
/// player.
const ANIMATE_ROUNDS: usize = 667;

/// What the level's ticks read besides the particles' world.
pub struct Around<'a> {
    /// The blocks and the weather, for rain and leaves' drips.
    pub sky: Sky<'a>,
    /// The level's game time (`getGameTime`).
    pub game_time: i64,
    /// `getSkyDarken`: how much darker than 15 the sky's light counts as now.
    pub sky_darken: i32,
    /// The dimension type's and the biomes' definitions.
    pub environment: &'a Environment,
    /// `getClientLeafTintColor` of the foliage-tinted leaves at a block.
    pub foliage: &'a dyn Fn([i32; 3]) -> i32,
}

impl std::fmt::Debug for Around<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Around")
            .field("game_time", &self.game_time)
            .field("sky_darken", &self.sky_darken)
            .finish_non_exhaustive()
    }
}

/// A biome's ambient particles (`visual/ambient_particles`): each made with its
/// chance at a random block.
pub(crate) type AmbientList = Vec<(Options, f32)>;

/// What the level's ticks keep from one tick to the next.
#[derive(Debug, Default)]
pub struct Ambient {
    /// What each block does, by block registry id, and the blocks it was made from (by
    /// address and size).
    table: Option<(usize, usize, Arc<Vec<Animate>>)>,
    /// The ambient particles of the dimension (`None`: none anywhere) and of each biome
    /// that changes them, for the environment at that address.
    biome_particles: Option<(usize, Arc<BiomeParticles>)>,
    /// `rainSoundTime`.
    pub(crate) rain_sound_time: i32,
    /// The Weather Radius option (3 to 10): the rain's square around the camera.
    pub weather_radius: i32,
    /// Ruthenium's Weather option is off: the rain makes no splashes (its sound stays).
    pub weather_hidden: bool,
    /// Block entities' own state between ticks.
    pub(crate) entities: super::ambient_entities::EntityState,
}

/// The ambient particles of a dimension.
#[derive(Debug, Default)]
pub(crate) struct BiomeParticles {
    /// The dimension type's own list.
    pub(crate) base: AmbientList,
    /// Each biome's list where it changes the dimension's, by network id.
    pub(crate) biomes: Vec<Option<AmbientList>>,
}

impl BiomeParticles {
    /// Read from the environment: the dimension type's entry, then each biome's on it.
    pub(crate) fn of(environment: &Environment) -> BiomeParticles {
        const ID: &str = "minecraft:visual/ambient_particles";
        let base = environment
            .attributes
            .get(ID)
            .map_or_else(Vec::new, |e| list_entry(Vec::new(), e));
        let biomes = environment
            .biomes
            .iter()
            .map(|b| b.attributes.get(ID).map(|e| list_entry(base.clone(), e)))
            .collect();
        BiomeParticles { base, biomes }
    }

    /// Whether no block anywhere has any.
    fn is_empty(&self) -> bool {
        self.base.is_empty()
            && self
                .biomes
                .iter()
                .all(|b| b.as_ref().is_none_or(Vec::is_empty))
    }

    fn at(&self, biome: Option<u16>) -> &AmbientList {
        biome
            .and_then(|b| self.biomes.get(usize::from(b)))
            .and_then(Option::as_ref)
            .unwrap_or(&self.base)
    }
}

/// A list attribute's entry applied to `subject`: a bare list overrides; else
/// `{"modifier": "append" | "override", "argument": [...]}` (`ListModifier`).
fn list_entry(subject: AmbientList, entry: &Value) -> AmbientList {
    let (modifier, argument) = match entry {
        Value::Array(_) => ("override", entry),
        _ => (
            entry
                .get("modifier")
                .and_then(Value::as_str)
                .unwrap_or("override"),
            entry.get("argument").unwrap_or(&Value::Null),
        ),
    };
    let argument: AmbientList = argument
        .as_array()
        .map(|a| a.iter().filter_map(ambient_particle).collect())
        .unwrap_or_default();
    match modifier.strip_prefix("minecraft:").unwrap_or(modifier) {
        // `Append.apply`: nothing to add leaves the subject.
        "append" => {
            if argument.is_empty() {
                subject
            } else {
                let mut joined = subject;
                joined.extend(argument);
                joined
            }
        }
        "override" => argument,
        _ => subject,
    }
}

/// One `AmbientParticle`: a particle without options of its own and a chance.
fn ambient_particle(v: &Value) -> Option<(Options, f32)> {
    let particle = v.get("particle")?;
    let id = particle
        .as_str()
        .or_else(|| particle.get("type").and_then(Value::as_str))?;
    let id = if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    };
    let kind = ParticleType::from_name(&id)?;
    let probability = v.get("probability")?.as_f64()? as f32;
    Some((Options::simple(kind), probability))
}

impl Ambient {
    pub fn new() -> Ambient {
        Ambient {
            weather_radius: 10,
            ..Ambient::default()
        }
    }

    /// The table of what blocks do, made for these blocks if it isn't yet.
    pub(crate) fn table(&mut self, blocks: &Blocks) -> Arc<Vec<Animate>> {
        let key = (std::ptr::from_ref(blocks) as usize, blocks.len());
        if let Some((address, len, table)) = &self.table
            && (*address, *len) == key
        {
            return table.clone();
        }
        let kinds = blocks.kinds();
        let table: Arc<Vec<Animate>> = Arc::new(
            ruthenium_data::v26_3::Block::ALL
                .iter()
                .enumerate()
                .map(|(id, block)| animate_of(kinds.of_block(id as u32), block.name()))
                .collect(),
        );
        self.table = Some((key.0, key.1, table.clone()));
        table
    }

    fn biome_particles(&mut self, environment: &Environment) -> Arc<BiomeParticles> {
        let key = std::ptr::from_ref(environment) as usize;
        if let Some((address, list)) = &self.biome_particles
            && *address == key
        {
            return list.clone();
        }
        let list = Arc::new(BiomeParticles::of(environment));
        self.biome_particles = Some((key, list.clone()));
        list
    }
}

/// The seed a sound would take from the level's generator (`random.nextLong()`).
pub(crate) fn sound_seed(random: &mut LegacyRandom) {
    random.next(32);
    random.next(32);
}

/// `random.nextLong()`: the seed of a sound the level plays.
pub(crate) fn sound_seed_long(random: &mut LegacyRandom) -> i64 {
    let high = i64::from(random.next(32));
    (high << 32).wrapping_add(i64::from(random.next(32)))
}

/// The rain's sound (`playLocalSound` at the block's centre, weather, no delay):
/// `weather.rain.above` at volume 0.1 and pitch 0.5 from above, else `weather.rain` at
/// 0.2 and 1; with the seed the level's generator gave it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RainSound {
    pub above: bool,
    pub position: [f64; 3],
    pub seed: i64,
}

impl RainSound {
    /// The event, volume and pitch.
    pub fn sound(&self) -> (&'static str, f32, f32) {
        if self.above {
            ("minecraft:weather.rain.above", 0.1, 0.5)
        } else {
            ("minecraft:weather.rain", 0.2, 1.0)
        }
    }
}

/// `random.nextBoolean()`.
pub(crate) fn next_boolean(random: &mut LegacyRandom) -> bool {
    random.next(1) != 0
}

/// `Mth.nextInt(random, min, max)`: inclusive.
pub(crate) fn next_int_between(random: &mut LegacyRandom, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        random.next_int(max - min + 1) + min
    }
}

/// `Mth.nextDouble(random, min, max)`.
pub(crate) fn next_double_between(random: &mut LegacyRandom, min: f64, max: f64) -> f64 {
    if min >= max {
        min
    } else {
        random.next_double() * (max - min) + min
    }
}

/// `Direction.getRandom`.
pub(crate) fn random_direction(random: &mut LegacyRandom) -> Direction {
    Direction::ALL[random.next_int(6) as usize]
}

/// A position as doubles.
pub(crate) fn at(pos: [i32; 3]) -> [f64; 3] {
    pos.map(f64::from)
}

/// The collision shape's bounds where it is (`getCollisionShape(level, pos)`, an offset
/// block's moved); `None` for an empty one.
pub(crate) fn collision_bounds(blocks: &Blocks, state: u32, pos: [i32; 3]) -> Option<Aabb> {
    let placed = blocks.collision(state, pos)?;
    let bounds = placed.shape.bounds()?;
    Some(match placed.offset {
        Some(o) => bounds.moved(o),
        None => bounds,
    })
}

/// A particle of a block state (`BlockParticleOption`).
pub(crate) fn of_block(kind: ParticleType, state: u32) -> Options {
    Options {
        kind,
        data: ParticleData::Block(state as i32),
    }
}

/// `DustParticleOptions`.
pub(crate) fn dust(colour: i32, scale: f32) -> Options {
    Options {
        kind: ParticleType::Dust,
        data: ParticleData::Dust { colour, scale },
    }
}

/// `FluidState.getDripParticle`: water's and lava's drops.
fn drip_particle(fluid: FluidState) -> Option<ParticleType> {
    match fluid.fluid {
        Fluid::Water | Fluid::FlowingWater => Some(ParticleType::DrippingWater),
        Fluid::Lava | Fluid::FlowingLava => Some(ParticleType::DrippingLava),
        Fluid::Empty => None,
    }
}

impl ParticleEngine {
    /// `ClientLevel.animateTick` around the player's block: 667 rounds of a block within 16
    /// and one within 32. `marker`: the block (registry id) whose markers show, a barrier
    /// or light block held in creative (`getMarkerParticleTarget`).
    pub fn animate_tick(
        &mut self,
        world: &World<'_>,
        ambient: &mut Ambient,
        around: &Around<'_>,
        centre: [i32; 3],
        marker: Option<u32>,
    ) {
        let Some(env) = &world.env else {
            return;
        };
        if !self.enabled() {
            return;
        }
        let table = ambient.table(env.blocks);
        let biomes = ambient.biome_particles(around.environment);
        let biomes = (!biomes.is_empty()).then_some(&*biomes);
        let mut random = LegacyRandom::new(self.next_particle_seed());
        let tick = AnimateTick {
            world,
            env,
            around,
            table: &table,
            biomes,
            marker,
        };
        for _ in 0..ANIMATE_ROUNDS {
            self.do_animate_tick(&tick, centre, 16, &mut random);
            self.do_animate_tick(&tick, centre, 32, &mut random);
        }
    }

    /// `doAnimateTick`: a block up to `r - 1` away each way (two draws apart, so nearer is
    /// likelier); its block's and fluid's particles, a drip under a fluid one time in
    /// ten, its marker, and its biome's ambient particles where its shape isn't the full
    /// block.
    pub(crate) fn do_animate_tick(
        &mut self,
        t: &AnimateTick<'_, '_>,
        centre: [i32; 3],
        r: i32,
        random: &mut LegacyRandom,
    ) {
        let lr = &mut self.level_random;
        let x = centre[0] + lr.next_int(r) - lr.next_int(r);
        let y = centre[1] + lr.next_int(r) - lr.next_int(r);
        let z = centre[2] + lr.next_int(r) - lr.next_int(r);
        let pos = [x, y, z];
        let env = t.env;
        let state = env.level.block(x, y, z);
        let block = crate::blocks::block_of(state);
        if let Some(animate) = block.and_then(|b| t.table.get(b as usize))
            && *animate != Animate::None
        {
            self.animate_block(t, *animate, state, pos, random);
        }
        let fluid = env.blocks.fluid(state);
        if !fluid.is_empty() {
            self.animate_fluid(t, fluid, pos, random);
            if let Some(drip) = drip_particle(fluid)
                && self.level_random.next_int(10) == 0
            {
                let watertight =
                    env.blocks
                        .face_sturdy(state, Direction::Down, crate::block::Support::Full);
                let below = [x, y - 1, z];
                let below_state = env.level.block(below[0], below[1], below[2]);
                self.try_spawn_drip(t, below, below_state, drip, watertight);
            }
        }
        if t.marker.is_some() && t.marker == block {
            let p = of_block(ParticleType::BlockMarker, state);
            let at = [f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5];
            self.add(t.world, &p, at, [0.0; 3]);
        }
        if let Some(biomes) = t.biomes
            && !env.blocks.collision_full_block(state)
        {
            // `getValue(AMBIENT_PARTICLES, pos)`: the block's middle's quarter cell.
            let cell = [x >> 2, y >> 2, z >> 2];
            for (particle, probability) in biomes.at(env.level.noise_biome_id(cell)) {
                if self.level_random.next_float() <= *probability {
                    let lr = &mut self.level_random;
                    let at = [
                        f64::from(x) + lr.next_double(),
                        f64::from(y) + lr.next_double(),
                        f64::from(z) + lr.next_double(),
                    ];
                    self.add(t.world, particle, at, [0.0; 3]);
                }
            }
        }
    }

    /// `FluidState.animateTick`: `WaterFluid`'s specks in still or falling water, its sound
    /// in flowing water; `LavaFluid`'s sparks and sounds under air.
    fn animate_fluid(
        &mut self,
        t: &AnimateTick<'_, '_>,
        fluid: FluidState,
        pos: [i32; 3],
        random: &mut LegacyRandom,
    ) {
        let p = at(pos);
        if fluid.fluid.is_water() {
            if !fluid.is_source() && !fluid.falling {
                if random.next_int(64) == 0 {
                    random.next_float();
                    random.next_float();
                    sound_seed(&mut self.level_random);
                }
            } else if random.next_int(10) == 0 {
                let at = [
                    p[0] + random.next_double(),
                    p[1] + random.next_double(),
                    p[2] + random.next_double(),
                ];
                self.add(
                    t.world,
                    &Options::simple(ParticleType::Underwater),
                    at,
                    [0.0; 3],
                );
            }
            return;
        }
        let above = t.env.level.block(pos[0], pos[1] + 1, pos[2]);
        if t.env.blocks.is_air(above) && !t.env.blocks.solid_render(above) {
            if random.next_int(100) == 0 {
                let at = [
                    p[0] + random.next_double(),
                    p[1] + 1.0,
                    p[2] + random.next_double(),
                ];
                self.add(t.world, &Options::simple(ParticleType::Lava), at, [0.0; 3]);
                random.next_float();
                random.next_float();
                sound_seed(&mut self.level_random);
            }
            if random.next_int(200) == 0 {
                random.next_float();
                random.next_float();
                sound_seed(&mut self.level_random);
            }
        }
    }

    /// `trySpawnDripParticles`: a drop under a fluid's block (`pos`, the block below
    /// it): from the top of a low block if the fluid's block is watertight below; from
    /// the bottom of a tall one that lets it through, or from under that if the block
    /// below it is low and dry.
    fn try_spawn_drip(
        &mut self,
        t: &AnimateTick<'_, '_>,
        pos: [i32; 3],
        state: u32,
        drip: ParticleType,
        top_solid: bool,
    ) {
        let blocks = t.env.blocks;
        if !blocks.fluid(state).is_empty() {
            return;
        }
        let shape = collision_bounds(blocks, state, pos);
        let top = shape.map_or(f64::NEG_INFINITY, |b| b.max[1]);
        let p = at(pos);
        if top < 1.0 {
            if top_solid {
                let y = f64::from(pos[1] + 1) - 0.05;
                self.spawn_fluid_drip(t, [p[0], p[0] + 1.0], [p[2], p[2] + 1.0], y, drip);
            }
        } else if !t.sky.tags.is(state, "minecraft:impermeable") {
            // A shape that reaches the top is there.
            let Some(shape) = shape else {
                return;
            };
            let bottom = shape.min[1];
            let xs = [p[0] + shape.min[0], p[0] + shape.max[0]];
            let zs = [p[2] + shape.min[2], p[2] + shape.max[2]];
            if bottom > 0.0 {
                self.spawn_fluid_drip(t, xs, zs, p[1] + bottom - 0.05, drip);
            } else {
                let below = [pos[0], pos[1] - 1, pos[2]];
                let below_state = t.env.level.block(below[0], below[1], below[2]);
                let below_top = collision_bounds(blocks, below_state, below)
                    .map_or(f64::NEG_INFINITY, |b| b.max[1]);
                if below_top < 1.0 && blocks.fluid(below_state).is_empty() {
                    self.spawn_fluid_drip(t, xs, zs, p[1] - 0.05, drip);
                }
            }
        }
    }

    /// `spawnFluidParticle`: somewhere between the corners, at a height.
    fn spawn_fluid_drip(
        &mut self,
        t: &AnimateTick<'_, '_>,
        xs: [f64; 2],
        zs: [f64; 2],
        y: f64,
        drip: ParticleType,
    ) {
        let x = mth::lerp_f64(self.level_random.next_double(), xs[0], xs[1]);
        let z = mth::lerp_f64(self.level_random.next_double(), zs[0], zs[1]);
        self.add(t.world, &Options::simple(drip), [x, y, z], [0.0; 3]);
    }
}

/// What one `animateTick` reads.
pub(crate) struct AnimateTick<'a, 'w> {
    pub(crate) world: &'a World<'w>,
    pub(crate) env: &'a Env<'w>,
    pub(crate) around: &'a Around<'a>,
    pub(crate) table: &'a [Animate],
    pub(crate) biomes: Option<&'a BiomeParticles>,
    pub(crate) marker: Option<u32>,
}

impl<'a> std::ops::Deref for AnimateTick<'a, '_> {
    type Target = Around<'a>;

    fn deref(&self) -> &Around<'a> {
        self.around
    }
}

impl ParticleEngine {
    /// `ClientLevel.tickWeatherEffects`, part of the level's tick: with rain falling, as many
    /// tries as the weather's square has columns times 0.225 times the rain level
    /// squared (half with the Particles option at Decreased), each at a random column of
    /// the square: where rain reaches the column's top within ten blocks of the camera's
    /// height, a splash on it, or smoke on lava, magma and lit campfires. At Minimal only
    /// the first such column is found and nothing is made. The generator is seeded by the
    /// game time. With Ruthenium's Weather option off it goes as at Minimal.
    pub fn tick_rain(&mut self, world: &World<'_>, ambient: &mut Ambient, around: &Around<'_>) {
        use ruthenium_protocol::packets::ParticleStatus;
        let Some(env) = &world.env else {
            return;
        };
        let rain = around.sky.weather.rain;
        if rain <= 0.0 || !self.enabled() {
            return;
        }
        let status = self.status();
        let radius = ambient.weather_radius;
        let mut random = LegacyRandom::new(around.game_time.wrapping_mul(312_987_231));
        let camera = world.camera.map(mth::floor);
        let diameter = 2 * radius + 1;
        let area = diameter * diameter;
        let divisor = if status == ParticleStatus::Decreased {
            2
        } else {
            1
        };
        let count = (0.225_f32 * area as f32 * rain * rain) as i32 / divisor;
        let level = around.sky.level;
        let mut found: Option<[i32; 3]> = None;
        for _ in 0..count {
            let x = camera[0] + random.next_int(diameter) - radius;
            let z = camera[2] + random.next_int(diameter) - radius;
            let top = around.sky.motion_blocking_height(x, z);
            if top <= level.min_y()
                || top > camera[1] + 10
                || top < camera[1] - 10
                || !level.has_chunk(x >> 4, z >> 4)
                || level
                    .biome([x, top, z])
                    .precipitation_at([x, top, z], level.biomes.sea_level)
                    != crate::biome::Precipitation::Rain
            {
                continue;
            }
            let pos = [x, top - 1, z];
            found = Some(pos);
            if status == ParticleStatus::Minimal || ambient.weather_hidden {
                break;
            }
            let block_x = random.next_double();
            let block_z = random.next_double();
            let state = level.block(pos[0], pos[1], pos[2]);
            let fluid = env.blocks.fluid(state);
            let block_top = crate::particle::piece::top_at(env, state, pos, block_x, block_z);
            let fluid_top = f64::from(env.fluid_height(pos, fluid));
            let y = block_top.max(fluid_top);
            let name = env.blocks.name(state);
            let lit_campfire = (name == "minecraft:campfire" || name == "minecraft:soul_campfire")
                && crate::block::state::get_bool(state, "lit");
            let kind = if !fluid.fluid.is_lava() && name != "minecraft:magma_block" && !lit_campfire
            {
                ParticleType::Rain
            } else {
                ParticleType::Smoke
            };
            let at = [
                f64::from(pos[0]) + block_x,
                f64::from(pos[1]) + y,
                f64::from(pos[2]) + block_z,
            ];
            self.add(world, &Options::simple(kind), at, [0.0; 3]);
        }
        // The rain's sound, one tick in three or so where rain was found: from above
        // when the column is over the camera and something stands over the camera too
        // (`ClientLevel.java:385-394`). The session plays it.
        if let Some(pos) = found {
            let time = ambient.rain_sound_time;
            ambient.rain_sound_time += 1;
            if random.next_int(3) < time {
                ambient.rain_sound_time = 0;
                let above = pos[1] > camera[1] + 1
                    && around.sky.motion_blocking_height(camera[0], camera[2]) > camera[1];
                self.rain_sound = Some(RainSound {
                    above,
                    position: pos.map(|v| f64::from(v) + 0.5),
                    seed: sound_seed_long(&mut self.level_random),
                });
            }
        }
    }
}

/// The ambient particles of the biomes a level's environment defines, for tests.
#[cfg(test)]
pub(crate) fn biome_particles_of(environment: &Environment) -> BiomeParticles {
    BiomeParticles::of(environment)
}
