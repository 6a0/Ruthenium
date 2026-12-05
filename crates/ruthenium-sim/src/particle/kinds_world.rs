//! The particles of the world's own life (`net/minecraft/client/particle/*`): flames and
//! lava, the drops that hang under blocks, fall and land, the dust under falling blocks,
//! ash and spores, the specks of villagers and composters, notes and hearts, portals and
//! enchanting letters, end rods, souls, falling leaves, fireflies and campfire smoke. Their
//! providers (`ParticleResources.registerProviders`) and their classes, kept as
//! [`WorldKind`]s of a [`Particle`].
//!
//! As in [`super::piece`], every expression keeps vanilla's float and double types and
//! order, and each particle draws from its own generator in vanilla's order.

use ruthenium_data::v26_3::blocks::BlockState;
use ruthenium_data::v26_3::registries::{Block, ParticleType, SoundEvent};
use ruthenium_javamath::mth;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::engine::ParticleEngine;
use super::piece::{Behaviour, Particle, Spawned, World, channel};
use super::record::{FULL_BRIGHT, Pick, Sprite};
use crate::fluid::Fluid;
use crate::player::Env;

/// What a kind of the world keeps beyond what every particle has, and how it ticks and
/// is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum WorldKind {
    /// `FlameParticle`: rises through blocks, shrinks and lights up as it burns out.
    Flame,
    /// `LavaParticle`: a spark thrown up that smokes as it falls, in full block light.
    Lava,
    /// `DripParticle`: a drop hanging, falling or landed.
    Drip(Drip),
    /// `FallingDustParticle`: turns as it sinks, until it lies on something.
    FallingDust { rot_speed: f32 },
    /// `SuspendedParticle`: floats; `limited` for a spore blossom's, of which only so
    /// many are kept.
    Suspended { limited: bool },
    /// `SuspendedTownParticle`: a speck that drifts slowly, through blocks.
    Town,
    /// `NoteParticle` and `HeartParticle`: rise and grow into their size.
    Swelling,
    /// `PortalParticle`: flies a curve back to where it was made, from `start`.
    Portal { start: [f64; 3] },
    /// `ReversePortalParticle`: flies off faster and faster, shrinking.
    ReversePortal,
    /// `FlyTowardsPositionParticle`: from where it was made plus its speed to where it
    /// was made, dropping into it at the end; a vault's fades in and glows.
    FlyTowards { start: [f64; 3], vault: bool },
    /// `FlyStraightTowardsParticle` (ominous spawning): straight to `start`, blue
    /// turning white, glowing.
    FlyStraight { start: [f64; 3] },
    /// `EndRodParticle`: drifts, fading out and turning cream over its second half, in
    /// full light.
    EndRod,
    /// `EmissiveRisingParticle`: a soul that rises; a sculk soul glows.
    Rising { glowing: bool },
    /// `FallingLeavesParticle`: sways and turns as it falls.
    Leaves(Leaves),
    /// `FireflyParticle`: wanders, glowing in and out.
    Firefly,
    /// `CampfireSmokeParticle`: rises slowly, wavering, and fades for its last three
    /// seconds.
    CampfireSmoke,
}

/// A drop's stage, and the fluid that takes it in (`DripParticle`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Drip {
    stage: DripStage,
    /// `type`: a drop inside a source of this fluid, below its surface, is gone.
    fluid: Fluid,
    /// `isGlowing`: drawn in full block light.
    glowing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DripStage {
    /// `DripHangParticle`: hangs, then falls as `next`; a lava drop
    /// (`CoolingDripHangParticle`) glows from yellow to red meanwhile.
    Hang { next: ParticleType, cooling: bool },
    /// `FallingParticle`: falls until it meets the ground.
    Fall,
    /// `FallAndLandParticle`: falls, and lands as `next`, with a drip's `sound` for
    /// the kinds that make one.
    FallAndLand {
        next: ParticleType,
        sound: Option<SoundEvent>,
    },
    /// `DripLandParticle`: lies where it landed.
    Land,
}

/// What a falling leaf keeps (`FallingParticle`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Leaves {
    /// How fast it turns, in radians a second, and how much faster each tick.
    rot_speed: f32,
    spin_acceleration: f32,
    /// `windBig`: how strongly it is blown sideways.
    wind_big: f32,
    /// Swirls about, or (`flow_away`) drifts off one way ever faster.
    swirl: bool,
    flow_away: bool,
    xa_flow_scale: f64,
    za_flow_scale: f64,
    swirl_period: f64,
}

/// Floats vanilla's doubles meet.
const F001: f64 = 0.01_f32 as f64;
const F002: f64 = 0.02_f32 as f64;
const F0025: f64 = 0.0025_f32 as f64;
const F0003: f64 = 0.003_f32 as f64;
const F014: f64 = 0.14_f32 as f64;
const F08: f64 = 0.8_f32 as f64;
const F098: f64 = 0.98_f32 as f64;

/// `ARGB` of a vault's and an ominous spawner's particles: `FlyStraightTowardsParticle`
/// goes from blue to white.
const OMINOUS_FROM: i32 = 0xFF45_AEFE_u32 as i32;
const OMINOUS_TO: i32 = -1;
/// `EndRodParticle`'s fade colour: cream.
const END_ROD_FADE: i32 = 0xF2_DEC9;
/// `WhiteAshParticle`'s colour.
const WHITE_ASH: i32 = 0xBA_B1C2;

/// `LightCoordsUtil.withBlock`: the sky light kept, the block light set.
fn with_block(coords: u32, block: u32) -> u32 {
    coords & 0xFF_0000 | block << 4
}

/// `Mth.clamp(value, 0, 1)` of a float (a NaN stays one).
fn clamp01(v: f32) -> f32 {
    if v < 0.0 { 0.0 } else { v.min(1.0) }
}

/// `LightCoordsUtil.addSmoothBlockEmission`: block light raised by a share of a full
/// level's, in sixteenths, to fifteen levels at most.
fn add_smooth_block_emission(coords: u32, emission: f32) -> u32 {
    let emission = clamp01(emission);
    let emitted = (clamp01(emission) * 240.0) as i32;
    let block = ((coords & 0xFF) as i32 + emitted).min(240);
    (block as u32 & 0xFF) | (coords >> 16 & 0xFF) << 16
}

/// `FireflyParticle.getFadeAmount`: up from nothing over the first `fade_out` of its life
/// (so vanilla names them), then whole, then down to nothing over the last `fade_in`.
fn fade_amount(progress: f32, fade_in: f32, fade_out: f32) -> f32 {
    if progress >= 1.0 - fade_in {
        (1.0 - progress) / fade_in
    } else if progress <= fade_out {
        progress / fade_out
    } else {
        1.0
    }
}

