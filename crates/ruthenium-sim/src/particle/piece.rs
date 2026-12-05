//! One particle: where it is, how it moves, and what it looks like, as vanilla's
//! `Particle` and `SingleQuadParticle` keep them, with the kinds a fight shows
//! (`net/minecraft/client/particle/*`).
//!
//! Vanilla does this arithmetic in a mix of floats and doubles; which is which decides
//! the last bits, so every expression here keeps vanilla's types and order. A float
//! constant met by a double is written `f64::from(0.1_f32)`, as the JVM widens it.
//!
//! Each particle has a random generator of its own (`RandomSource.create()`), so a
//! particle made from a known seed goes the same way here as in vanilla.

use ruthenium_data::v26_3::registries::{ParticleType, SoundEvent};
use ruthenium_javamath::mth;
use ruthenium_javamath::random::LegacyRandom;

use ruthenium_protocol::particle::Particle as Options;

use super::kinds_world::WorldKind;
use super::record::{FULL_BRIGHT, FULL_SKY, Facing, ParticleRecord, Pick, Sprite};
use crate::blocks::Who;
use crate::player::Env;
use crate::shape::{Aabb, Axis};
use crate::world::Level;

#[path = "kinds_special.rs"]
pub(super) mod kinds_special;
use kinds_special::{Seeded, Special};

/// A player near a particle: how high it stands and how fast it rises.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NearPlayer {
    pub y: f64,
    pub y_speed: f64,
}

/// What particles read of the level they are in.
#[derive(Clone, Copy)]
pub struct World<'a> {
    pub level: &'a Level,
    /// The level's blocks, for collisions: without them (no prepared game) particles
    /// fall through everything.
    pub env: Option<Env<'a>>,
    /// Where the camera is: most kinds are only made within 32 blocks of it.
    pub camera: [f64; 3],
    /// The eyes of the local player while it looks through a spyglass in first
    /// person: effect particles near them hide.
    pub scoping_eye: Option<[f64; 3]>,
    /// `getNearestPlayer(x, y, z, 2, false)`: the nearest player within two blocks.
    pub nearest_player: &'a dyn Fn([f64; 3]) -> Option<NearPlayer>,
    /// `Level.getEntity(id).position()`: where an entity is, by its network id (what a
    /// vibration flies to).
    pub entity_position: &'a dyn Fn(i32) -> Option<[f64; 3]>,
}

impl std::fmt::Debug for World<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("World")
            .field("scoping_eye", &self.scoping_eye)
            .finish_non_exhaustive()
    }
}

/// What a particle's tick asks for, taken in the order asked once every particle has
/// ticked (vanilla puts them in the engine's queue at once; nothing between draws from
/// the generators they draw from, so the order is the same).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Spawned {
    /// `level.addParticle`: the Particles option and the distance decide.
    Add {
        particle: Options,
        pos: [f64; 3],
        vel: [f64; 3],
    },
    /// `engine.createParticle`: made whatever the option says.
    #[allow(dead_code)] // Asked for by kinds still to come.
    Create {
        particle: Options,
        pos: [f64; 3],
        vel: [f64; 3],
    },
    /// `engine.add`: a particle made by the tick itself.
    #[allow(dead_code)] // Made by kinds still to come.
    Quad(Box<Particle>),
    /// `engine.add` of a particle the tick makes itself, made once the engine has drawn
    /// its generator's seed.
    Seeded(Seeded),
    /// `level.playLocalSound` among the blocks, at the normal pitch: a drop that
    /// lands.
    Sound {
        event: SoundEvent,
        volume: f32,
        pos: [f64; 3],
    },
}

/// What a kind does in its tick beyond moving, and how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Behaviour {
    /// A piece of a block or an item (`TerrainParticle`, `BreakingItemParticle`).
    Piece,
    /// `CritParticle`: turns yellow, then red.
    Crit,
    /// `SpellParticle`: fades in to the alpha it was given, unless a spyglass is near.
    Spell { original_alpha: f32 },
    /// `AttackSweepParticle` and `HugeExplosionParticle`: stay where they are and
    /// run through their pictures, in full light.
    Still,
    /// `ExplodeParticle`.
    Poof,
    /// `BaseAshSmokeParticle`.
    Smoke,
    /// `PlayerCloudParticle`: sinks to a player below it.
    Cloud,
    /// `SimpleAnimatedParticle` (a totem's glitter): fades out over its second half, in
    /// full light.
    Glitter,
    /// `WaterDropParticle`: counts its lifetime down and ends on what it lands on.
    Drop,
    /// `DustParticleBase`.
    Dust,
    /// The kinds of creatures, effects and special blocks ([`Special`]).
    Special(Special),
    /// The ambient and world kinds ([`super::kinds_world`]).
    World(WorldKind),
}