/// `Mth.lerpInt`.
fn lerp_int(alpha: f32, p0: i32, p1: i32) -> i32 {
    p0 + mth::floor_f32(alpha * (p1 - p0) as f32)
}

/// `RandomSource.nextBoolean`.
fn next_boolean(r: &mut ruthenium_javamath::random::LegacyRandom) -> bool {
    r.next(1) != 0
}

impl WorldKind {
    /// `getQuadSize` of the kinds that grow into their size over a thirty-second of
    /// their life.
    pub(super) fn grows(self) -> bool {
        matches!(self, WorldKind::FallingDust { .. } | WorldKind::Swelling)
    }

    /// `getLayer`: the kinds blended over what is behind them.
    pub(super) fn translucent(self) -> bool {
        match self {
            WorldKind::FlyTowards { vault, .. } => vault,
            WorldKind::EndRod
            | WorldKind::Rising { .. }
            | WorldKind::Firefly
            | WorldKind::CampfireSmoke => true,
            _ => false,
        }
    }
}

impl Particle {
    /// The kinds whose `move` goes through blocks (`setBoundingBox` moved, the place
    /// from it), or (ominous spawning) doesn't move at all: `true` once moved.
    pub(super) fn world_move(&mut self, kind: WorldKind, movement: [f64; 3]) -> bool {
        match kind {
            WorldKind::Flame
            | WorldKind::Town
            | WorldKind::Portal { .. }
            | WorldKind::ReversePortal
            | WorldKind::FlyTowards { .. }
            | WorldKind::EndRod => {
                self.bb = self.bb.moved(movement);
                self.pos = [
                    (self.bb.min[0] + self.bb.max[0]) / 2.0,
                    self.bb.min[1],
                    (self.bb.min[2] + self.bb.max[2]) / 2.0,
                ];
                true
            }
            WorldKind::FlyStraight { .. } => true,
            _ => false,
        }
    }

    /// Whether it counts against `ParticleLimit.SPORE_BLOSSOM`.
    pub(crate) fn limited(&self) -> bool {
        matches!(
            self.behaviour,
            Behaviour::World(WorldKind::Suspended { limited: true })
        )
    }

    /// `(age + partial) / lifetime`, as the kinds that change over their life count it.
    fn life_share(&self, partial: f32) -> f32 {
        (self.age as f32 + partial) / self.lifetime as f32
    }

    /// `getQuadSize(partial)` of a kind of the world (but for the growth of those
    /// that grow, which the renderer works out).
    pub(super) fn world_size_at(&self, kind: WorldKind, partial: f32) -> f32 {
        match kind {
            WorldKind::Flame => {
                let s = self.life_share(partial);
                self.quad_size * (1.0 - s * s * 0.5)
            }
            WorldKind::Lava => {
                let s = self.life_share(partial);
                self.quad_size * (1.0 - s * s)
            }
            WorldKind::Portal { .. } => {
                let mut s = self.life_share(partial);
                s = 1.0 - s;
                s *= s;
                s = 1.0 - s;
                self.quad_size * s
            }
            WorldKind::ReversePortal => {
                let s = 1.0 - (self.age as f32 + partial) / (self.lifetime as f32 * 1.5);
                self.quad_size * s
            }
            _ => self.quad_size,
        }
    }

    /// `getLightCoords(partial)` of a kind of the world, from the level's light where
    /// it is.
    pub(super) fn world_light_at(&self, kind: WorldKind, level: u32, partial: f32) -> u32 {
        // `PortalParticle`'s and `FlyTowardsPositionParticle`'s: brighter by the
        // fourth power of how far through its life it is.
        let late_glow = || {
            let mut brightness = self.age as f32 / self.lifetime as f32;
            brightness *= brightness;
            brightness *= brightness;
            add_smooth_block_emission(level, brightness)
        };
        match kind {
            WorldKind::Flame => add_smooth_block_emission(level, self.life_share(partial)),
            WorldKind::Lava
            | WorldKind::FlyStraight { .. }
            | WorldKind::FlyTowards { vault: true, .. }
            | WorldKind::Rising { glowing: true } => with_block(level, 15),
            WorldKind::Drip(drip) if drip.glowing => with_block(level, 15),
            WorldKind::Portal { .. } | WorldKind::ReversePortal | WorldKind::FlyTowards { .. } => {
                late_glow()
            }
            WorldKind::EndRod => FULL_BRIGHT,
            // Block light only, the sky's none: it is its own light.
            WorldKind::Firefly => {
                let progress = clamp01(self.life_share(partial));
                (255.0 * fade_amount(progress, 0.1, 0.3)) as i32 as u32
            }
            _ => level,
        }
    }

    /// Red, green, blue and alpha as a kind of the world's `extract` leaves them
    /// `partial` of the way into the tick.
    pub(super) fn world_colour_at(&self, kind: WorldKind, partial: f32) -> [f32; 4] {
        let [r, g, b] = self.colour;
        let alpha = match kind {
            // `LifetimeAlpha(0, 0.6, 0.25, 1).currentAlphaForAge`: none for its first
            // quarter, then up to 0.6.
            WorldKind::FlyTowards { vault: true, .. } => {
                let t = (self.life_share(partial) - 0.25) / (1.0 - 0.25);
                if t < 0.0 {
                    0.0
                } else if t > 1.0 {
                    0.6
                } else {
                    0.0 + t * (0.6 - 0.0)
                }
            }
            _ => self.alpha,
        };
        [r, g, b, alpha]
    }

    /// One tick of a kind of the world; what it makes goes to `spawn`.
    pub(super) fn tick_world(
        &mut self,
        kind: WorldKind,
        world: &World<'_>,
        spawn: &mut Vec<Spawned>,
    ) {
        let env = world.env.as_ref();
        match kind {
            WorldKind::Flame | WorldKind::Suspended { .. } | WorldKind::Swelling => {
                self.base_tick(env);
            }
            WorldKind::Lava => {
                self.base_tick(env);
                if !self.removed {
                    let odds = self.age as f32 / self.lifetime as f32;
                    if self.random.next_float() > odds {
                        spawn.push(Spawned::Add {
                            particle: Options::simple(ParticleType::Smoke),
                            pos: self.pos,
                            vel: self.vel,
                        });
                    }
                }
            }
            WorldKind::Drip(drip) => self.tick_drip(drip, env, spawn),
            WorldKind::FallingDust { rot_speed } => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                    return;
                }
                self.age_sprite();
                self.o_roll = self.roll;
                self.roll += std::f32::consts::PI * rot_speed * 2.0;
                if self.on_ground {
                    self.roll = 0.0;
                    self.o_roll = 0.0;
                }
                self.move_by(env, self.vel);
                self.vel[1] -= F0003;
                self.vel[1] = self.vel[1].max(-F014);
            }
            WorldKind::Town => {
                self.old = self.pos;
                let left = self.lifetime;
                self.lifetime -= 1;
                if left <= 0 {
                    self.removed = true;
                    return;
                }
                self.move_by(env, self.vel);
                for v in &mut self.vel {
                    *v *= 0.99;
                }
            }
            WorldKind::Portal { start } => {
                if self.aged_out() {
                    return;
                }
                let mut pos = self.age as f32 / self.lifetime as f32;
                let a = pos;
                pos = -pos + pos * pos * 2.0;
                pos = 1.0 - pos;
                let pos = f64::from(pos);
                self.pos = [
                    start[0] + self.vel[0] * pos,
                    start[1] + self.vel[1] * pos + f64::from(1.0 - a),
                    start[2] + self.vel[2] * pos,
                ];
            }
            WorldKind::ReversePortal => {
                if self.aged_out() {
                    return;
                }
                let speed = f64::from(self.age as f32 / self.lifetime as f32);
                for i in 0..3 {
                    self.pos[i] += self.vel[i] * speed;
                }
            }
            WorldKind::FlyTowards { start, .. } => {
                if self.aged_out() {
                    return;
                }
                let mut pos = self.age as f32 / self.lifetime as f32;
                pos = 1.0 - pos;
                let mut pp = 1.0 - pos;
                pp *= pp;
                pp *= pp;
                let pos = f64::from(pos);
                self.pos = [
                    start[0] + self.vel[0] * pos,
                    start[1] + self.vel[1] * pos - f64::from(pp * 1.2),
                    start[2] + self.vel[2] * pos,
                ];
            }
            WorldKind::FlyStraight { start } => {
                if self.aged_out() {
                    return;
                }
                let normalized = self.age as f32 / self.lifetime as f32;
                let along = f64::from(1.0 - normalized);
                for i in 0..3 {
                    self.pos[i] = start[i] + self.vel[i] * along;
                }
                // `ARGB.srgbLerp`: each channel in whole steps.
                let lerp = |shift: u32| {
                    let channel = |c: i32| c >> shift & 0xFF;
                    lerp_int(normalized, channel(OMINOUS_FROM), channel(OMINOUS_TO))
                };
                let colour = (lerp(24) & 0xFF) << 24
                    | (lerp(16) & 0xFF) << 16
                    | (lerp(8) & 0xFF) << 8
                    | lerp(0) & 0xFF;
                self.colour = [channel(colour, 16), channel(colour, 8), channel(colour, 0)];
                self.alpha = channel(colour, 24);
            }
            WorldKind::EndRod => {
                // `SimpleAnimatedParticle.tick`.
                self.base_tick(env);
                self.age_sprite();
                let half = self.lifetime / 2;
                if self.age > half {
                    self.alpha = 1.0 - (self.age as f32 - half as f32) / self.lifetime as f32;
                    for (i, shift) in [16, 8, 0].into_iter().enumerate() {
                        let fade = channel(END_ROD_FADE, shift);
                        self.colour[i] += (fade - self.colour[i]) * 0.2;
                    }
                }
            }
            WorldKind::Rising { .. } => {
                self.base_tick(env);
                self.age_sprite();
            }
            WorldKind::Leaves(leaves) => self.tick_leaves(leaves, env),
            WorldKind::Firefly => {
                self.base_tick(env);
                let air =
                    env.is_none_or(|env| env.blocks.is_air(env.state(self.pos.map(mth::floor))));
                if !air {
                    self.removed = true;
                } else {
                    let progress = clamp01(self.age as f32 / self.lifetime as f32);
                    self.alpha = fade_amount(progress, 0.3, 0.5);
                    if self.random.next_float() > 0.95 || self.age == 1 {
                        let r = &mut self.random;
                        let (x, y, z) = (r.next_float(), r.next_float(), r.next_float());
                        self.vel = [
                            f64::from(-0.05 + 0.1 * x),
                            f64::from(-0.05 + 0.1 * y),
                            f64::from(-0.05 + 0.1 * z),
                        ];
                    }
                }
            }
            WorldKind::CampfireSmoke => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                // `!(alpha <= 0)`: a NaN alpha lives on.
                if age < self.lifetime && (self.alpha > 0.0 || self.alpha.is_nan()) {
                    for i in [0, 2] {
                        let a = self.random.next_float();
                        let sign = if next_boolean(&mut self.random) {
                            1
                        } else {
                            -1
                        };
                        self.vel[i] += f64::from(a / 5000.0 * sign as f32);
                    }
                    self.vel[1] -= f64::from(self.gravity);
                    self.move_by(env, self.vel);
                    if self.age >= self.lifetime - 60 && self.alpha > 0.01 {
                        self.alpha -= 0.015;
                    }
                } else {
                    self.removed = true;
                }
            }
        }
    }

    /// The start of the kinds' ticks that place themselves: the place kept, older by
    /// one, and gone past the lifetime (`true`).
    fn aged_out(&mut self) -> bool {
        self.old = self.pos;
        let age = self.age;
        self.age += 1;
        if age >= self.lifetime {
            self.removed = true;
        }
        self.removed
    }

    /// `DripParticle.tick`, with each stage's `preMoveUpdate` and `postMoveUpdate`.
    fn tick_drip(&mut self, drip: Drip, env: Option<&Env<'_>>, spawn: &mut Vec<Spawned>) {
        self.old = self.pos;
        if let DripStage::Hang { cooling: true, .. } = drip.stage {
            self.colour = [
                1.0,
                16.0 / (40 - self.lifetime + 16) as f32,
                4.0 / (40 - self.lifetime + 8) as f32,
            ];
        }
        let left = self.lifetime;
        self.lifetime -= 1;
        if left <= 0 {
            self.removed = true;
            if let DripStage::Hang { next, .. } = drip.stage {
                spawn.push(Spawned::Add {
                    particle: Options::simple(next),
                    pos: self.pos,
                    vel: self.vel,
                });
            }
        }
        if self.removed {
            return;
        }
        self.vel[1] -= f64::from(self.gravity);
        self.move_by(env, self.vel);
        match drip.stage {
            DripStage::Hang { .. } => {
                for v in &mut self.vel {
                    *v *= 0.02;
                }
            }
            DripStage::Fall => {
                if self.on_ground {
                    self.removed = true;
                }
            }
            DripStage::FallAndLand { next, sound } => {
                if self.on_ground {
                    self.removed = true;
                    spawn.push(Spawned::Add {
                        particle: Options::simple(next),
                        pos: self.pos,
                        vel: [0.0; 3],
                    });
                    if let Some(event) = sound {
                        // `Mth.randomBetween(random, 0.3, 1)`.
                        let volume = self.random.next_float() * (1.0 - 0.3) + 0.3;
                        spawn.push(Spawned::Sound {
                            event,
                            volume,
                            pos: self.pos,
                        });
                    }
                }
            }
            DripStage::Land => {}
        }
        if self.removed {
            return;
        }
        for v in &mut self.vel {
            *v *= F098;
        }
        if drip.fluid != Fluid::Empty
            && let Some(env) = env
        {
            let block = self.pos.map(mth::floor);
            let fluid = env.fluid(block);
            let height = f64::from(env.fluid_height(block, fluid));
            if fluid.fluid == drip.fluid && self.pos[1] < f64::from(block[1]) + height {
                self.removed = true;
            }
        }
    }

    /// `FallingParticle.tick`: blown about as it ages, turning ever faster; gone on the
    /// ground, or once something stops it sideways.
    fn tick_leaves(&mut self, mut leaves: Leaves, env: Option<&Env<'_>>) {
        self.old = self.pos;
        let left = self.lifetime;
        self.lifetime -= 1;
        if left <= 0 {
            self.removed = true;
        }
        if self.removed {
            return;
        }
        let alive_ticks = (300 - self.lifetime) as f32;
        let relative_age = (alive_ticks / 300.0).min(1.0);
        let age = f64::from(relative_age);
        let (mut xa, mut za) = (0.0, 0.0);
        if leaves.flow_away {
            xa += leaves.xa_flow_scale * age.powf(1.25);
            za += leaves.za_flow_scale * age.powf(1.25);
        }
        if leaves.swirl {
            let wind = f64::from(leaves.wind_big);
            xa += age * (age * leaves.swirl_period).cos() * wind;
            za += age * (age * leaves.swirl_period).sin() * wind;
        }
        self.vel[0] += xa * F0025;
        self.vel[2] += za * F0025;
        self.vel[1] -= f64::from(self.gravity);
        leaves.rot_speed += leaves.spin_acceleration / 20.0;
        self.o_roll = self.roll;
        self.roll += leaves.rot_speed / 20.0;
        self.behaviour = Behaviour::World(WorldKind::Leaves(leaves));
        self.move_by(env, self.vel);
        if self.on_ground || self.lifetime < 299 && (self.vel[0] == 0.0 || self.vel[2] == 0.0) {
            self.removed = true;
        }
        if !self.removed {
            let friction = f64::from(self.friction);
            for v in &mut self.vel {
                *v *= friction;
            }
        }
    }
}