impl Behaviour {
    /// `getQuadSize`: the kinds that grow to their size over a thirty-second of
    /// their life.
    fn grows(self) -> bool {
        match self {
            Behaviour::Crit | Behaviour::Smoke | Behaviour::Cloud | Behaviour::Dust => true,
            Behaviour::World(kind) => kind.grows(),
            Behaviour::Special(s) => s.grows(),
            _ => false,
        }
    }

    /// `getLightCoords` of the kinds that are lit by nothing.
    fn full_bright(self) -> bool {
        matches!(self, Behaviour::Still | Behaviour::Glitter)
            || matches!(self, Behaviour::Special(s) if s.full_bright())
    }

    /// `getLayer` of the kinds with pictures of their own.
    fn translucent(self) -> bool {
        match self {
            Behaviour::Spell { .. } | Behaviour::Cloud | Behaviour::Glitter => true,
            Behaviour::World(kind) => kind.translucent(),
            Behaviour::Special(s) => s.translucent(),
            _ => false,
        }
    }
}

/// A particle that is drawn (`SingleQuadParticle`).
#[derive(Debug, Clone, PartialEq)]
pub struct Particle {
    pub(crate) old: [f64; 3],
    pub(crate) pos: [f64; 3],
    pub(crate) vel: [f64; 3],
    /// Its box, which is what moves: the position follows from it.
    pub(super) bb: Aabb,
    pub(super) on_ground: bool,
    pub(super) has_physics: bool,
    stopped_by_collision: bool,
    pub(crate) removed: bool,
    bb_width: f32,
    bb_height: f32,
    pub(super) random: LegacyRandom,
    pub(crate) age: i32,
    pub(crate) lifetime: i32,
    pub(super) gravity: f32,
    pub(super) friction: f32,
    pub(super) speed_up_when_y_motion_is_blocked: bool,
    pub(crate) quad_size: f32,
    pub(crate) colour: [f32; 3],
    pub(crate) alpha: f32,
    /// `roll` and `oRoll`: how far it is turned about the line of sight, now and a
    /// tick ago, in radians.
    pub(crate) roll: f32,
    pub(crate) o_roll: f32,
    pub(crate) sprite: Sprite,
    pub(crate) behaviour: Behaviour,
}

/// Floats vanilla's doubles meet.
const F01: f64 = 0.1_f32 as f64;
const F02: f64 = 0.2_f32 as f64;
const F03: f64 = 0.3_f32 as f64;
const F04: f64 = 0.4_f32 as f64;
const F07: f64 = 0.7_f32 as f64;
const F098: f64 = 0.98_f32 as f64;
/// A hundred-thousandth as a float: less vertical movement than this is none.
const STOPPED: f64 = 1.0e-5_f32 as f64;
/// `MAXIMUM_COLLISION_VELOCITY_SQUARED`: faster than 100 blocks a tick goes through.
const MAX_COLLISION_SPEED_SQUARED: f64 = 100.0 * 100.0;

/// A colour's channel, 0 to 1 (`ARGB.redFloat` and its like).
pub(crate) fn channel(colour: i32, shift: u32) -> f32 {
    ((colour >> shift) & 0xFF) as f32 / 255.0
}

impl Particle {
    /// `Particle(level, x, y, z)`: a fifth of a block wide and high, living 4 to 40
    /// ticks.
    pub(super) fn base(seed: i64, pos: [f64; 3], sprite: Sprite, behaviour: Behaviour) -> Particle {
        let mut p = Particle {
            old: pos,
            pos,
            vel: [0.0; 3],
            bb: Aabb {
                min: [0.0; 3],
                max: [0.0; 3],
            },
            on_ground: false,
            has_physics: true,
            stopped_by_collision: false,
            removed: false,
            bb_width: 0.6,
            bb_height: 1.8,
            random: LegacyRandom::new(seed),
            age: 0,
            lifetime: 0,
            gravity: 0.0,
            friction: 0.98,
            speed_up_when_y_motion_is_blocked: false,
            quad_size: 0.0,
            colour: [1.0; 3],
            alpha: 1.0,
            roll: 0.0,
            o_roll: 0.0,
            sprite,
            behaviour,
        };
        p.set_size(0.2, 0.2);
        p.set_pos(pos);
        p.lifetime = (4.0_f32 / (p.random.next_float() * 0.9 + 0.1)) as i32;
        p
    }

    /// `SingleQuadParticle`'s own part of either constructor: its size, a tenth to a
    /// fifth of a block.
    fn draw_quad_size(&mut self) {
        self.quad_size = 0.1 * (self.random.next_float() * 0.5 + 0.5) * 2.0;
    }

    /// A particle left where it is made.
    pub(super) fn placed(
        seed: i64,
        pos: [f64; 3],
        sprite: Sprite,
        behaviour: Behaviour,
    ) -> Particle {
        let mut p = Particle::base(seed, pos, sprite, behaviour);
        p.draw_quad_size();
        p
    }

    /// `Particle(level, x, y, z, xa, ya, za)`: thrown the way it is asked plus up to
    /// 0.4 any way, at a speed of 0.06 to 0.18 a tick, and a tenth of a block a tick
    /// upwards on top.
    pub(super) fn thrown(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
        behaviour: Behaviour,
    ) -> Particle {
        let mut p = Particle::base(seed, pos, sprite, behaviour);
        let r = &mut p.random;
        let xd = vel[0] + f64::from((r.next_float() * 2.0 - 1.0) * 0.4);
        let yd = vel[1] + f64::from((r.next_float() * 2.0 - 1.0) * 0.4);
        let zd = vel[2] + f64::from((r.next_float() * 2.0 - 1.0) * 0.4);
        let (a, b) = (r.next_float(), r.next_float());
        let speed = f64::from((a + b + 1.0) * 0.15);
        let dd = (xd * xd + yd * yd + zd * zd).sqrt();
        p.vel = [
            xd / dd * speed * F04,
            yd / dd * speed * F04 + F01,
            zd / dd * speed * F04,
        ];
        p.draw_quad_size();
        p
    }

    /// `setSize`: the box takes the new width around its middle and the new height
    /// from its bottom.
    pub(super) fn set_size(&mut self, w: f32, h: f32) {
        if w != self.bb_width || h != self.bb_height {
            self.bb_width = w;
            self.bb_height = h;
            let b = self.bb;
            let min_x = (b.min[0] + b.max[0] - f64::from(w)) / 2.0;
            let min_z = (b.min[2] + b.max[2] - f64::from(w)) / 2.0;
            self.bb = Aabb {
                min: [min_x, b.min[1], min_z],
                max: [
                    min_x + f64::from(self.bb_width),
                    b.min[1] + f64::from(self.bb_height),
                    min_z + f64::from(self.bb_width),
                ],
            };
        }
    }

    /// `setPos`: the box is put around the position, on it.
    fn set_pos(&mut self, pos: [f64; 3]) {
        self.pos = pos;
        let w = f64::from(self.bb_width / 2.0);
        let h = f64::from(self.bb_height);
        self.bb = Aabb {
            min: [pos[0] - w, pos[1], pos[2] - w],
            max: [pos[0] + w, pos[1] + h, pos[2] + w],
        };
    }

    /// `setPower`: the speed scaled, less the tenth it rises by.
    pub(crate) fn set_power(&mut self, power: f32) {
        let power = f64::from(power);
        self.vel[0] *= power;
        self.vel[1] = (self.vel[1] - F01) * power + F01;
        self.vel[2] *= power;
    }

    /// `scale`: its picture and its box.
    pub(crate) fn scale(&mut self, scale: f32) {
        self.quad_size *= scale;
        self.set_size(0.2 * scale, 0.2 * scale);
    }

    /// `setAlpha`; an effect particle fades in to what it is set to.
    pub(crate) fn set_alpha(&mut self, alpha: f32) {
        self.alpha = alpha;
        if let Behaviour::Spell { original_alpha } = &mut self.behaviour {
            *original_alpha = alpha;
        }
    }