/// The kinds made here.
pub(crate) fn is_world_kind(kind: ParticleType) -> bool {
    use ParticleType as T;
    matches!(
        kind,
        T::Flame
            | T::SoulFireFlame
            | T::CopperFireFlame
            | T::SmallFlame
            | T::Lava
            | T::DrippingLava
            | T::FallingLava
            | T::LandingLava
            | T::DrippingWater
            | T::FallingWater
            | T::DrippingHoney
            | T::FallingHoney
            | T::LandingHoney
            | T::FallingNectar
            | T::FallingSporeBlossom
            | T::DrippingObsidianTear
            | T::FallingObsidianTear
            | T::LandingObsidianTear
            | T::DrippingDripstoneWater
            | T::FallingDripstoneWater
            | T::DrippingDripstoneLava
            | T::FallingDripstoneLava
            | T::FallingDust
            | T::Ash
            | T::WhiteAsh
            | T::WhiteSmoke
            | T::Underwater
            | T::SporeBlossomAir
            | T::CrimsonSpore
            | T::WarpedSpore
            | T::Mycelium
            | T::HappyVillager
            | T::Composter
            | T::Dolphin
            | T::EggCrack
            | T::Note
            | T::Heart
            | T::AngryVillager
            | T::Portal
            | T::ReversePortal
            | T::Enchant
            | T::Nautilus
            | T::VaultConnection
            | T::OminousSpawning
            | T::EndRod
            | T::Soul
            | T::SculkSoul
            | T::CherryLeaves
            | T::PaleOakLeaves
            | T::RedPoplarLeaves
            | T::OrangePoplarLeaves
            | T::YellowPoplarLeaves
            | T::TintedLeaves
            | T::Firefly
            | T::CampfireCosySmoke
            | T::CampfireSignalSmoke
    )
}

/// The lava drops' colour: orange.
const LAVA: [f32; 3] = [1.0, 0.285_714_3, 0.083_333_336];
/// The water drops'.
const WATER: [f32; 3] = [0.2, 0.3, 1.0];
/// Crying obsidian's tears'.
const TEAR: [f32; 3] = [0.511_718_75, 0.031_25, 0.890_625];

impl ParticleEngine {
    /// The providers of the kinds of the world (`ParticleResources.registerProviders`):
    /// `None` for falling dust of a block that is not drawn.
    pub(super) fn make_world(
        &mut self,
        particle: &Options,
        pos: [f64; 3],
        vel: [f64; 3],
    ) -> Option<Particle> {
        use ParticleType as T;
        let kind = particle.kind;
        let p = match kind {
            T::Flame | T::SoulFireFlame | T::CopperFireFlame | T::SmallFlame => {
                let sprite = self.drawn(kind);
                let mut p = Particle::rising(
                    self.next_particle_seed(),
                    pos,
                    vel,
                    sprite,
                    WorldKind::Flame,
                );
                // `SmallFlameProvider`: half the size.
                if kind == T::SmallFlame {
                    p.scale(0.5);
                }
                p
            }
            T::Lava => {
                let sprite = self.drawn(kind);
                Particle::lava(self.next_particle_seed(), pos, sprite)
            }
            T::DrippingLava
            | T::FallingLava
            | T::LandingLava
            | T::DrippingWater
            | T::FallingWater
            | T::DrippingHoney
            | T::FallingHoney
            | T::LandingHoney
            | T::FallingNectar
            | T::FallingSporeBlossom
            | T::DrippingObsidianTear
            | T::FallingObsidianTear
            | T::LandingObsidianTear
            | T::DrippingDripstoneWater
            | T::FallingDripstoneWater
            | T::DrippingDripstoneLava
            | T::FallingDripstoneLava => self.drip(kind, pos)?,
            T::FallingDust => {
                let ParticleData::Block(state) = particle.data else {
                    return None;
                };
                let colour = dust_colour(u32::try_from(state).ok()?)?;
                Particle::falling_dust(self.next_particle_seed(), pos, colour)
            }
            // `AshParticle`, `WhiteAshParticle` and `WhiteSmokeParticle`.
            T::Ash => Particle::world_ash_smoke(self.next_particle_seed(), pos, [0.0; 3], kind),
            T::WhiteAsh => {
                // Blown down and towards the north west.
                let r = &mut self.random;
                let (a, b) = (r.next_float(), r.next_float());
                let xa = f64::from(a) * -1.9 * f64::from(b) * 0.1;
                let (a, b) = (r.next_float(), r.next_float());
                let ya = f64::from(a) * -0.5 * f64::from(b) * 0.1 * 5.0;
                let (a, b) = (r.next_float(), r.next_float());
                let za = f64::from(a) * -1.9 * f64::from(b) * 0.1;
                Particle::world_ash_smoke(self.next_particle_seed(), pos, [xa, ya, za], kind)
            }
            T::WhiteSmoke => Particle::world_ash_smoke(self.next_particle_seed(), pos, vel, kind),
            T::Underwater => {
                let sprite = self.drawn(kind);
                let mut p = Particle::suspended(self.next_particle_seed(), pos, None, sprite);
                p.colour = [0.4, 0.4, 0.7];
                p
            }
            T::SporeBlossomAir => {
                let sprite = self.drawn(kind);
                let down = [0.0, -F08, 0.0];
                let mut p = Particle::suspended(self.next_particle_seed(), pos, Some(down), sprite);
                p.behaviour = Behaviour::World(WorldKind::Suspended { limited: true });
                p.lifetime = self.random.next_int(1000 - 500 + 1) + 500;
                p.gravity = 0.01;
                p.colour = [0.32, 0.5, 0.22];
                p
            }
            T::CrimsonSpore => {
                let r = &mut self.random;
                let xa = r.next_gaussian() * 9.999_999_974_752_427E-7;
                let ya = r.next_gaussian() * 9.999_999_747_378_752E-5;
                let za = r.next_gaussian() * 9.999_999_974_752_427E-7;
                let sprite = self.drawn(kind);
                let at = Some([xa, ya, za]);
                let mut p = Particle::suspended(self.next_particle_seed(), pos, at, sprite);
                p.colour = [0.9, 0.4, 0.5];
                p
            }
            T::WarpedSpore => {
                let (a, b) = (self.random.next_float(), self.random.next_float());
                let ya = f64::from(a) * -1.9 * f64::from(b) * 0.1;
                let sprite = self.drawn(kind);
                let at = Some([0.0, ya, 0.0]);
                let mut p = Particle::suspended(self.next_particle_seed(), pos, at, sprite);
                p.colour = [0.1, 0.1, 0.3];
                p.set_size(0.001, 0.001);
                p
            }
            T::Mycelium | T::HappyVillager | T::Composter | T::Dolphin | T::EggCrack => {
                let sprite = self.drawn(kind);
                let mut p = Particle::town(self.next_particle_seed(), pos, vel, sprite);
                match kind {
                    T::Mycelium => {}
                    // `ComposterFillProvider`: three to seven ticks, by the level's
                    // generator.
                    T::Composter => {
                        p.colour = [1.0; 3];
                        p.lifetime = 3 + self.level_random.next_int(5);
                    }
                    // `DolphinSpeedProvider`: blue, partly see-through, half as long.
                    T::Dolphin => {
                        p.colour = [0.3, 0.5, 1.0];
                        p.alpha = 1.0 - self.random.next_float() * 0.7;
                        p.lifetime /= 2;
                    }
                    _ => p.colour = [1.0; 3],
                }
                p
            }
            T::Note => {
                let sprite = self.drawn(kind);
                Particle::note(self.next_particle_seed(), pos, vel[0], sprite)
            }
            T::Heart | T::AngryVillager => {
                let sprite = self.drawn(kind);
                // `AngryVillagerProvider`: half a block higher.
                let at = if kind == T::AngryVillager {
                    [pos[0], pos[1] + 0.5, pos[2]]
                } else {
                    pos
                };
                Particle::heart(self.next_particle_seed(), at, sprite)
            }
            T::Portal | T::ReversePortal => {
                let sprite = self.drawn(kind);
                let mut p = Particle::portal(self.next_particle_seed(), pos, vel, sprite);
                if kind == T::ReversePortal {
                    p.quad_size *= 1.5;
                    p.lifetime = (p.random.next_float() * 2.0) as i32 + 60;
                    p.behaviour = Behaviour::World(WorldKind::ReversePortal);
                }
                p
            }
            T::Enchant | T::Nautilus | T::VaultConnection => {
                let sprite = self.drawn(kind);
                let vault = kind == T::VaultConnection;
                let mut p =
                    Particle::fly_towards(self.next_particle_seed(), pos, vel, vault, sprite);
                if vault {
                    p.scale(1.5);
                }
                p
            }
            T::OminousSpawning => {
                let sprite = self.drawn(kind);
                let mut p = Particle::fly_straight(self.next_particle_seed(), pos, vel, sprite);
                // `Mth.randomBetween(level.getRandom(), 3, 5)`.
                p.scale(self.level_random.next_float() * (5.0 - 3.0) + 3.0);
                p
            }
            T::EndRod => Particle::end_rod(self.next_particle_seed(), pos, vel),
            T::Soul | T::SculkSoul => {
                let sprite = Sprite::Sheet {
                    set: kind,
                    pick: Pick::First,
                };
                let glowing = kind == T::SculkSoul;
                let mut p = Particle::rising(
                    self.next_particle_seed(),
                    pos,
                    vel,
                    sprite,
                    WorldKind::Rising { glowing },
                );
                p.scale(1.5);
                p.age_sprite();
                p.alpha = 1.0;
                p
            }
            T::CherryLeaves
            | T::PaleOakLeaves
            | T::RedPoplarLeaves
            | T::OrangePoplarLeaves
            | T::YellowPoplarLeaves
            | T::TintedLeaves => {
                let sprite = self.drawn(kind);
                let seed = self.next_particle_seed();
                // `CherryProvider` drifts off; the others swirl.
                let mut p = if kind == T::CherryLeaves {
                    Particle::leaves(seed, pos, sprite, 0.25, 2.0, false, true, 1.0, 0.0)
                } else {
                    Particle::leaves(seed, pos, sprite, 0.07, 10.0, true, false, 2.0, 0.021)
                };
                if let ParticleData::Colour(colour) = particle.data {
                    p.colour = [16, 8, 0].map(|shift| channel(colour, shift));
                }
                p
            }
            T::Firefly => {
                let r = &mut self.random;
                let xa = 0.5 - r.next_double();
                let ya = if next_boolean(r) { vel[1] } else { -vel[1] };
                let za = 0.5 - r.next_double();
                let sprite = self.drawn(kind);
                let mut p = Particle::firefly(self.next_particle_seed(), pos, [xa, ya, za], sprite);
                p.lifetime = self.random.next_int(300 - 200 + 1) + 200;
                p.scale(1.5);
                p.alpha = 0.0;
                p
            }
            T::CampfireCosySmoke | T::CampfireSignalSmoke => {
                let sprite = self.drawn(kind);
                let signal = kind == T::CampfireSignalSmoke;
                let mut p =
                    Particle::campfire_smoke(self.next_particle_seed(), pos, vel, signal, sprite);
                p.alpha = if signal { 0.95 } else { 0.9 };
                p
            }
            _ => return None,
        };
        Some(p)
    }