    /// `setSpriteFromAge`: the picture its age has reached, unless it is gone.
    pub(super) fn age_sprite(&mut self) {
        if !self.removed
            && let Sprite::Sheet { pick, .. } = &mut self.sprite
        {
            *pick = Pick::Aged {
                age: self.age,
                lifetime: self.lifetime,
            };
        }
    }

    /// `move`: by as much of the movement as the level's blocks let through. Once
    /// its fall or rise has been stopped it never moves again.
    pub(super) fn move_by(&mut self, env: Option<&Env<'_>>, movement: [f64; 3]) {
        if let Behaviour::World(kind) = self.behaviour
            && self.world_move(kind, movement)
        {
            return;
        }
        if self.stopped_by_collision {
            return;
        }
        let original = movement;
        let mut d = movement;
        if self.has_physics
            && d != [0.0; 3]
            && d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < MAX_COLLISION_SPEED_SQUARED
            && let Some(env) = env
        {
            // `CollisionContext.positionContext(y)`: something at this height that
            // neither sneaks nor stands on fluids.
            let who = Who {
                bottom: self.pos[1],
                descending: false,
                fall_distance: 0.0,
                walks_on_powder_snow: false,
                stands_on_lava: false,
                xz: [self.pos[0], self.pos[2]],
            };
            let shapes = env.collisions(&self.bb.expand_towards(d), Some(who));
            d = crate::player::collide_with_shapes(d, &self.bb, &shapes);
        }
        if d != [0.0; 3] {
            self.bb = self.bb.moved(d);
            self.pos = [
                (self.bb.min[0] + self.bb.max[0]) / 2.0,
                self.bb.min[1],
                (self.bb.min[2] + self.bb.max[2]) / 2.0,
            ];
        }
        if original[1].abs() >= STOPPED && d[1].abs() < STOPPED {
            self.stopped_by_collision = true;
        }
        self.on_ground = original[1] != d[1] && original[1] < 0.0;
        if original[0] != d[0] {
            self.vel[0] = 0.0;
        }
        if original[2] != d[2] {
            self.vel[2] = 0.0;
        }
    }

    /// `Particle.tick`: older by one, gone past its lifetime; else gravity, the move,
    /// friction, and more friction on the ground.
    pub(super) fn base_tick(&mut self, env: Option<&Env<'_>>) {
        self.old = self.pos;
        let age = self.age;
        self.age += 1;
        if age >= self.lifetime {
            self.removed = true;
            return;
        }
        self.vel[1] -= 0.04 * f64::from(self.gravity);
        self.move_by(env, self.vel);
        if self.speed_up_when_y_motion_is_blocked && self.pos[1] == self.old[1] {
            self.vel[0] *= 1.1;
            self.vel[2] *= 1.1;
        }
        let friction = f64::from(self.friction);
        self.vel[0] *= friction;
        self.vel[1] *= friction;
        self.vel[2] *= friction;
        if self.on_ground {
            self.vel[0] *= F07;
            self.vel[2] *= F07;
        }
    }

    /// `isCloseToScopingPlayer`: within three blocks of eyes behind a spyglass.
    fn close_to_scoping(&self, eye: Option<[f64; 3]>) -> bool {
        eye.is_some_and(|e| {
            let d = [e[0] - self.pos[0], e[1] - self.pos[1], e[2] - self.pos[2]];
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= 9.0
        })
    }

    /// One tick of the particle, as its kind ticks; what it makes goes to `spawn`.
    pub(crate) fn tick(&mut self, world: &World<'_>, spawn: &mut Vec<Spawned>) {
        let env = world.env.as_ref();
        match self.behaviour {
            Behaviour::Piece => self.base_tick(env),
            Behaviour::Crit => self.tick_crit(env),
            Behaviour::Spell { original_alpha } => {
                self.base_tick(env);
                self.age_sprite();
                self.alpha = if self.close_to_scoping(world.scoping_eye) {
                    0.0
                } else {
                    // `Mth.lerp(0.05F, alpha, originalAlpha)`.
                    self.alpha + 0.05 * (original_alpha - self.alpha)
                };
            }
            Behaviour::Still => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                } else {
                    self.age_sprite();
                }
            }
            Behaviour::Poof | Behaviour::Smoke | Behaviour::Dust => {
                self.base_tick(env);
                self.age_sprite();
            }
            Behaviour::Cloud => {
                self.base_tick(env);
                if !self.removed {
                    self.age_sprite();
                    if let Some(player) = (world.nearest_player)(self.pos)
                        && self.pos[1] > player.y
                    {
                        let y = self.pos[1] + (player.y - self.pos[1]) * 0.2;
                        self.vel[1] += (player.y_speed - self.vel[1]) * 0.2;
                        self.set_pos([self.pos[0], y, self.pos[2]]);
                    }
                }
            }
            Behaviour::Glitter => {
                self.base_tick(env);
                self.age_sprite();
                let half = self.lifetime / 2;
                if self.age > half {
                    self.alpha = 1.0 - (self.age as f32 - half as f32) / self.lifetime as f32;
                }
            }
            Behaviour::Drop => self.tick_drop(env),
            Behaviour::Special(s) => self.tick_special(s, world, spawn),
            Behaviour::World(kind) => self.tick_world(kind, world, spawn),
        }
    }

    fn tick_crit(&mut self, env: Option<&Env<'_>>) {
        self.base_tick(env);
        self.colour[1] *= 0.96;
        self.colour[2] *= 0.9;
    }

    /// `WaterDropParticle.tick`: its lifetime counts down; on the ground half of them
    /// end each tick; and it ends inside a block's shape or a fluid.
    fn tick_drop(&mut self, env: Option<&Env<'_>>) {
        self.old = self.pos;
        let left = self.lifetime;
        self.lifetime -= 1;
        if left <= 0 {
            self.removed = true;
            return;
        }
        self.vel[1] -= f64::from(self.gravity);
        self.move_by(env, self.vel);
        self.vel[0] *= F098;
        self.vel[1] *= F098;
        self.vel[2] *= F098;
        if self.on_ground {
            if self.random.next_float() < 0.5 {
                self.removed = true;
            }
            self.vel[0] *= F07;
            self.vel[2] *= F07;
        }
        let Some(env) = env else {
            return;
        };
        let block = self.pos.map(mth::floor);
        let (x, z) = (
            self.pos[0] - f64::from(block[0]),
            self.pos[2] - f64::from(block[2]),
        );
        let state = env.state(block);
        let fluid = f64::from(env.fluid_height(block, env.blocks.fluid(state)));
        let offset = top_at(env, state, block, x, z).max(fluid);
        if offset > 0.0 && self.pos[1] < f64::from(block[1]) + offset {
            self.removed = true;
        }
    }

    /// `Particle.getLightCoords`: the level's light in the block it is in (block light no
    /// less than what that block gives off itself), the open sky's where no chunk is.
    pub(crate) fn level_light(&self, world: &World<'_>) -> u32 {
        let level = world.level;
        let [x, y, z] = self.pos.map(mth::floor);
        if !level.has_chunk(x >> 4, z >> 4) {
            return FULL_SKY;
        }
        let emitted = world.env.as_ref().map_or(0, |env| {
            env.blocks.state(level.block(x, y, z)).light_emission
        });
        let block = level.block_light(x, y, z).max(emitted);
        u32::from(block) << 4 | u32::from(level.sky_light(x, y, z)) << 20
    }

    /// The kind's `getLightCoords(partial)`, from the level's light where it is
    /// (`level`, [`Self::level_light`]).
    fn light_at(&self, level: u32, partial: f32) -> u32 {
        match self.behaviour {
            _ if self.behaviour.full_bright() => FULL_BRIGHT,
            Behaviour::World(kind) => self.world_light_at(kind, level, partial),
            Behaviour::Special(s) => self.special_light_at(s, level, partial),
            _ => level,
        }
    }

    /// The kind's `getQuadSize(partial)`, but for the growth of the kinds that grow
    /// into their size ([`Behaviour::grows`], which the renderer works out itself).
    pub(super) fn size_at(&self, partial: f32) -> f32 {
        match self.behaviour {
            Behaviour::Special(s) => self.special_size_at(s, partial),
            Behaviour::World(kind) => self.world_size_at(kind, partial),
            _ => self.quad_size,
        }
    }

    /// Red, green, blue and alpha as the kind's `extract` leaves them `partial` of the
    /// way into the tick.
    fn colour_at(&self, partial: f32) -> [f32; 4] {
        match self.behaviour {
            Behaviour::Special(s) => self.special_colour_at(s, partial),
            Behaviour::World(kind) => self.world_colour_at(kind, partial),
            _ => [self.colour[0], self.colour[1], self.colour[2], self.alpha],
        }
    }

    /// How the kind's square faces (`getFacingCameraMode` and the roll).
    fn facing(&self) -> Facing {
        match self.behaviour {
            Behaviour::Special(s) => self.special_facing(s),
            _ => Facing::Camera {
                roll: [self.o_roll, self.roll],
            },
        }
    }

    /// What is drawn of it until the next tick: one square, or for the kinds with an
    /// `extract` of their own as many as that draws (none, or two sides).
    pub(crate) fn records(&self, world: &World<'_>, out: &mut Vec<ParticleRecord>) {
        match self.behaviour {
            Behaviour::Special(s) => self.special_records(s, world, out),
            _ => out.push(self.record(world)),
        }
    }

    /// The square `SingleQuadParticle.extract` draws of it.
    pub(crate) fn record(&self, world: &World<'_>) -> ParticleRecord {
        let level = self.level_light(world);
        ParticleRecord {
            old: self.old,
            position: self.pos,
            size: self.size_at(0.0),
            size_end: self.size_at(1.0),
            grow: self.behaviour.grows().then_some((self.age, self.lifetime)),
            colour: self.colour_at(0.0),
            colour_end: self.colour_at(1.0),
            light: self.light_at(level, 0.0),
            light_end: self.light_at(level, 1.0),
            facing: self.facing(),
            sprite: self.sprite,
            translucent: self.behaviour.translucent(),
        }
    }
}