    /// `DripParticle`'s providers.
    fn drip(&mut self, kind: ParticleType, pos: [f64; 3]) -> Option<Particle> {
        use ParticleType as T;
        let sprite = self.drawn(kind);
        let hang = |next, cooling| DripStage::Hang { next, cooling };
        let land = |next, sound| DripStage::FallAndLand { next, sound };
        let (stage, fluid, colour) = match kind {
            T::DrippingLava => (hang(T::FallingLava, true), Fluid::Lava, None),
            T::FallingLava => (land(T::LandingLava, None), Fluid::Lava, Some(LAVA)),
            T::LandingLava => (DripStage::Land, Fluid::Lava, Some(LAVA)),
            T::DrippingWater => (hang(T::FallingWater, false), Fluid::Water, Some(WATER)),
            T::FallingWater => (land(T::Splash, None), Fluid::Water, Some(WATER)),
            T::DrippingHoney => (hang(T::FallingHoney, false), Fluid::Empty, None),
            T::FallingHoney => {
                let sound = Some(SoundEvent::BlockBeehiveDrip);
                (land(T::LandingHoney, sound), Fluid::Empty, None)
            }
            T::LandingHoney => (DripStage::Land, Fluid::Empty, None),
            T::FallingNectar | T::FallingSporeBlossom => (DripStage::Fall, Fluid::Empty, None),
            T::DrippingObsidianTear => (
                hang(T::FallingObsidianTear, false),
                Fluid::Empty,
                Some(TEAR),
            ),
            T::FallingObsidianTear => {
                (land(T::LandingObsidianTear, None), Fluid::Empty, Some(TEAR))
            }
            T::LandingObsidianTear => (DripStage::Land, Fluid::Empty, Some(TEAR)),
            T::DrippingDripstoneWater => {
                let next = T::FallingDripstoneWater;
                (hang(next, false), Fluid::Water, Some(WATER))
            }
            T::FallingDripstoneWater => {
                let sound = Some(SoundEvent::BlockPointedDripstoneDripWater);
                (land(T::Splash, sound), Fluid::Water, Some(WATER))
            }
            T::DrippingDripstoneLava => (hang(T::FallingDripstoneLava, true), Fluid::Lava, None),
            T::FallingDripstoneLava => {
                let sound = Some(SoundEvent::BlockPointedDripstoneDripLava);
                (land(T::LandingLava, sound), Fluid::Lava, Some(LAVA))
            }
            _ => return None,
        };
        let glowing = matches!(
            kind,
            T::DrippingObsidianTear | T::FallingObsidianTear | T::LandingObsidianTear
        );
        let drip = Drip {
            stage,
            fluid,
            glowing,
        };
        let mut p = Particle::drip(self.next_particle_seed(), pos, drip, sprite);
        match kind {
            T::DrippingHoney | T::DrippingObsidianTear => {
                p.gravity *= 0.01;
                p.lifetime = 100;
            }
            T::FallingHoney | T::FallingObsidianTear => p.gravity = 0.01,
            T::LandingHoney => {
                p.lifetime = (128.0 / (f64::from(self.random.next_float()) * 0.8 + 0.2)) as i32;
            }
            T::LandingObsidianTear => {
                p.lifetime = (28.0 / (f64::from(self.random.next_float()) * 0.8 + 0.2)) as i32;
            }
            T::FallingNectar => {
                p.lifetime = (16.0 / (f64::from(self.random.next_float()) * 0.8 + 0.2)) as i32;
                p.gravity = 0.007;
            }
            T::FallingSporeBlossom => {
                // `Mth.randomBetween(particle.random, 0.1, 0.9)`.
                let between = p.random.next_float() * (0.9 - 0.1) + 0.1;
                p.lifetime = (64.0 / between) as i32;
                p.gravity = 0.005;
            }
            _ => {}
        }
        p.colour = match kind {
            T::DrippingHoney => [0.622, 0.508, 0.082],
            T::FallingHoney => [0.582, 0.448, 0.082],
            T::LandingHoney => [0.522, 0.408, 0.082],
            T::FallingNectar => [0.92, 0.782, 0.72],
            T::FallingSporeBlossom => [0.32, 0.5, 0.22],
            _ => colour.unwrap_or([1.0; 3]),
        };
        Some(p)
    }
}

/// `FallingDustParticle.Provider`'s colour of a block, 0xRRGGBB: a falling block's
/// dust colour (`getDustColor`), else its map colour. `None` for a block that is not
/// drawn (but air, whose dust is black).
///
/// The map colours of the blocks the world itself makes dust of (falling and
/// brushable blocks) are here; the others' aren't exported, so their dust is white
/// (and a block with biome colours, whose dust takes them, too).
fn dust_colour(state: u32) -> Option<i32> {
    use Block as B;
    let block = BlockState::from_id(state)?.block();
    let colour = match block {
        B::Air | B::CaveAir | B::VoidAir => 0,
        B::Barrier
        | B::StructureVoid
        | B::Light
        | B::MovingPiston
        | B::BubbleColumn
        | B::Water
        | B::Lava
        | B::EndPortal
        | B::EndGateway => return None,
        // `ColoredFallingBlock`'s dust colours.
        B::Sand => 14_406_560,
        B::RedSand => 11_098_145,
        B::Gravel => -8_356_741,
        B::DragonEgg => -16_777_216,
        // Map colours: `SAND`, `STONE`, `METAL`.
        B::SuspiciousSand => 16_247_203,
        B::SuspiciousGravel => 7_368_816,
        B::Anvil | B::ChippedAnvil | B::DamagedAnvil => 10_987_431,
        // Each colour's `DyeColor.getMapColor`.
        B::WhiteConcretePowder => 16_777_215,
        B::OrangeConcretePowder => 14_188_339,
        B::MagentaConcretePowder => 11_685_080,
        B::LightBlueConcretePowder => 6_724_056,
        B::YellowConcretePowder => 15_066_419,
        B::LimeConcretePowder => 8_375_321,
        B::PinkConcretePowder => 15_892_389,
        B::GrayConcretePowder => 5_000_268,
        B::LightGrayConcretePowder => 10_066_329,
        B::CyanConcretePowder => 5_013_401,
        B::PurpleConcretePowder => 8_339_378,
        B::BlueConcretePowder => 3_361_970,
        B::BrownConcretePowder => 6_704_179,
        B::GreenConcretePowder => 6_717_235,
        B::RedConcretePowder => 10_040_115,
        B::BlackConcretePowder => 1_644_825,
        _ => 0xFF_FFFF,
    };
    Some(colour)
}