/// `VoxelShape.max(Axis.Y, x, z)` of a block's collision shape: how high it reaches in
/// the column of the block that `x` and `z` (from the block's corner) are in.
pub(crate) fn top_at(env: &Env<'_>, state: u32, block: [i32; 3], x: f64, z: f64) -> f64 {
    let Some(placed) = env.blocks.collision(state, block) else {
        return f64::NEG_INFINITY;
    };
    let xi = placed.find_index_local(Axis::X, x);
    let zi = placed.find_index_local(Axis::Z, z);
    (0..placed.shape.size(Axis::Y))
        .rev()
        .find(|&y| placed.shape.is_full_at(xi, y as isize, zi))
        .map_or(f64::NEG_INFINITY, |y| placed.local(Axis::Y, y + 1))
}

/// The kinds, each as its provider makes it.
impl Particle {
    /// `CritParticle`: grey, falling at half gravity, already a tick old.
    pub(crate) fn crit(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Crit);
        p.friction = 0.7;
        p.gravity = 0.5;
        for v in &mut p.vel {
            *v *= F01;
        }
        for i in 0..3 {
            p.vel[i] += vel[i] * 0.4;
        }
        let col = p.random.next_float() * 0.3 + 0.6;
        p.colour = [col; 3];
        p.quad_size *= 0.75;
        p.lifetime = ((6.0 / (f64::from(p.random.next_float()) * 0.8 + 0.6)) as i32).max(1);
        p.has_physics = false;
        p.tick_crit(None);
        p
    }

    /// `CritParticle.MagicProvider`: a crit turned blue-green.
    pub(crate) fn enchanted_hit(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
    ) -> Particle {
        let mut p = Particle::crit(seed, pos, vel, sprite);
        p.colour[0] *= 0.3;
        p.colour[1] *= 0.8;
        p
    }

    /// `CritParticle.DamageIndicatorProvider`: a crit thrown up, living a second.
    pub(crate) fn damage_indicator(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
    ) -> Particle {
        let mut p = Particle::crit(seed, pos, [vel[0], vel[1] + 1.0, vel[2]], sprite);
        p.lifetime = 20;
        p
    }

    /// `SpellParticle`: drifts off sideways by `jitter` (drawn from the generator all
    /// spell particles share) and rises.
    pub(crate) fn spell(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        jitter: [f64; 2],
        set: ParticleType,
        scoping_eye: Option<[f64; 3]>,
    ) -> Particle {
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let behaviour = Behaviour::Spell {
            original_alpha: 1.0,
        };
        let thrown = [jitter[0], vel[1], jitter[1]];
        let mut p = Particle::thrown(seed, pos, thrown, sprite, behaviour);
        p.friction = 0.96;
        p.gravity = -0.1;
        p.speed_up_when_y_motion_is_blocked = true;
        p.vel[1] *= F02;
        if vel[0] == 0.0 && vel[2] == 0.0 {
            p.vel[0] *= F01;
            p.vel[2] *= F01;
        }
        p.quad_size *= 0.75;
        p.lifetime = (8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p.has_physics = false;
        p.age_sprite();
        if p.close_to_scoping(scoping_eye) {
            p.set_alpha(0.0);
        }
        p
    }

    /// `AttackSweepParticle`: four ticks through its pictures, `size` making it smaller.
    pub(crate) fn sweep(seed: i64, pos: [f64; 3], size: f64, set: ParticleType) -> Particle {
        let mut p = Particle::flash(seed, pos, set);
        p.lifetime = 4;
        let col = p.random.next_float() * 0.6 + 0.4;
        p.colour = [col; 3];
        p.quad_size = 1.0 - size as f32 * 0.5;
        p.age_sprite();
        p
    }

    /// `HugeExplosionParticle`: six to nine ticks through its pictures, two blocks
    /// across at most.
    pub(crate) fn explosion(seed: i64, pos: [f64; 3], size: f64, set: ParticleType) -> Particle {
        let mut p = Particle::flash(seed, pos, set);
        p.lifetime = 6 + p.random.next_int(4);
        let col = p.random.next_float() * 0.6 + 0.4;
        p.colour = [col; 3];
        p.quad_size = 2.0 * (1.0 - size as f32 * 0.5);
        p.age_sprite();
        p
    }

    fn flash(seed: i64, pos: [f64; 3], set: ParticleType) -> Particle {
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Still)
    }

    /// `ExplodeParticle` (poof): white to light grey, rising slowly.
    pub(crate) fn poof(seed: i64, pos: [f64; 3], vel: [f64; 3], set: ParticleType) -> Particle {
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::Poof);
        p.gravity = -0.1;
        p.friction = 0.9;
        for (i, v) in vel.iter().enumerate() {
            p.vel[i] = v + f64::from((p.random.next_float() * 2.0 - 1.0) * 0.05);
        }
        let col = p.random.next_float() * 0.3 + 0.7;
        p.colour = [col; 3];
        let (a, b) = (p.random.next_float(), p.random.next_float());
        p.quad_size = 0.1 * (a * b * 6.0 + 1.0);
        p.lifetime = (16.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32 + 2;
        p.age_sprite();
        p
    }

    /// `SmokeParticle` (scale 1) and `LargeSmokeParticle` (2.5): black to dark grey,
    /// rising, stopped by blocks.
    pub(crate) fn smoke(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        scale: f32,
        set: ParticleType,
    ) -> Particle {
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Smoke);
        p.friction = 0.96;
        p.gravity = -0.1;
        p.speed_up_when_y_motion_is_blocked = true;
        for v in &mut p.vel {
            *v *= F01;
        }
        for i in 0..3 {
            p.vel[i] += vel[i];
        }
        let col = p.random.next_float() * 0.3;
        p.colour = [col; 3];
        p.quad_size *= 0.75 * scale;
        let life = 8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2) * f64::from(scale);
        p.lifetime = (life as i32).max(1);
        p.age_sprite();
        p
    }

    /// `PlayerCloudParticle`: white, drifting, through blocks.
    pub(crate) fn cloud(seed: i64, pos: [f64; 3], vel: [f64; 3], set: ParticleType) -> Particle {
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Cloud);
        p.friction = 0.96;
        for v in &mut p.vel {
            *v *= F01;
        }
        for i in 0..3 {
            p.vel[i] += vel[i];
        }
        let col = 1.0 - p.random.next_float() * 0.3;
        p.colour = [col; 3];
        p.quad_size *= 1.875;
        let base = (8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.3)) as i32;
        p.lifetime = (base as f32 * 2.5).max(1.0) as i32;
        p.has_physics = false;
        p.age_sprite();
        p
    }

    /// `TotemParticle`: green or (one in four) yellow glitter that falls fast.
    pub(crate) fn totem(seed: i64, pos: [f64; 3], vel: [f64; 3], set: ParticleType) -> Particle {
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::Glitter);
        p.friction = 0.6;
        p.gravity = 1.25;
        p.vel = vel;
        p.quad_size *= 0.75;
        p.lifetime = 60 + p.random.next_int(12);
        p.age_sprite();
        let r = &mut p.random;
        p.colour = if r.next_int(4) == 0 {
            let (a, b, c) = (r.next_float(), r.next_float(), r.next_float());
            [0.6 + a * 0.2, 0.6 + b * 0.3, c * 0.2]
        } else {
            let (a, b, c) = (r.next_float(), r.next_float(), r.next_float());
            [0.1 + a * 0.2, 0.4 + b * 0.3, c * 0.2]
        };
        p
    }

    /// `SplashParticle`: a drop thrown up, a hundredth of a block wide; one given a
    /// speed across and none up keeps that speed.
    pub(crate) fn splash(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Drop);
        p.vel[0] *= F03;
        p.vel[1] = f64::from(p.random.next_float() * 0.2 + 0.1);
        p.vel[2] *= F03;
        p.set_size(0.01, 0.01);
        p.lifetime = (8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p.gravity = 0.04;
        if vel[1] == 0.0 && (vel[0] != 0.0 || vel[2] != 0.0) {
            p.vel = [vel[0], 0.1, vel[2]];
        }
        p
    }

    /// `DustParticle`: the colour asked for, a little darker each its own way; `scale`
    /// (0.01 to 4) makes it larger and longer-lived.
    pub(crate) fn dust(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        colour: i32,
        scale: f32,
        set: ParticleType,
    ) -> Particle {
        let scale = scale.clamp(0.01, 4.0);
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let mut p = Particle::thrown(seed, pos, vel, sprite, Behaviour::Dust);
        p.friction = 0.96;
        p.speed_up_when_y_motion_is_blocked = true;
        for v in &mut p.vel {
            *v *= F01;
        }
        p.quad_size *= 0.75 * scale;
        let base = (8.0 / (p.random.next_double() * 0.8 + 0.2)) as i32;
        p.lifetime = (base as f32 * scale).max(1.0) as i32;
        p.age_sprite();
        let base_factor = p.random.next_float() * 0.4 + 0.6;
        for (i, shift) in [16, 8, 0].into_iter().enumerate() {
            p.colour[i] =
                (p.random.next_float() * 0.2 + 0.8) * channel(colour, shift) * base_factor;
        }
        p
    }

    /// `TerrainParticle`: a piece of a block's picture, at 0.6 of its brightness, that
    /// falls.
    pub(crate) fn terrain(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        state: u32,
        tint_at: [i32; 3],
    ) -> Particle {
        let sprite = Sprite::Block {
            state,
            tint_at,
            piece: [0.0; 2],
        };
        let mut p = Particle::thrown(seed, pos, vel, sprite, Behaviour::Piece);
        p.gravity = 1.0;
        p.colour = [0.6; 3];
        p.quad_size /= 2.0;
        let piece = [p.random.next_float() * 3.0, p.random.next_float() * 3.0];
        p.sprite = Sprite::Block {
            state,
            tint_at,
            piece,
        };
        p
    }

    /// `BreakingItemParticle`: a piece of an item's picture that falls; `vel` for the
    /// kind that is thrown (`item`), none for the kinds that only fall.
    pub(crate) fn item(seed: i64, pos: [f64; 3], vel: Option<[f64; 3]>, item: i32) -> Particle {
        let sprite = Sprite::Item {
            item,
            piece: [0.0; 2],
        };
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Piece);
        p.gravity = 1.0;
        p.quad_size /= 2.0;
        let piece = [p.random.next_float() * 3.0, p.random.next_float() * 3.0];
        p.sprite = Sprite::Item { item, piece };
        if let Some(vel) = vel {
            for v in &mut p.vel {
                *v *= F01;
            }
            for i in 0..3 {
                p.vel[i] += vel[i];
            }
        }
        p
    }
}