/// The kinds' constructors.
impl Particle {
    /// `RisingParticle`: thrown a hundredth as hard plus the speed asked for, a little
    /// off where it was asked (until it first moves), for 8 to 44 ticks.
    fn rising(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
        kind: WorldKind,
    ) -> Particle {
        let mut p = Particle::thrown(seed, pos, vel, sprite, Behaviour::World(kind));
        p.friction = 0.96;
        for i in 0..3 {
            p.vel[i] = p.vel[i] * F001 + vel[i];
        }
        for i in 0..3 {
            let (a, b) = (p.random.next_float(), p.random.next_float());
            p.pos[i] += f64::from((a - b) * 0.05);
        }
        p.lifetime = (8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32 + 4;
        p
    }

    /// `LavaParticle`: thrown up, larger or smaller, falling fast.
    fn lava(seed: i64, pos: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::Lava);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, behaviour);
        p.gravity = 0.75;
        p.friction = 0.999;
        for v in &mut p.vel {
            *v *= F08;
        }
        p.vel[1] = f64::from(p.random.next_float() * 0.4 + 0.05);
        p.quad_size *= p.random.next_float() * 2.0 + 0.2;
        p.lifetime = (16.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p
    }

    /// `DripParticle` and its stages: a hundredth of a block wide, falling slowly
    /// (hanging) or fast.
    fn drip(seed: i64, pos: [f64; 3], drip: Drip, sprite: Sprite) -> Particle {
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::World(WorldKind::Drip(drip)));
        p.set_size(0.01, 0.01);
        p.gravity = 0.06;
        match drip.stage {
            DripStage::Hang { .. } => {
                p.gravity *= 0.02;
                p.lifetime = 40;
            }
            DripStage::FallAndLand { .. } => {
                p.lifetime = (64.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
            }
            DripStage::Land => {
                p.lifetime = (16.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
            }
            DripStage::Fall => {}
        }
        p
    }

    /// `FallingDustParticle`: the block's colour, turned any way and turning.
    fn falling_dust(seed: i64, pos: [f64; 3], colour: i32) -> Particle {
        let sprite = Sprite::Sheet {
            set: ParticleType::FallingDust,
            pick: Pick::First,
        };
        let kind = WorldKind::FallingDust { rot_speed: 0.0 };
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::World(kind));
        p.colour = [16, 8, 0].map(|shift| channel(colour, shift));
        p.quad_size *= 0.674_999_95;
        let base = (32.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p.lifetime = (base as f32 * 0.9).max(1.0) as i32;
        p.age_sprite();
        let rot_speed = (p.random.next_float() - 0.5) * 0.1;
        p.roll = p.random.next_float() * std::f32::consts::TAU;
        p.behaviour = Behaviour::World(WorldKind::FallingDust { rot_speed });
        p
    }

    /// `BaseAshSmokeParticle` of ash (grey, sinking), white ash (sinking slowly) and
    /// white smoke (rising, stopped by blocks): `vel` added to a tenth of the throw.
    fn world_ash_smoke(seed: i64, pos: [f64; 3], vel: [f64; 3], set: ParticleType) -> Particle {
        let smoke = set == ParticleType::WhiteSmoke;
        let (dir_y, colour_random, max_lifetime, gravity) = match set {
            ParticleType::Ash => (-0.1_f32, 0.5_f32, 20, 0.1_f32),
            ParticleType::WhiteAsh => (-0.1, 0.0, 20, 0.0125),
            _ => (0.1, 0.3, 8, -0.1),
        };
        let sprite = Sprite::Sheet {
            set,
            pick: Pick::First,
        };
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Smoke);
        p.friction = 0.96;
        p.gravity = gravity;
        p.speed_up_when_y_motion_is_blocked = true;
        for (i, dir) in [0.1_f32, dir_y, 0.1].into_iter().enumerate() {
            p.vel[i] *= f64::from(dir);
        }
        for i in 0..3 {
            p.vel[i] += vel[i];
        }
        let col = p.random.next_float() * colour_random;
        p.colour = [col; 3];
        p.quad_size *= 0.75;
        let life = f64::from(max_lifetime) / (f64::from(p.random.next_float()) * 0.8 + 0.2);
        p.lifetime = (life as i32).max(1);
        p.age_sprite();
        p.has_physics = smoke;
        p.colour = match set {
            ParticleType::WhiteAsh => [16, 8, 0].map(|shift| channel(WHITE_ASH, shift)),
            ParticleType::WhiteSmoke => [0.729_411_8, 0.694_117_67, 0.760_784_3],
            _ => p.colour,
        };
        p
    }

    /// `SuspendedParticle`: an eighth of a block below where it was asked, floating
    /// where it was put (`vel` none) or as it was thrown.
    fn suspended(seed: i64, pos: [f64; 3], vel: Option<[f64; 3]>, sprite: Sprite) -> Particle {
        let at = [pos[0], pos[1] - 0.125, pos[2]];
        let behaviour = Behaviour::World(WorldKind::Suspended { limited: false });
        let mut p = match vel {
            Some(vel) => Particle::thrown(seed, at, vel, sprite, behaviour),
            None => Particle::placed(seed, at, sprite, behaviour),
        };
        p.set_size(0.01, 0.01);
        let low = if vel.is_some() { 0.6 } else { 0.2 };
        p.quad_size *= p.random.next_float() * 0.6 + low;
        p.lifetime = (16.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p.has_physics = false;
        p.friction = 1.0;
        p.gravity = 0.0;
        p
    }

    /// A thrown `SuspendedParticle` (tests).
    #[cfg(test)]
    pub(super) fn suspended_for_test(seed: i64, pos: [f64; 3], vel: [f64; 3]) -> Particle {
        let sprite = Sprite::Sheet {
            set: ParticleType::CrimsonSpore,
            pick: Pick::First,
        };
        Particle::suspended(seed, pos, Some(vel), sprite)
    }

    /// `SuspendedTownParticle`: dark grey, thrown a fiftieth as hard.
    fn town(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::Town);
        let mut p = Particle::thrown(seed, pos, vel, sprite, behaviour);
        let br = p.random.next_float() * 0.1 + 0.2;
        p.colour = [br; 3];
        p.set_size(0.02, 0.02);
        p.quad_size *= p.random.next_float() * 0.6 + 0.5;
        for v in &mut p.vel {
            *v *= F002;
        }
        p.lifetime = (20.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p
    }

    /// `NoteParticle`: a note thrown up, coloured by its pitch (`colour`, 0 to 1 round
    /// the colour wheel).
    fn note(seed: i64, pos: [f64; 3], colour: f64, sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::Swelling);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, behaviour);
        p.friction = 0.66;
        p.speed_up_when_y_motion_is_blocked = true;
        for v in &mut p.vel {
            *v *= F001;
        }
        p.vel[1] += 0.2;
        let colour = colour as f32;
        let wheel = |offset: f32| {
            let s = mth::sin(f64::from((colour + offset) * std::f32::consts::TAU));
            (s * 0.65 + 0.35).max(0.0)
        };
        p.colour = [wheel(0.0), wheel(0.333_333_34), wheel(0.666_666_7)];
        p.quad_size *= 1.5;
        p.lifetime = 6;
        p
    }

    /// `HeartParticle`: rises a little, through blocks, for sixteen ticks.
    fn heart(seed: i64, pos: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::Swelling);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, behaviour);
        p.speed_up_when_y_motion_is_blocked = true;
        p.friction = 0.86;
        for v in &mut p.vel {
            *v *= F001;
        }
        p.vel[1] += 0.1;
        p.quad_size *= 1.5;
        p.lifetime = 16;
        p.has_physics = false;
        p
    }

    /// `PortalParticle`: purple, small.
    fn portal(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::Portal { start: pos });
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.vel = vel;
        p.quad_size = 0.1 * (p.random.next_float() * 0.2 + 0.5);
        let br = p.random.next_float() * 0.6 + 0.4;
        p.colour = [br * 0.9, br * 0.3, br];
        p.lifetime = (p.random.next_float() * 10.0) as i32 + 40;
        p
    }

    /// `FlyTowardsPositionParticle`: starts its speed away from where it was asked,
    /// pale blue; a vault's (`vault`) glows and fades in.
    fn fly_towards(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        vault: bool,
        sprite: Sprite,
    ) -> Particle {
        let behaviour = Behaviour::World(WorldKind::FlyTowards { start: pos, vault });
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.alpha = if vault { 0.0 } else { 1.0 };
        p.vel = vel;
        p.old = [pos[0] + vel[0], pos[1] + vel[1], pos[2] + vel[2]];
        p.pos = p.old;
        p.quad_size = 0.1 * (p.random.next_float() * 0.5 + 0.2);
        let br = p.random.next_float() * 0.6 + 0.4;
        p.colour = [0.9 * br, 0.9 * br, br];
        p.has_physics = false;
        p.lifetime = (p.random.next_float() * 10.0) as i32 + 30;
        p
    }

    /// `FlyStraightTowardsParticle`: starts its speed away from where it was asked.
    fn fly_straight(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::FlyStraight { start: pos });
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.vel = vel;
        p.old = [pos[0] + vel[0], pos[1] + vel[1], pos[2] + vel[2]];
        p.pos = p.old;
        p.quad_size = 0.1 * (p.random.next_float() * 0.5 + 0.2);
        p.has_physics = false;
        p.lifetime = (p.random.next_float() * 5.0) as i32 + 25;
        p
    }

    /// `EndRodParticle`: a `SimpleAnimatedParticle` that drifts as thrown, for three
    /// to three and a half seconds.
    fn end_rod(seed: i64, pos: [f64; 3], vel: [f64; 3]) -> Particle {
        let sprite = Sprite::Sheet {
            set: ParticleType::EndRod,
            pick: Pick::First,
        };
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::World(WorldKind::EndRod));
        p.friction = 0.91;
        p.gravity = 0.0125;
        p.vel = vel;
        p.quad_size *= 0.75;
        p.lifetime = 60 + p.random.next_int(12);
        p.age_sprite();
        p
    }

    /// `FallingParticle` of a leaf: `fall` how fast it falls, `side` how hard the
    /// wind blows it, `scale` its size and `start` how fast it starts falling.
    #[allow(clippy::too_many_arguments)]
    fn leaves(
        seed: i64,
        pos: [f64; 3],
        sprite: Sprite,
        fall: f32,
        side: f32,
        swirl: bool,
        flow_away: bool,
        scale: f32,
        start: f32,
    ) -> Particle {
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::Piece);
        let r = &mut p.random;
        let rot_speed = (if next_boolean(r) { -30.0_f64 } else { 30.0 }).to_radians() as f32;
        let spin_acceleration = (if next_boolean(r) { -5.0_f64 } else { 5.0 }).to_radians() as f32;
        p.lifetime = 300;
        p.gravity = fall * 1.2 * 0.0025;
        let size = scale
            * if next_boolean(&mut p.random) {
                0.05
            } else {
                0.075
            };
        p.quad_size = size;
        p.set_size(size, size);
        p.friction = 1.0;
        p.vel[1] = -f64::from(start);
        let particle_random = p.random.next_float();
        let angle = f64::from(particle_random * 60.0).to_radians();
        p.behaviour = Behaviour::World(WorldKind::Leaves(Leaves {
            rot_speed,
            spin_acceleration,
            wind_big: side,
            swirl,
            flow_away,
            xa_flow_scale: angle.cos() * f64::from(side),
            za_flow_scale: angle.sin() * f64::from(side),
            swirl_period: f64::from(1000.0 + particle_random * 3000.0).to_radians(),
        }));
        p
    }

    /// `FireflyParticle`: thrown, slowed to four fifths.
    fn firefly(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::World(WorldKind::Firefly);
        let mut p = Particle::thrown(seed, pos, vel, sprite, behaviour);
        p.speed_up_when_y_motion_is_blocked = true;
        p.friction = 0.96;
        p.quad_size *= 0.75;
        p.vel[1] *= F08;
        p.vel[0] *= F08;
        p.vel[2] *= F08;
        p
    }

    /// `CampfireSmokeParticle`: three times the size, for four to six seconds (a signal
    /// fire's for fourteen to sixteen and a half).
    fn campfire_smoke(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        signal: bool,
        sprite: Sprite,
    ) -> Particle {
        let behaviour = Behaviour::World(WorldKind::CampfireSmoke);
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.scale(3.0);
        p.set_size(0.25, 0.25);
        p.lifetime = p.random.next_int(50) + if signal { 280 } else { 80 };
        p.gravity = 3.0E-6;
        let up = p.random.next_float() / 500.0;
        p.vel = [vel[0], vel[1] + f64::from(up), vel[2]];
        p
    }
}
