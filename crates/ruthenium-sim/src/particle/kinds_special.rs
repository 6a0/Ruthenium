//! The kinds of particle that creatures, effects and special blocks make (vanilla's
//! `SpellParticle` variants, `GlowParticle`, `SquidInkParticle`, the sculk and warden
//! kinds, gusts, vibrations, trails, block markers, fireworks, bubbles, rain, snow and
//! 26.3's sulfur and geyser kinds), each as its provider makes it and its class ticks
//! and draws it (`net/minecraft/client/particle/*`).
//!
//! Most are a [`Particle`] with a [`Special`] behaviour; the four that are never drawn
//! (gust and geyser emitters, noxious gas clouds, a firework's starter) are
//! [`SpecialSeed`]s. The same rules as [`super`]'s hold: vanilla's float and double
//! types, its order of operations, and its draws from the same generators in the same
//! order.

use ruthenium_data::v26_3::registries::ParticleType;
use ruthenium_javamath::mth;
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::particle::{Particle as Options, ParticleData, PositionSource};

use super::super::engine::{FireworkBurst, NoRender, ParticleEngine, Pending};
use super::super::record::{Facing, ParticleRecord, Pick, Sprite};
use super::{Behaviour, F01, F02, F03, F098, Particle, Spawned, World, channel};
use crate::fluid::Fluid;

#[cfg(test)]
#[path = "golden_special.rs"]
mod golden;
#[cfg(test)]
#[path = "tests_special.rs"]
mod tests;

/// What a kind of this group does in its tick beyond moving, and how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Special {
    /// `SquidInkParticle`: a `SimpleAnimatedParticle` that fades out over its second
    /// half and sinks through air, in full light.
    Ink,
    /// `GlowParticle`: lit more the older it gets.
    Glow,
    /// `DragonBreathParticle`: drifts, and once it has hit the ground rises slowly.
    DragonBreath { hit_ground: bool },
    /// `DustColorTransitionParticle`: from one colour to the other over its life.
    DustTransition { from: [f32; 3], to: [f32; 3] },
    /// `DustPlumeParticle`: its gravity and friction fall away each tick.
    DustPlume,
    /// `SimpleVerticalParticle`, `BlockMarker` and `OverlayParticle`: `Particle.tick`
    /// and nothing more.
    Plain,
    /// `BlockMarker`: a whole block picture half a block across.
    Marker,
    /// `FireworkParticles.OverlayParticle` (flash): a large flash that swells and
    /// fades in four ticks.
    Flash,
    /// `TrialSpawnerDetectionParticle`: upright, lit as by a light of 15.
    Detection,
    /// `SculkChargeParticle` and `SculkChargePopParticle`: lit as by a light of 15.
    Sculk,
    /// `ShriekParticle`: two rings that wait `delay` ticks, then rise.
    Shriek { delay: i32 },
    /// `VibrationSignalParticle`: flies to its target, turned towards it (`rot` and
    /// `pitch` a tick ago and now). `seen`: where an entity target was last found.
    Vibration {
        target: PositionSource,
        seen: Option<[f64; 3]>,
        rot: [f32; 2],
        pitch: [f32; 2],
    },
    /// `TrailParticle`: flies to `target`, arriving as it dies.
    Trail { target: [f64; 3] },
    /// `FireworkParticles.SparkParticle`: a `SimpleAnimatedParticle` that may leave a
    /// trail, twinkle, and fade to another colour.
    Spark {
        trail: bool,
        twinkle: bool,
        fade: Option<[f32; 3]>,
    },
    /// `BubbleParticle`: lives only in water.
    Bubble,
    /// `BubblePopParticle`.
    BubblePop,
    /// `BubbleColumnUpParticle`: lives only in water.
    BubbleColumnUp,
    /// `WaterCurrentDownParticle`: spirals down through water.
    CurrentDown { angle: f32 },
    /// `WakeParticle` (fishing): its box grows and its pictures cycle as it ages.
    Wake,
    /// `SnowflakeParticle`.
    Snowflake,
    /// `SulfurBubbleParticle`: rises three blocks through still water, growing.
    SulfurBubble(SulfurBubble),
    /// `NoxiousGasParticle`: fades out over its second half.
    NoxiousGas { fade_start: f32 },
    /// `GeyserBaseParticle` (`BaseAshSmokeParticle`'s tick).
    GeyserBase,
    /// `GeyserPlumeParticle`.
    GeyserPlume(Plume),
}

/// What a `SulfurBubbleParticle` keeps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SulfurBubble {
    y_start: f64,
    y_end: f64,
    size_start: f32,
    y_prev: f64,
}

/// What a `GeyserPlumeParticle` keeps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Plume {
    start_y: f64,
    max_y: f64,
    initial_propulsion: f32,
    spray: [f32; 2],
    min_size: f32,
    max_size: f32,
    done: bool,
}

impl Special {
    /// `getQuadSize` of the kinds that grow to their size over a thirty-second of their
    /// life.
    pub(super) fn grows(self) -> bool {
        matches!(
            self,
            Special::DragonBreath { .. }
                | Special::DustTransition { .. }
                | Special::DustPlume
                | Special::Detection
                | Special::NoxiousGas { .. }
                | Special::GeyserBase
        )
    }

    /// `getLightCoords` of the kinds lit by nothing (`SimpleAnimatedParticle`'s, the
    /// trail's).
    pub(super) fn full_bright(self) -> bool {
        matches!(
            self,
            Special::Ink | Special::Trail { .. } | Special::Spark { .. }
        )
    }

    /// `getLayer`: the kinds drawn translucent.
    pub(super) fn translucent(self) -> bool {
        matches!(
            self,
            Special::Ink
                | Special::Sculk
                | Special::Shriek { .. }
                | Special::Vibration { .. }
                | Special::Spark { .. }
                | Special::Flash
                | Special::NoxiousGas { .. }
        )
    }
}

/// A kind's first picture (`sprites.first()`), to be aged by `setSpriteFromAge`.
fn first(set: ParticleType) -> Sprite {
    Sprite::Sheet {
        set,
        pick: Pick::First,
    }
}

/// `Mth.nextFloat(random, min, max)`: nothing drawn when there is no range.
fn next_float_between(r: &mut LegacyRandom, min: f32, max: f32) -> f32 {
    if min >= max {
        min
    } else {
        r.next_float() * (max - min) + min
    }
}

/// `RandomSource.nextBoolean`.
fn next_boolean(r: &mut LegacyRandom) -> bool {
    r.next(1) != 0
}

/// `LightCoordsUtil.withBlock(coords, 15)`: the sky's light, and a block light of 15.
fn lit_as_block(level: u32) -> u32 {
    level & 0xFF_0000 | 15 << 4
}

/// `Vec3.atCenterOf`.
fn centre(b: [i32; 3]) -> [f64; 3] {
    b.map(|c| f64::from(c) + 0.5)
}

/// Whether the block at `b` is air (`BlockState.isAir`); without the level's blocks,
/// whether it is the first state.
fn is_air(world: &World<'_>, b: [i32; 3]) -> bool {
    let state = world.level.block(b[0], b[1], b[2]);
    world
        .env
        .as_ref()
        .map_or(state == 0, |env| env.blocks.is_air(state))
}

/// The fluid at `b`; none without the level's blocks.
fn fluid_at(world: &World<'_>, b: [i32; 3]) -> crate::fluid::FluidState {
    world
        .env
        .as_ref()
        .map_or(crate::fluid::FluidState::EMPTY, |env| env.fluid(b))
}

/// `getFluidState(pos).is(FluidTags.WATER)` where the particle is.
fn in_water(world: &World<'_>, pos: [f64; 3]) -> bool {
    fluid_at(world, pos.map(mth::floor)).fluid.is_water()
}

/// A quaternion (x, y, z, w) as JOML keeps one, in floats.
type Quat = [f32; 4];

/// `Quaternionf.mul`: `a` then `b` (b turned by a).
fn quat_mul(a: Quat, b: Quat) -> Quat {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// `rotationX(angle)`.
fn rot_x(angle: f32) -> Quat {
    let half = angle * 0.5;
    [half.sin(), 0.0, 0.0, half.cos()]
}

/// `rotationY(angle)`.
fn rot_y(angle: f32) -> Quat {
    let half = angle * 0.5;
    [0.0, half.sin(), 0.0, half.cos()]
}

/// `ShriekParticle`'s two rings: tipped back by a sixth of a turn (`rotationX`), and
/// the same turned about the vertical to face the other way (`rotationYXZ`).
#[allow(clippy::approx_constant)] // Vanilla's own figure, not π/3.
const SHRIEK_TILT: f32 = 1.0472;

fn shriek_rotations() -> [Quat; 2] {
    [
        rot_x(-SHRIEK_TILT),
        quat_mul(rot_y(-std::f32::consts::PI), rot_x(SHRIEK_TILT)),
    ]
}

/// `DyeColor.BLACK.getFireworkColor()`: a burst with no colours.
const BLACK_FIREWORK: i32 = 1_973_019;

/// `FireworkParticles.Starter.CREEPER_PARTICLE_COORDS` and `STAR_PARTICLE_COORDS`.
const CREEPER: [[f64; 2]; 12] = [
    [0.0, 0.2],
    [0.2, 0.2],
    [0.2, 0.6],
    [0.6, 0.6],
    [0.6, 0.2],
    [0.2, 0.2],
    [0.2, 0.0],
    [0.4, 0.0],
    [0.4, -0.6],
    [0.2, -0.6],
    [0.2, -0.4],
    [0.0, -0.4],
];
const STAR: [[f64; 2]; 6] = [
    [0.0, 1.0],
    [0.3455, 0.309],
    [0.9511, 0.309],
    [0.379_591_836_734_693_9, -0.126_530_612_244_897_95],
    [0.612_244_897_959_183_7, -0.804_081_632_653_061_2],
    [0.0, -0.359_183_673_469_387_73],
];

/// Whether this group has a provider for `kind`.
pub(in crate::particle) fn provides(kind: ParticleType) -> bool {
    use ParticleType as T;
    matches!(
        kind,
        T::Infested
            | T::RaidOmen
            | T::TrialOmen
            | T::Witch
            | T::Sneeze
            | T::Spit
            | T::SquidInk
            | T::GlowSquidInk
            | T::Glow
            | T::WaxOn
            | T::WaxOff
            | T::ElectricSpark
            | T::Scrape
            | T::DragonBreath
            | T::DustColorTransition
            | T::DustPlume
            | T::PauseMobGrowth
            | T::ResetMobGrowth
            | T::TrialSpawnerDetection
            | T::TrialSpawnerDetectionOminous
            | T::SculkCharge
            | T::SculkChargePop
            | T::Shriek
            | T::SonicBoom
            | T::Gust
            | T::SmallGust
            | T::GustEmitterLarge
            | T::GustEmitterSmall
            | T::Vibration
            | T::Trail
            | T::BlockMarker
            | T::Firework
            | T::Flash
            | T::Bubble
            | T::BubblePop
            | T::BubbleColumnUp
            | T::CurrentDown
            | T::Fishing
            | T::Rain
            | T::Snowflake
            | T::SulfurBubbles
            | T::NoxiousGas
            | T::NoxiousGasCloud
            | T::Geyser
            | T::GeyserBase
            | T::GeyserPoof
            | T::GeyserPlume
            | T::SulfurCubeGoo
    )
}

/// The kinds, each as its class's constructor makes it.
impl Particle {
    /// `SquidInkParticle`: half a block, of `colour` (0xAARRGGBB), drifting as thrown
    /// for up to 30 ticks (`SimpleAnimatedParticle`: friction 0.91, then 0.92).
    pub(crate) fn ink(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        colour: i32,
        set: ParticleType,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Ink);
        let mut p = Particle::placed(seed, pos, first(set), behaviour);
        p.friction = 0.92;
        p.gravity = 0.0;
        p.quad_size = 0.5;
        p.alpha = 1.0;
        p.colour = [channel(colour, 16), channel(colour, 8), channel(colour, 0)];
        p.lifetime = (p.quad_size * 12.0 / (p.random.next_float() * 0.8 + 0.2)) as i32;
        p.age_sprite();
        p.has_physics = false;
        p.vel = vel;
        p
    }

    /// `GlowParticle`: thrown as asked (its providers say how), through blocks.
    pub(crate) fn glow(seed: i64, pos: [f64; 3], vel: [f64; 3], set: ParticleType) -> Particle {
        let behaviour = Behaviour::Special(Special::Glow);
        let mut p = Particle::thrown(seed, pos, vel, first(set), behaviour);
        p.friction = 0.96;
        p.speed_up_when_y_motion_is_blocked = true;
        p.quad_size *= 0.75;
        p.has_physics = false;
        p.age_sprite();
        p
    }

    /// `DragonBreathParticle`: purple, drifting as thrown, for one to five seconds.
    pub(crate) fn dragon_breath(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        set: ParticleType,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::DragonBreath { hit_ground: false });
        let mut p = Particle::placed(seed, pos, first(set), behaviour);
        p.friction = 0.96;
        p.vel = vel;
        let r = &mut p.random;
        let red = next_float_between(r, 0.717_647_1, 0.874_509_8);
        let green = next_float_between(r, 0.0, 0.0);
        let blue = next_float_between(r, 0.823_529_4, 0.976_470_6);
        p.colour = [red, green, blue];
        p.quad_size *= 0.75;
        p.lifetime = (20.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p.has_physics = false;
        p.age_sprite();
        p
    }

    /// `DustParticleBase`'s part: thrown at a tenth, `scale` (0.01 to 4) making it
    /// larger and longer-lived.
    fn dust_base(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        scale: f32,
        set: ParticleType,
        behaviour: Behaviour,
    ) -> Particle {
        let mut p = Particle::thrown(seed, pos, vel, first(set), behaviour);
        p.friction = 0.96;
        p.speed_up_when_y_motion_is_blocked = true;
        for v in &mut p.vel {
            *v *= F01;
        }
        p.quad_size *= 0.75 * scale;
        let base = (8.0 / (p.random.next_double() * 0.8 + 0.2)) as i32;
        p.lifetime = (base as f32 * scale).max(1.0) as i32;
        p.age_sprite();
        p
    }

    /// `DustColorTransitionParticle`: dust going from `from` to `to` (0xRRGGBB), both
    /// darkened alike and each channel its own way.
    pub(crate) fn dust_transition(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        [from, to]: [i32; 2],
        scale: f32,
        set: ParticleType,
    ) -> Particle {
        let scale = scale.clamp(0.01, 4.0);
        let behaviour = Behaviour::Special(Special::DustTransition {
            from: [0.0; 3],
            to: [0.0; 3],
        });
        let mut p = Particle::dust_base(seed, pos, vel, scale, set, behaviour);
        let r = &mut p.random;
        let base_factor = r.next_float() * 0.4 + 0.6;
        let mut randomise = |colour: i32| {
            [16, 8, 0]
                .map(|shift| (r.next_float() * 0.2 + 0.8) * channel(colour, shift) * base_factor)
        };
        let (from, to) = (randomise(from), randomise(to));
        p.behaviour = Behaviour::Special(Special::DustTransition { from, to });
        p
    }

    /// `BaseAshSmokeParticle`: thrown each way by `dir` of a throw and `vel` on top,
    /// grey by up to `colour_random`, `scale` times as large and long-lived.
    #[allow(clippy::too_many_arguments)]
    fn ash_smoke(
        seed: i64,
        pos: [f64; 3],
        dir: [f32; 3],
        vel: [f64; 3],
        scale: f32,
        set: ParticleType,
        colour_random: f32,
        max_lifetime: i32,
        gravity: f32,
        has_physics: bool,
        special: Special,
    ) -> Particle {
        let behaviour = Behaviour::Special(special);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], first(set), behaviour);
        p.friction = 0.96;
        p.gravity = gravity;
        p.speed_up_when_y_motion_is_blocked = true;
        for i in 0..3 {
            p.vel[i] *= f64::from(dir[i]);
            p.vel[i] += vel[i];
        }
        let col = p.random.next_float() * colour_random;
        p.colour = [col; 3];
        p.quad_size *= 0.75 * scale;
        let life = f64::from(max_lifetime) / (f64::from(p.random.next_float()) * 0.8 + 0.2)
            * f64::from(scale);
        p.lifetime = (life as i32).max(1);
        p.age_sprite();
        p.has_physics = has_physics;
        p
    }

    /// `DustPlumeParticle`: a puff of pale dust thrown up, through blocks.
    pub(crate) fn dust_plume(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        set: ParticleType,
    ) -> Particle {
        let thrown = [vel[0], vel[1] + f64::from(0.15_f32), vel[2]];
        let dir = [0.7, 0.6, 0.7];
        let mut p = Particle::ash_smoke(
            seed,
            pos,
            dir,
            thrown,
            1.0,
            set,
            0.5,
            7,
            0.5,
            false,
            Special::DustPlume,
        );
        let shift = p.random.next_float() * 0.2;
        // 0xBAB1C2, less the shift.
        p.colour = [
            186.0 / 255.0 - shift,
            177.0 / 255.0 - shift,
            194.0 / 255.0 - shift,
        ];
        p
    }

    /// `SimpleVerticalParticle`: moving as asked, a little up or down on top, for eight
    /// ticks.
    pub(crate) fn vertical(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
        upwards: bool,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Plain);
        let mut p = Particle::thrown(seed, pos, vel, sprite, behaviour);
        p.vel = vel;
        p.gravity = 0.0;
        p.vel[1] += if upwards { 0.03 } else { -0.03 };
        p.quad_size *= p.random.next_float() * 0.6 + 0.5;
        p.lifetime = 8;
        p
    }

    /// `TrialSpawnerDetectionParticle` at `scale` 1.5: rising flames that stand
    /// upright.
    pub(crate) fn detection(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        scale: f32,
        set: ParticleType,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Detection);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], first(set), behaviour);
        p.friction = 0.96;
        p.gravity = -0.1;
        p.speed_up_when_y_motion_is_blocked = true;
        p.vel[0] *= 0.0;
        p.vel[1] *= 0.9;
        p.vel[2] *= 0.0;
        for i in 0..3 {
            p.vel[i] += vel[i];
        }
        p.quad_size *= 0.75 * scale;
        // `Mth.randomBetween(random, 0.5, 1)`.
        let between = p.random.next_float() * (1.0 - 0.5) + 0.5;
        p.lifetime = ((8.0 / between * scale) as i32).max(1);
        p.age_sprite();
        p.has_physics = true;
        p
    }

    /// `SculkChargeParticle` (`scale` 1.5) and `SculkChargePopParticle` (1): thrown,
    /// through blocks.
    pub(crate) fn sculk(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        scale: f32,
        set: ParticleType,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Sculk);
        let mut p = Particle::thrown(seed, pos, vel, first(set), behaviour);
        p.friction = 0.96;
        p.scale(scale);
        p.has_physics = false;
        p.age_sprite();
        p
    }

    /// `ShriekParticle`: a ring 0.85 across that rises a tenth of a block a tick, for 30
    /// ticks once `delay` ticks are over.
    pub(crate) fn shriek(seed: i64, pos: [f64; 3], delay: i32, sprite: Sprite) -> Particle {
        let behaviour = Behaviour::Special(Special::Shriek { delay });
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, behaviour);
        p.quad_size = 0.85;
        p.lifetime = 30;
        p.gravity = 0.0;
        p.vel = [0.0, 0.1, 0.0];
        p.alpha = 1.0;
        p
    }

    /// `SonicBoomParticle`: a `HugeExplosionParticle` 1.5 across, for 16 ticks.
    pub(crate) fn sonic_boom(seed: i64, pos: [f64; 3], size: f64, set: ParticleType) -> Particle {
        let mut p = Particle::explosion(seed, pos, size, set);
        p.lifetime = 16;
        p.quad_size = 1.5;
        p.age_sprite();
        p
    }

    /// `GustParticle`: still, a block across (`scale` of it), through its pictures in 12
    /// to 15 ticks, in full light.
    pub(crate) fn gust(
        seed: i64,
        pos: [f64; 3],
        scale: Option<f32>,
        set: ParticleType,
    ) -> Particle {
        let mut p = Particle::placed(seed, pos, first(set), Behaviour::Still);
        p.age_sprite();
        p.lifetime = 12 + p.random.next_int(4);
        p.quad_size = 1.0;
        p.set_size(1.0, 1.0);
        if let Some(scale) = scale {
            p.scale(scale);
        }
        p
    }

    /// `VibrationSignalParticle`: flies to `target` (found where it is now by
    /// `target_at`) in `arrival` ticks, turned towards it.
    pub(crate) fn vibration(
        seed: i64,
        pos: [f64; 3],
        target: PositionSource,
        arrival: i32,
        sprite: Sprite,
        world: &World<'_>,
    ) -> Particle {
        let special = Special::Vibration {
            target,
            seen: None,
            rot: [0.0; 2],
            pitch: [0.0; 2],
        };
        let behaviour = Behaviour::Special(special);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, behaviour);
        p.quad_size = 0.3;
        p.lifetime = arrival;
        let (destination, seen) = target_at(world, target, None);
        let (mut rot, mut pitch) = ([0.0; 2], [0.0; 2]);
        if let Some(d) = destination {
            let (r, t) = facing_away_from(pos, d);
            rot = [r; 2];
            pitch = [t; 2];
        }
        p.behaviour = Behaviour::Special(Special::Vibration {
            target,
            seen,
            rot,
            pitch,
        });
        p.alpha = 1.0;
        p
    }

    /// `TrailParticle`: thrown, of `colour` (0xRRGGBB) each channel scaled by 0.875 to
    /// 1.125, flying to `target` in `duration` ticks.
    pub(crate) fn trail(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        target: [f64; 3],
        colour: i32,
        sprite: Sprite,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Trail { target });
        let mut p = Particle::thrown(seed, pos, vel, sprite, behaviour);
        let r = &mut p.random;
        let scales = [
            0.875 + r.next_float() * 0.25,
            0.875 + r.next_float() * 0.25,
            0.875 + r.next_float() * 0.25,
        ];
        // `ARGB.scaleRGB`: each channel times its scale, cut to a whole number.
        for (i, shift) in [16, 8, 0].into_iter().enumerate() {
            let scaled = (((colour >> shift) & 0xFF) as f32 * scales[i]) as i32;
            p.colour[i] = scaled.clamp(0, 255) as f32 / 255.0;
        }
        p.quad_size = 0.26;
        p
    }

    /// `BlockMarker`: the block's picture, still, for four seconds.
    pub(crate) fn block_marker(seed: i64, pos: [f64; 3], state: u32) -> Particle {
        let sprite = Sprite::BlockWhole { state };
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::Special(Special::Marker));
        p.gravity = 0.0;
        p.lifetime = 80;
        p.has_physics = false;
        p
    }

    /// `FireworkParticles.SparkParticle` (its provider's alpha, 0.99): a spark falling at
    /// a tenth of gravity for 48 to 59 ticks.
    pub(crate) fn spark(seed: i64, pos: [f64; 3], vel: [f64; 3]) -> Particle {
        let behaviour = Behaviour::Special(Special::Spark {
            trail: false,
            twinkle: false,
            fade: None,
        });
        let mut p = Particle::placed(seed, pos, first(ParticleType::Firework), behaviour);
        // `SimpleAnimatedParticle`.
        p.friction = 0.91;
        p.gravity = 0.1;
        p.vel = vel;
        p.quad_size *= 0.75;
        p.lifetime = 48 + p.random.next_int(12);
        p.age_sprite();
        p.alpha = 0.99;
        p
    }

    /// `FireworkParticles.OverlayParticle` (flash): four ticks, of `colour`
    /// (0xAARRGGBB).
    pub(crate) fn firework_flash(
        seed: i64,
        pos: [f64; 3],
        colour: i32,
        sprite: Sprite,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Flash);
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.lifetime = 4;
        p.colour = [channel(colour, 16), channel(colour, 8), channel(colour, 0)];
        p.alpha = channel(colour, 24);
        p
    }

    /// `BubbleParticle` and `BubbleColumnUpParticle` (`life`: 8 or 40): a small bubble
    /// moving a fifth as asked, and a little any way.
    fn bubble_like(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
        special: Special,
        life: f64,
    ) -> Particle {
        let mut p = Particle::placed(seed, pos, sprite, Behaviour::Special(special));
        if special == Special::BubbleColumnUp {
            p.gravity = -0.125;
            p.friction = 0.85;
        }
        p.set_size(0.02, 0.02);
        p.quad_size *= p.random.next_float() * 0.6 + 0.2;
        for (i, v) in vel.iter().enumerate() {
            let jitter = (p.random.next_float() * 2.0 - 1.0) * 0.02;
            p.vel[i] = v * F02 + f64::from(jitter);
        }
        p.lifetime = (life / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p
    }

    /// `BubbleParticle`.
    pub(crate) fn bubble(seed: i64, pos: [f64; 3], vel: [f64; 3], sprite: Sprite) -> Particle {
        Particle::bubble_like(seed, pos, vel, sprite, Special::Bubble, 8.0)
    }

    /// `BubbleColumnUpParticle`: rising.
    pub(crate) fn bubble_column_up(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        sprite: Sprite,
    ) -> Particle {
        Particle::bubble_like(seed, pos, vel, sprite, Special::BubbleColumnUp, 40.0)
    }

    /// `BubblePopParticle`: four ticks moving as asked, through its pictures.
    pub(crate) fn bubble_pop(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        set: ParticleType,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::BubblePop);
        let mut p = Particle::placed(seed, pos, first(set), behaviour);
        p.lifetime = 4;
        p.gravity = 0.008;
        p.vel = vel;
        p.age_sprite();
        p
    }

    /// `WaterCurrentDownParticle`: sinking in circles for 30 to 89 ticks.
    pub(crate) fn current_down(seed: i64, pos: [f64; 3], sprite: Sprite) -> Particle {
        let behaviour = Behaviour::Special(Special::CurrentDown { angle: 0.0 });
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.lifetime = (p.random.next_float() * 60.0) as i32 + 30;
        p.has_physics = false;
        p.vel = [0.0, -0.05, 0.0];
        p.set_size(0.02, 0.02);
        p.quad_size *= p.random.next_float() * 0.6 + 0.2;
        p.gravity = 0.002;
        p
    }

    /// `WakeParticle` (fishing): moving as asked.
    pub(crate) fn wake(seed: i64, pos: [f64; 3], vel: [f64; 3], set: ParticleType) -> Particle {
        let behaviour = Behaviour::Special(Special::Wake);
        let mut p = Particle::thrown(seed, pos, [0.0; 3], first(set), behaviour);
        p.vel[0] *= F03;
        p.vel[1] = f64::from(p.random.next_float() * 0.2 + 0.1);
        p.vel[2] *= F03;
        p.set_size(0.01, 0.01);
        p.lifetime = (8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p.age_sprite();
        p.gravity = 0.0;
        p.vel = vel;
        p
    }

    /// `WaterDropParticle` (rain): a drop thrown up that falls, ending on what it lands
    /// on.
    pub(crate) fn rain(seed: i64, pos: [f64; 3], sprite: Sprite) -> Particle {
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Drop);
        p.vel[0] *= F03;
        p.vel[1] = f64::from(p.random.next_float() * 0.2 + 0.1);
        p.vel[2] *= F03;
        p.set_size(0.01, 0.01);
        p.gravity = 0.06;
        p.lifetime = (8.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32;
        p
    }

    /// `SnowflakeParticle` (its provider's colour): drifting down as asked.
    pub(crate) fn snowflake(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        set: ParticleType,
    ) -> Particle {
        let behaviour = Behaviour::Special(Special::Snowflake);
        let mut p = Particle::placed(seed, pos, first(set), behaviour);
        p.gravity = 0.225;
        p.friction = 1.0;
        for (i, v) in vel.iter().enumerate() {
            p.vel[i] = v + f64::from((p.random.next_float() * 2.0 - 1.0) * 0.05);
        }
        let (a, b) = (p.random.next_float(), p.random.next_float());
        p.quad_size = 0.1 * (a * b * 1.0 + 1.0);
        p.lifetime = (16.0 / (f64::from(p.random.next_float()) * 0.8 + 0.2)) as i32 + 2;
        p.age_sprite();
        p.colour = [0.923, 0.964, 0.999];
        p
    }

    /// `SulfurBubbleParticle`: moving a fifth as asked across (its provider passes the
    /// asked y speed as the z one), rising three blocks.
    pub(crate) fn sulfur_bubble(
        seed: i64,
        pos: [f64; 3],
        across: [f64; 2],
        sprite: Sprite,
    ) -> Particle {
        let bubble = SulfurBubble {
            y_start: 0.0,
            y_end: 0.0,
            size_start: 0.0,
            y_prev: 0.0,
        };
        let behaviour = Behaviour::Special(Special::SulfurBubble(bubble));
        let mut p = Particle::placed(seed, pos, sprite, behaviour);
        p.gravity = -0.04;
        p.friction = 0.85;
        p.set_size(0.02, 0.02);
        p.vel[0] = across[0] * F02 + f64::from((p.random.next_float() * 2.0 - 1.0) * 0.02);
        p.vel[2] = across[1] * F02 + f64::from((p.random.next_float() * 2.0 - 1.0) * 0.02);
        let size_start = 0.02 + 0.02 * p.random.next_float();
        p.quad_size = size_start;
        p.lifetime = i32::MAX;
        let bubble = SulfurBubble {
            y_start: p.old[1],
            y_end: p.old[1] + 4.0 - 1.0,
            size_start,
            y_prev: pos[1],
        };
        p.behaviour = Behaviour::Special(Special::SulfurBubble(bubble));
        p
    }

    /// `NoxiousGasParticle`: a white cloud three times a smoke's size that rises slowly
    /// and fades out over its second half.
    pub(crate) fn noxious_gas(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        set: ParticleType,
    ) -> Particle {
        let scale = 3.0;
        let special = Special::NoxiousGas { fade_start: 0.0 };
        let dir = [0.1; 3];
        let mut p = Particle::ash_smoke(
            seed, pos, dir, vel, scale, set, 0.3, 5, -0.02, true, special,
        );
        p.colour = [1.0; 3];
        let life = 6.0 / (f64::from(p.random.next_float()) * 0.5 + 0.5) * f64::from(scale);
        p.lifetime = life as i32;
        let fade_start = p.lifetime as f32 / 2.0;
        p.behaviour = Behaviour::Special(Special::NoxiousGas { fade_start });
        p
    }

    /// `GeyserBaseParticle`: white, thrown out by the burst's impulse, larger the more
    /// water is above the geyser; `level_random` (`level.getRandom()`) draws how long
    /// it lives.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn geyser_base(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        water_blocks: i32,
        burst_impulse_base: f32,
        set: ParticleType,
        level_random: &mut LegacyRandom,
    ) -> Particle {
        let impulse = burst_impulse_base + 0.25 * water_blocks as f32;
        let size = 3.0 + 0.125 * water_blocks as f32;
        let dir = [impulse; 3];
        let mut p = Particle::ash_smoke(
            seed,
            pos,
            dir,
            vel,
            size,
            set,
            0.0,
            0,
            0.0,
            true,
            Special::GeyserBase,
        );
        p.friction = 0.725;
        p.colour = [1.0; 3];
        p.vel[1] = p.vel[1].abs();
        let factor = 0.8 + 0.2 * level_random.next_float();
        p.lifetime = (25.0 * factor) as i32;
        p
    }

    /// `GeyserPlumeParticle`: shot up five blocks for each block of water above the
    /// geyser, spraying out as it rises.
    pub(crate) fn geyser_plume(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        water_blocks: i32,
        set: ParticleType,
        level_random: &mut LegacyRandom,
    ) -> Particle {
        let plume = Plume {
            start_y: 0.0,
            max_y: 0.0,
            initial_propulsion: 0.0,
            spray: [0.0; 2],
            min_size: 0.0,
            max_size: 0.0,
            done: false,
        };
        let behaviour = Behaviour::Special(Special::GeyserPlume(plume));
        let mut p = Particle::thrown(seed, pos, vel, first(set), behaviour);
        let height = 5 * water_blocks.max(1);
        p.has_physics = true;
        p.speed_up_when_y_motion_is_blocked = true;
        p.lifetime = height * 5;
        p.vel[1] = 0.0;
        let start_y = pos[1];
        let max_y = start_y + f64::from(height) - 1.0;
        let spray_x = (level_random.next_float() - 0.5) * 0.2;
        let spray_z = (level_random.next_float() - 0.5) * 0.2;
        p.friction = 1.0;
        let first_push = if water_blocks == 1 { 1.5 } else { 1.0 };
        let initial_propulsion = first_push * height as f32 * 1.45;
        p.gravity = -initial_propulsion;
        let randomised = p.quad_size * 0.75;
        let min_size = randomised * (2.0 + height as f32 / 8.0);
        let max_size = randomised * (3.0 + height as f32 / 8.0);
        p.quad_size = min_size;
        p.age_sprite();
        p.behaviour = Behaviour::Special(Special::GeyserPlume(Plume {
            start_y,
            max_y,
            initial_propulsion,
            spray: [spray_x, spray_z],
            min_size,
            max_size,
            done: false,
        }));
        p
    }

    /// `BreakingItemParticle` of a kind's first picture (sulfur cube goo): a piece of it
    /// that falls.
    pub(crate) fn sheet_piece(seed: i64, pos: [f64; 3], set: ParticleType) -> Particle {
        let sprite = Sprite::SheetPiece {
            set,
            piece: [0.0; 2],
        };
        let mut p = Particle::thrown(seed, pos, [0.0; 3], sprite, Behaviour::Piece);
        p.gravity = 1.0;
        p.quad_size /= 2.0;
        let piece = [p.random.next_float() * 3.0, p.random.next_float() * 3.0];
        p.sprite = Sprite::SheetPiece { set, piece };
        p
    }
}

/// Where a vibration's target is (`PositionSource.getPosition`): a block's middle, or
/// `y_offset` above an entity's feet. An entity once found is kept where it was last
/// seen (vanilla keeps the entity itself), so a vibration goes on to where it left.
fn target_at(
    world: &World<'_>,
    target: PositionSource,
    seen: Option<[f64; 3]>,
) -> (Option<[f64; 3]>, Option<[f64; 3]>) {
    match target {
        PositionSource::Block(b) => (Some(centre(b)), None),
        PositionSource::Entity { id, y_offset } => {
            let now = (world.entity_position)(id).or(seen);
            let at = now.map(|p| [p[0], p[1] + f64::from(y_offset), p[2]]);
            (at, now)
        }
    }
}

/// The yaw and pitch (`Mth.atan2`) that face from `d` back to `pos`.
fn facing_away_from(pos: [f64; 3], d: [f64; 3]) -> (f32, f32) {
    let (dx, dy, dz) = (pos[0] - d[0], pos[1] - d[1], pos[2] - d[2]);
    let rot = mth::atan2(dx, dz) as f32;
    let pitch = mth::atan2(dy, (dx * dx + dz * dz).sqrt()) as f32;
    (rot, pitch)
}

/// `SimpleAnimatedParticle.tick`'s fade: over its second half the alpha falls from
/// one.
fn faded(age: i32, lifetime: i32) -> f32 {
    let half = lifetime / 2;
    1.0 - (age as f32 - half as f32) / lifetime as f32
}

/// The ticks, size, colour, light and squares of this group's kinds.
impl Particle {
    /// One tick of a kind of this group; what it makes goes to `spawn`.
    pub(super) fn tick_special(&mut self, s: Special, world: &World<'_>, spawn: &mut Vec<Spawned>) {
        let env = world.env.as_ref();
        let mut s = s;
        match &mut s {
            Special::Ink => {
                // `SimpleAnimatedParticle.tick`, then the ink's own.
                self.base_tick(env);
                self.age_sprite();
                if self.age > self.lifetime / 2 {
                    self.alpha = faded(self.age, self.lifetime);
                }
                if !self.removed {
                    self.age_sprite();
                    if self.age > self.lifetime / 2 {
                        self.alpha = faded(self.age, self.lifetime);
                    }
                    if is_air(world, self.pos.map(mth::floor)) {
                        self.vel[1] -= f64::from(0.0074_f32);
                    }
                }
            }
            Special::Glow
            | Special::DustTransition { .. }
            | Special::Detection
            | Special::Sculk
            | Special::GeyserBase => {
                self.base_tick(env);
                self.age_sprite();
            }
            Special::DragonBreath { hit_ground } => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                } else {
                    self.age_sprite();
                    if self.on_ground {
                        self.vel[1] = 0.0;
                        *hit_ground = true;
                    }
                    if *hit_ground {
                        self.vel[1] += 0.002;
                    }
                    self.move_by(env, self.vel);
                    if self.pos[1] == self.old[1] {
                        self.vel[0] *= 1.1;
                        self.vel[2] *= 1.1;
                    }
                    let friction = f64::from(self.friction);
                    self.vel[0] *= friction;
                    self.vel[2] *= friction;
                    if *hit_ground {
                        self.vel[1] *= friction;
                    }
                }
            }
            Special::DustPlume => {
                self.gravity *= 0.88;
                self.friction *= 0.92;
                self.base_tick(env);
                self.age_sprite();
            }
            Special::Plain | Special::Marker | Special::Flash => self.base_tick(env),
            Special::Shriek { delay } => {
                if *delay > 0 {
                    *delay -= 1;
                } else {
                    self.base_tick(env);
                }
            }
            Special::Vibration {
                target,
                seen,
                rot,
                pitch,
            } => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                } else {
                    let (destination, now_seen) = target_at(world, *target, *seen);
                    *seen = now_seen;
                    match destination {
                        None => self.removed = true,
                        Some(d) => {
                            let left = self.lifetime - self.age;
                            let alpha = 1.0 / f64::from(left);
                            for i in 0..3 {
                                self.pos[i] = mth::lerp_f64(alpha, self.pos[i], d[i]);
                            }
                            let (r, t) = facing_away_from(self.pos, d);
                            *rot = [rot[1], r];
                            *pitch = [pitch[1], t];
                        }
                    }
                }
            }
            Special::Trail { target } => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                } else {
                    let left = self.lifetime - self.age;
                    let alpha = 1.0 / f64::from(left);
                    for i in 0..3 {
                        self.pos[i] = mth::lerp_f64(alpha, self.pos[i], target[i]);
                    }
                }
            }
            Special::Spark {
                trail,
                twinkle,
                fade,
            } => {
                self.base_tick(env);
                self.age_sprite();
                if self.age > self.lifetime / 2 {
                    self.alpha = faded(self.age, self.lifetime);
                    if let Some(fade) = fade {
                        for (c, f) in self.colour.iter_mut().zip(fade) {
                            *c += (*f - *c) * 0.2;
                        }
                    }
                }
                if *trail && self.age < self.lifetime / 2 && (self.age + self.lifetime) % 2 == 0 {
                    spawn.push(Spawned::Seeded(Seeded::TrailSpark {
                        pos: self.pos,
                        colour: self.colour,
                        twinkle: *twinkle,
                    }));
                }
            }
            Special::Bubble => {
                self.old = self.pos;
                let left = self.lifetime;
                self.lifetime -= 1;
                if left <= 0 {
                    self.removed = true;
                } else {
                    self.vel[1] += 0.002;
                    self.move_by(env, self.vel);
                    for v in &mut self.vel {
                        *v *= f64::from(0.85_f32);
                    }
                    if !in_water(world, self.pos) {
                        self.removed = true;
                    }
                }
            }
            Special::BubblePop => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                } else {
                    self.vel[1] -= f64::from(self.gravity);
                    self.move_by(env, self.vel);
                    self.age_sprite();
                }
            }
            Special::BubbleColumnUp => {
                self.base_tick(env);
                if !self.removed && !in_water(world, self.pos) {
                    self.removed = true;
                }
            }
            Special::CurrentDown { angle } => {
                self.old = self.pos;
                let age = self.age;
                self.age += 1;
                if age >= self.lifetime {
                    self.removed = true;
                } else {
                    self.vel[0] += f64::from(0.6 * mth::cos(f64::from(*angle)));
                    self.vel[2] += f64::from(0.6 * mth::sin(f64::from(*angle)));
                    self.vel[0] *= 0.07;
                    self.vel[2] *= 0.07;
                    self.move_by(env, self.vel);
                    if !in_water(world, self.pos) || self.on_ground {
                        self.removed = true;
                    }
                    *angle += 0.08;
                }
            }
            Special::Wake => {
                self.old = self.pos;
                let life = 60 - self.lifetime;
                let left = self.lifetime;
                self.lifetime -= 1;
                if left <= 0 {
                    self.removed = true;
                } else {
                    self.vel[1] -= f64::from(self.gravity);
                    self.move_by(env, self.vel);
                    for v in &mut self.vel {
                        *v *= F098;
                    }
                    let size = life as f32 * 0.001;
                    self.set_size(size, size);
                    if let Sprite::Sheet { pick, .. } = &mut self.sprite {
                        *pick = Pick::Aged {
                            age: life % 4,
                            lifetime: 4,
                        };
                    }
                }
            }
            Special::Snowflake => {
                self.base_tick(env);
                self.age_sprite();
                self.vel[0] *= f64::from(0.95_f32);
                self.vel[1] *= f64::from(0.9_f32);
                self.vel[2] *= f64::from(0.95_f32);
            }
            Special::SulfurBubble(b) => {
                self.base_tick(env);
                let block = self.pos.map(mth::floor);
                if !self.removed && fluid_at(world, block).fluid != Fluid::Water {
                    self.removed = true;
                }
                if !self.removed && self.pos[1] >= b.y_end {
                    self.removed = true;
                }
                if !self.removed && self.pos[1] <= b.y_prev {
                    self.removed = true;
                }
                // Each a random float, then a random sign.
                let wiggle = |r: &mut LegacyRandom| {
                    let f = r.next_float() * 0.003;
                    let sign = if next_boolean(r) { 1.0 } else { -1.0 };
                    f64::from(f * sign) * 0.5
                };
                self.vel[0] += wiggle(&mut self.random);
                self.vel[2] += wiggle(&mut self.random);
                self.move_by(env, [self.vel[0], 0.0, self.vel[2]]);
                let progress = ((self.pos[1] - b.y_start) / (b.y_end - b.y_start)) as f32;
                self.quad_size = b.size_start + progress * (0.15 - b.size_start);
                b.y_prev = self.pos[1];
            }
            Special::NoxiousGas { fade_start } => {
                self.base_tick(env);
                self.age_sprite();
                if self.age as f32 > *fade_start {
                    let since = self.age as f32 - *fade_start;
                    self.alpha = (self.lifetime as f32 - since) / self.lifetime as f32;
                }
            }
            Special::GeyserPlume(plume) => {
                self.base_tick(env);
                let over = self.vel[1] < 0.0 || self.pos[1] > plume.max_y;
                if !plume.done && (over || self.pos[1] == self.old[1]) {
                    self.lifetime = self.lifetime.min(self.age + 5);
                    self.friction = 0.0;
                    plume.done = true;
                }
                let linear =
                    ((self.pos[1] - plume.start_y) / (plume.max_y - plume.start_y)).clamp(0.0, 1.0);
                let exponential = mth::java_pow(linear, 3.0);
                self.gravity = plume.initial_propulsion * exponential as f32 * 0.12;
                self.vel[0] = linear * f64::from(plume.spray[0]);
                self.vel[2] = linear * f64::from(plume.spray[1]);
                self.age_sprite();
                let grown = (linear * f64::from(plume.max_size - plume.min_size)) as f32;
                self.quad_size = plume.min_size + grown;
            }
        }
        // What the tick changed of the kind's own state.
        if let Behaviour::Special(_) = self.behaviour {
            self.behaviour = Behaviour::Special(s);
        }
    }

    /// The kind's `getQuadSize(partial)` (but for the growth of the kinds that grow).
    pub(super) fn special_size_at(&self, s: Special, partial: f32) -> f32 {
        match s {
            Special::Shriek { .. } => {
                let grown = (self.age as f32 + partial) / self.lifetime as f32 * 0.75;
                self.quad_size * grown.clamp(0.0, 1.0)
            }
            Special::Marker => 0.5,
            Special::Flash => {
                let turn = (self.age as f32 + partial - 1.0) * 0.25 * std::f32::consts::PI;
                7.1 * mth::sin(f64::from(turn))
            }
            _ => self.quad_size,
        }
    }

    /// Red, green, blue and alpha as the kind's `extract` leaves them `partial` of the
    /// way into the tick.
    pub(super) fn special_colour_at(&self, s: Special, partial: f32) -> [f32; 4] {
        let [r, g, b] = self.colour;
        match s {
            // `lerpColors`: (to - from) * a + from.
            Special::DustTransition { from, to } => {
                let a = (self.age as f32 + partial) / (self.lifetime as f32 + 1.0);
                let c = |i: usize| (to[i] - from[i]) * a + from[i];
                [c(0), c(1), c(2), self.alpha]
            }
            Special::Flash => {
                let alpha = 0.6 - (self.age as f32 + partial - 1.0) * 0.25 * 0.5;
                [r, g, b, alpha]
            }
            Special::Shriek { delay } if delay <= 0 => {
                let through = (self.age as f32 + partial) / self.lifetime as f32;
                [r, g, b, 1.0 - through.clamp(0.0, 1.0)]
            }
            _ => [r, g, b, self.alpha],
        }
    }

    /// The kind's `getLightCoords(partial)` from the level's light where it is.
    pub(super) fn special_light_at(&self, s: Special, level: u32, partial: f32) -> u32 {
        match s {
            // `LightCoordsUtil.addSmoothBlockEmission`: block light up by the share of
            // its life gone.
            Special::Glow => {
                let share = ((self.age as f32 + partial) / self.lifetime as f32).clamp(0.0, 1.0);
                let emitted = (share * 240.0) as u32;
                let block = ((level & 0xFF) + emitted).min(240);
                block | (level >> 16 & 0xFF) << 16
            }
            Special::Detection
            | Special::Sculk
            | Special::Shriek { .. }
            | Special::Vibration { .. } => lit_as_block(level),
            _ => level,
        }
    }

    /// How the kind's square faces.
    pub(super) fn special_facing(&self, s: Special) -> Facing {
        let roll = [self.o_roll, self.roll];
        match s {
            Special::Detection => Facing::Upright { roll },
            _ => Facing::Camera { roll },
        }
    }

    /// The squares the kind's `extract` draws: none for a twinkling spark between its
    /// flashes or a shriek still waiting; two for a shriek's rings and a vibration's
    /// sides.
    pub(super) fn special_records(
        &self,
        s: Special,
        world: &World<'_>,
        out: &mut Vec<ParticleRecord>,
    ) {
        match s {
            Special::Spark { twinkle, .. } => {
                let lit = self.age < self.lifetime / 3 || (self.age + self.lifetime) / 3 % 2 == 0;
                if !twinkle || lit {
                    out.push(self.record(world));
                }
            }
            Special::Shriek { delay } => {
                if delay <= 0 {
                    for rotation in shriek_rotations() {
                        let mut r = self.record(world);
                        r.facing = Facing::Fixed {
                            rotation: [rotation; 2],
                        };
                        out.push(r);
                    }
                }
            }
            Special::Vibration { .. } => {
                let [a, b] = [0.0, 1.0].map(|partial| self.vibration_rotations(s, partial));
                for i in 0..2 {
                    let mut r = self.record(world);
                    r.facing = Facing::Fixed {
                        rotation: [a[i], b[i]],
                    };
                    out.push(r);
                }
            }
            _ => out.push(self.record(world)),
        }
    }

    /// `VibrationSignalParticle.extract`'s two rotations `partial` of the way into the
    /// tick: turned to face where it flies, swaying, and the same from the back.
    pub(super) fn vibration_rotations(&self, s: Special, partial: f32) -> [Quat; 2] {
        let Special::Vibration { rot, pitch, .. } = s else {
            return [[0.0, 0.0, 0.0, 1.0]; 2];
        };
        let sway_angle = (self.age as f32 + partial - std::f32::consts::TAU) * 0.05;
        let sway = mth::sin(f64::from(sway_angle)) * 2.0;
        let rot = mth::lerp(partial, rot[0], rot[1]);
        let pitch = mth::lerp(partial, pitch[0], pitch[1]) + std::f32::consts::FRAC_PI_2;
        let front = quat_mul(quat_mul(rot_y(rot), rot_x(-pitch)), rot_y(sway));
        let back = quat_mul(
            quat_mul(rot_y(-std::f32::consts::PI + rot), rot_x(pitch)),
            rot_y(sway),
        );
        [front, back]
    }
}

/// A particle a tick makes itself (`new ...` and `engine.add`), to be made once the
/// engine has drawn its generator's seed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Seeded {
    /// A firework spark's trail (`SparkParticle.tick`): a spark where it is, still, of
    /// its colour, half its life already gone. (Vanilla copies the spark's own fade
    /// fields, which `setFadeColor` never sets: a trail never fades.)
    TrailSpark {
        pos: [f64; 3],
        colour: [f32; 3],
        twinkle: bool,
    },
}

impl Seeded {
    pub(crate) fn make(self, seed: i64) -> Particle {
        match self {
            Seeded::TrailSpark {
                pos,
                colour,
                twinkle,
            } => {
                let mut p = Particle::spark(seed, pos, [0.0; 3]);
                p.colour = colour;
                p.age = p.lifetime / 2;
                p.behaviour = Behaviour::Special(Special::Spark {
                    trail: false,
                    twinkle,
                    fade: None,
                });
                p
            }
        }
    }
}

/// A firework's sound (`playLocalSound` at the starter, ambient, volume 20, delayed by
/// its distance).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FireworkSound {
    pub event: &'static str,
    pub position: [f64; 3],
    pub pitch: f32,
}

/// The sounds kept for the session at most, should it not take them.
const MAX_SOUNDS: usize = 64;

/// What every particle that is never drawn keeps of `Particle`: where it is, its own
/// generator, its age.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unseen {
    pos: [f64; 3],
    random: LegacyRandom,
    age: i32,
    lifetime: i32,
    removed: bool,
}

impl Unseen {
    /// `Particle(level, x, y, z)`, or (`thrown`) the constructor that also throws it:
    /// the draws its generator has made by then (a lifetime; and a throw).
    fn new(seed: i64, pos: [f64; 3], thrown: bool) -> Unseen {
        let mut random = LegacyRandom::new(seed);
        let lifetime = (4.0_f32 / (random.next_float() * 0.9 + 0.1)) as i32;
        if thrown {
            for _ in 0..5 {
                random.next_float();
            }
        }
        Unseen {
            pos,
            random,
            age: 0,
            lifetime,
            removed: false,
        }
    }

    /// `Particle.tick` of one that doesn't move: older by one, gone past its lifetime.
    fn tick(&mut self) {
        let age = self.age;
        self.age += 1;
        if age >= self.lifetime {
            self.removed = true;
        }
    }
}

/// The particles of this group that are never drawn (`NoRenderParticle`s): they make
/// others while they live.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SpecialSeed {
    /// `GustSeedParticle`: three gusts every `delay + 1` ticks, up to `scale` away.
    Gust {
        unseen: Unseen,
        scale: f64,
        delay: i32,
    },
    /// `NoxiousGasCloudParticle`: a noxious gas over the water around it every other
    /// tick for a second.
    NoxiousCloud(Unseen),
    /// `GeyserEruptionParticle`: a second of a geyser's base, plume and poofs.
    Geyser {
        unseen: Unseen,
        vel: [f64; 3],
        water_blocks: i32,
    },
    /// `FireworkParticles.Starter`.
    Fireworks(Box<Starter>),
}

impl SpecialSeed {
    fn gust(seed: i64, pos: [f64; 3], scale: f64, lifetime: i32, delay: i32) -> SpecialSeed {
        let mut unseen = Unseen::new(seed, pos, true);
        unseen.lifetime = lifetime;
        SpecialSeed::Gust {
            unseen,
            scale,
            delay,
        }
    }

    pub(crate) fn removed(&self) -> bool {
        match self {
            SpecialSeed::Gust { unseen, .. }
            | SpecialSeed::NoxiousCloud(unseen)
            | SpecialSeed::Geyser { unseen, .. } => unseen.removed,
            SpecialSeed::Fireworks(starter) => starter.unseen.removed,
        }
    }

    /// Its tick: what it makes it asks the engine for at once, as vanilla's do.
    pub(crate) fn tick(&mut self, engine: &mut ParticleEngine, world: &World<'_>) {
        match self {
            SpecialSeed::Gust {
                unseen,
                scale,
                delay,
            } => {
                if unseen.age % (*delay + 1) == 0 {
                    let gust = Options::simple(ParticleType::Gust);
                    let size = f64::from(unseen.age as f32 / unseen.lifetime as f32);
                    for _ in 0..3 {
                        let r = &mut unseen.random;
                        let mut spread = |c: f64| {
                            let (a, b) = (r.next_double(), r.next_double());
                            c + (a - b) * *scale
                        };
                        let at = [
                            spread(unseen.pos[0]),
                            spread(unseen.pos[1]),
                            spread(unseen.pos[2]),
                        ];
                        engine.add(world, &gust, at, [size, 0.0, 0.0]);
                    }
                }
                let age = unseen.age;
                unseen.age += 1;
                if age == unseen.lifetime {
                    unseen.removed = true;
                }
            }
            SpecialSeed::NoxiousCloud(unseen) => {
                unseen.tick();
                if unseen.age % 2 == 0 {
                    let source = unseen.pos.map(mth::floor);
                    let at = noxious_spot(&mut engine.level_random, source);
                    if reached_by_noxious_gas(world, source, at) {
                        let gas = Options::simple(ParticleType::NoxiousGas);
                        engine.add_with(world, &gas, false, true, at, [0.0; 3]);
                    }
                }
            }
            SpecialSeed::Geyser {
                unseen,
                vel,
                water_blocks,
            } => {
                unseen.tick();
                let (pos, vel, water_blocks) = (unseen.pos, *vel, *water_blocks);
                let base = |kind, burst_impulse_base| Options {
                    kind,
                    data: ParticleData::GeyserBase {
                        water_blocks,
                        burst_impulse_base,
                    },
                };
                if unseen.age % 2 == 0 {
                    for _ in 0..2 {
                        engine.add(world, &base(ParticleType::GeyserBase, 1.5), pos, vel);
                    }
                }
                let plume = Options {
                    kind: ParticleType::GeyserPlume,
                    data: ParticleData::Geyser { water_blocks },
                };
                for _ in 0..water_blocks + 2 {
                    engine.add(world, &plume, pos, vel);
                }
                if unseen.age % 10 == 0 {
                    for _ in 0..20 {
                        engine.add(world, &base(ParticleType::GeyserPoof, 2.0), pos, vel);
                    }
                }
            }
            SpecialSeed::Fireworks(starter) => starter.tick(engine, world),
        }
    }
}

/// `NoxiousGasCloudParticle.pickRandomParticleSpawnPoint`: up to three blocks out across
/// from the block's middle, a quarter of a block lower (by the level's generator).
fn noxious_spot(r: &mut LegacyRandom, source: [i32; 3]) -> [f64; 3] {
    let x = f64::from(r.next_float() - 0.5);
    let z = f64::from(r.next_float() - 0.5);
    // `Vec3.normalize`.
    let length = (x * x + z * z).sqrt();
    let (x, z) = if length < 1.0e-5_f32 as f64 {
        (0.0, 0.0)
    } else {
        (x / length, z / length)
    };
    let distance = f64::from(r.next_float() * 3.0);
    let c = centre(source);
    [
        c[0] + x * distance,
        c[1] + 0.0 * distance - 0.25,
        c[2] + z * distance,
    ]
}

/// `PotentSulfurBlockEntity.isGeyserPassableBlock`: air, water, or a block with no
/// collision shape.
fn geyser_passable(world: &World<'_>, b: [i32; 3]) -> bool {
    let Some(env) = &world.env else {
        return false;
    };
    let state = env.state(b);
    if env.blocks.is_air(state) || env.blocks.name(state) == "minecraft:water" {
        return true;
    }
    env.blocks.collision(state, b).is_none()
}

/// `PotentSulfurBlockEntity.canBeReachedByNoxiousGas`: `at` is in a passable block
/// within three blocks of the source's middle, over still water that the source's
/// water below can see.
fn reached_by_noxious_gas(world: &World<'_>, source: [i32; 3], at: [f64; 3]) -> bool {
    let Some(env) = &world.env else {
        return false;
    };
    if !geyser_passable(world, at.map(mth::floor)) {
        return false;
    }
    let c = centre(source);
    let d = [at[0] - c[0], at[1] - c[1], at[2] - c[2]];
    if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > 9.0 {
        return false;
    }
    let below_source = centre([source[0], source[1] - 1, source[2]]);
    let below = [at[0], at[1] - 1.0, at[2]];
    let water = fluid_at(world, below.map(mth::floor)).fluid == Fluid::Water;
    water && crate::pick::clip_collider(env, below_source, below).miss
}

/// `FireworkParticles.Starter`: a rocket's explosions, one every other tick, each a
/// shape of sparks and a flash; and their sounds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Starter {
    unseen: Unseen,
    vel: [f64; 3],
    bursts: Vec<FireworkBurst>,
    play_sound: bool,
    life: i32,
    twinkle_delay: bool,
}

impl Starter {
    pub(crate) fn new(
        seed: i64,
        pos: [f64; 3],
        vel: [f64; 3],
        bursts: Vec<FireworkBurst>,
        play_sound: bool,
    ) -> Starter {
        let mut unseen = Unseen::new(seed, pos, false);
        unseen.lifetime = bursts.len() as i32 * 2 - 1;
        let twinkle_delay = bursts.iter().any(|b| b.twinkle);
        if twinkle_delay {
            unseen.lifetime += 15;
        }
        Starter {
            unseen,
            vel,
            bursts,
            play_sound,
            life: 0,
            twinkle_delay,
        }
    }

    /// `isFarAwayFromCamera`: sixteen blocks or more.
    fn far(&self, world: &World<'_>) -> bool {
        let (c, p) = (world.camera, self.unseen.pos);
        let d = [c[0] - p[0], c[1] - p[1], c[2] - p[2]];
        d[0] * d[0] + d[1] * d[1] + d[2] * d[2] >= 256.0
    }

    fn sound(&self, engine: &mut ParticleEngine, event: &'static str, pitch: f32) {
        if engine.sounds.len() < MAX_SOUNDS {
            engine.sounds.push(FireworkSound {
                event,
                position: self.unseen.pos,
                pitch,
            });
        }
    }

    fn tick(&mut self, engine: &mut ParticleEngine, world: &World<'_>) {
        if self.life == 0 && self.play_sound {
            let far = self.far(world);
            let large = self.bursts.len() >= 3 || self.bursts.iter().any(|b| b.shape == 1);
            let event = match (large, far) {
                (true, true) => "minecraft:entity.firework_rocket.large_blast_far",
                (true, false) => "minecraft:entity.firework_rocket.large_blast",
                (false, true) => "minecraft:entity.firework_rocket.blast_far",
                (false, false) => "minecraft:entity.firework_rocket.blast",
            };
            let pitch = 0.95 + self.unseen.random.next_float() * 0.1;
            self.sound(engine, event, pitch);
        }
        if self.life % 2 == 0 && ((self.life / 2) as usize) < self.bursts.len() {
            let burst = self.bursts[(self.life / 2) as usize].clone();
            let colours = if burst.colours.is_empty() {
                vec![BLACK_FIREWORK]
            } else {
                burst.colours.clone()
            };
            let sparks = Sparks {
                colours: &colours,
                fades: &burst.fade_colours,
                trail: burst.trail,
                twinkle: burst.twinkle,
            };
            match burst.shape {
                1 => self.ball(engine, &sparks, 0.5, 4),
                2 => self.shape(engine, &sparks, 0.5, &STAR, false),
                3 => self.shape(engine, &sparks, 0.5, &CREEPER, true),
                4 => self.burst(engine, &sparks),
                _ => self.ball(engine, &sparks, 0.25, 2),
            }
            let flash = Options {
                kind: ParticleType::Flash,
                data: ParticleData::Colour(colours[0]),
            };
            engine.create(world, &flash, self.unseen.pos, [0.0; 3]);
        }
        self.life += 1;
        if self.life > self.unseen.lifetime {
            if self.twinkle_delay && self.play_sound {
                let event = if self.far(world) {
                    "minecraft:entity.firework_rocket.twinkle_far"
                } else {
                    "minecraft:entity.firework_rocket.twinkle"
                };
                let pitch = 0.9 + self.unseen.random.next_float() * 0.15;
                self.sound(engine, event, pitch);
            }
            self.unseen.removed = true;
        }
    }

    /// `createParticle`: a spark thrown as asked (`engine.createParticle`), of one of the
    /// colours and fading to one of the fade colours.
    fn spark(&mut self, engine: &mut ParticleEngine, s: &Sparks<'_>, vel: [f64; 3]) {
        let mut p = Particle::spark(engine.next_particle_seed(), self.unseen.pos, vel);
        let r = &mut self.unseen.random;
        let rgb = |c: i32| [16, 8, 0].map(|shift| ((c >> shift) & 0xFF) as f32 / 255.0);
        p.colour = rgb(s.colours[r.next_int(s.colours.len() as i32) as usize]);
        let fade =
            (!s.fades.is_empty()).then(|| rgb(s.fades[r.next_int(s.fades.len() as i32) as usize]));
        p.behaviour = Behaviour::Special(Special::Spark {
            trail: s.trail,
            twinkle: s.twinkle,
            fade,
        });
        engine.add_quad(p);
    }

    /// `createParticleBall`: the surface of a cube of `steps` each way, made round.
    fn ball(&mut self, engine: &mut ParticleEngine, s: &Sparks<'_>, base_speed: f64, steps: i32) {
        for y in -steps..=steps {
            for x in -steps..=steps {
                let mut z = -steps;
                while z <= steps {
                    let r = &mut self.unseen.random;
                    let mut spread = |c: i32| {
                        let (a, b) = (r.next_double(), r.next_double());
                        f64::from(c) + (a - b) * 0.5
                    };
                    let (xa, ya, za) = (spread(x), spread(y), spread(z));
                    let len = (xa * xa + ya * ya + za * za).sqrt() / base_speed
                        + r.next_gaussian() * 0.05;
                    self.spark(engine, s, [xa / len, ya / len, za / len]);
                    if y != -steps && y != steps && x != -steps && x != steps {
                        z += steps * 2 - 1;
                    }
                    z += 1;
                }
            }
        }
    }

    /// `createParticleShape`: the outline `coords` (mirrored), three times turned a
    /// little about the vertical.
    fn shape(
        &mut self,
        engine: &mut ParticleEngine,
        s: &Sparks<'_>,
        base_speed: f64,
        coords: &[[f64; 2]],
        flat: bool,
    ) {
        let [sx, sy] = coords[0];
        self.spark(engine, s, [sx * base_speed, sy * base_speed, 0.0]);
        let base_angle = self.unseen.random.next_float() * std::f32::consts::PI;
        let angle_mod = if flat { 0.034 } else { 0.34 };
        for step in 0..3 {
            let turn = f64::from(step as f32 * std::f32::consts::PI) * angle_mod;
            let angle = f64::from(base_angle) + turn;
            let [mut ox, mut oy] = [sx, sy];
            for &[tx, ty] in &coords[1..] {
                let mut sub = 0.25;
                while sub <= 1.0 {
                    let mut xa = mth::lerp_f64(sub, ox, tx) * base_speed;
                    let ya = mth::lerp_f64(sub, oy, ty) * base_speed;
                    let za = xa * mth::java_sin(angle);
                    xa *= mth::java_cos(angle);
                    let mut flip = -1.0;
                    while flip <= 1.0 {
                        self.spark(engine, s, [xa * flip, ya, za * flip]);
                        flip += 2.0;
                    }
                    sub += 0.25;
                }
                ox = tx;
                oy = ty;
            }
        }
    }

    /// `createParticleBurst`: seventy sparks thrown up and on with the rocket.
    fn burst(&mut self, engine: &mut ParticleEngine, s: &Sparks<'_>) {
        let r = &mut self.unseen.random;
        let off_x = r.next_gaussian() * 0.05;
        let off_z = r.next_gaussian() * 0.05;
        for _ in 0..70 {
            let r = &mut self.unseen.random;
            let xa = self.vel[0] * 0.5 + r.next_gaussian() * 0.15 + off_x;
            let za = self.vel[2] * 0.5 + r.next_gaussian() * 0.15 + off_z;
            let ya = self.vel[1] * 0.5 + r.next_double() * 0.5;
            self.spark(engine, s, [xa, ya, za]);
        }
    }
}

/// What a burst's sparks are.
struct Sparks<'a> {
    colours: &'a [i32],
    fades: &'a [i32],
    trail: bool,
    twinkle: bool,
}

/// The providers of this group (`ParticleResources.registerProviders`).
impl ParticleEngine {
    /// The kind's provider: the particle it makes, or the emitter. `None` for options
    /// that are not the kind's.
    pub(in crate::particle) fn make_special(
        &mut self,
        world: &World<'_>,
        particle: &Options,
        pos: [f64; 3],
        vel: [f64; 3],
    ) -> Option<Pending> {
        use ParticleType as T;
        let kind = particle.kind;
        let unseen = |seed: SpecialSeed| Some(Pending::NoRender(NoRender::Special(Box::new(seed))));
        let p = match (kind, &particle.data) {
            // `SpellParticle.Provider`.
            (T::Infested | T::RaidOmen | T::TrialOmen, _) => self.spell(world, pos, vel, kind),
            // `WitchProvider`: purple, of a random brightness.
            (T::Witch, _) => {
                let mut p = self.spell(world, pos, vel, kind);
                let brightness = self.random.next_float() * 0.5 + 0.35;
                p.colour = [brightness, 0.0 * brightness, brightness];
                p
            }
            // `PlayerCloudParticle.SneezeProvider`: a green, see-through cloud.
            (T::Sneeze, _) => {
                let mut p = Particle::cloud(self.next_particle_seed(), pos, vel, kind);
                p.colour = [0.22, 1.0, 0.53];
                p.alpha = 0.4;
                p
            }
            // `SpitParticle`: a poof falling at half gravity.
            (T::Spit, _) => {
                let mut p = Particle::poof(self.next_particle_seed(), pos, vel, kind);
                p.gravity = 0.5;
                p
            }
            (T::SquidInk, _) => {
                let black = 0xFF00_0000_u32 as i32;
                Particle::ink(self.next_particle_seed(), pos, vel, black, kind)
            }
            // `GlowInkProvider`: `ARGB.colorFromFloat(1, 0.2, 0.8, 0.6)`.
            (T::GlowSquidInk, _) => {
                let glow = super::super::record::pack_colour([0.2, 0.8, 0.6, 1.0]) as i32;
                Particle::ink(self.next_particle_seed(), pos, vel, glow, kind)
            }
            (T::Glow, _) => self.glow_squid(pos, vel, kind),
            (T::ElectricSpark, _) => {
                let mut p = Particle::glow(self.next_particle_seed(), pos, [0.0; 3], kind);
                p.colour = [1.0, 0.9, 1.0];
                p.vel = vel.map(|v| v * 0.25);
                p.lifetime = self.random.next_int(2) + 2;
                p
            }
            (T::Scrape, _) => {
                let mut p = Particle::glow(self.next_particle_seed(), pos, [0.0; 3], kind);
                p.colour = if next_boolean(&mut self.random) {
                    [0.29, 0.58, 0.51]
                } else {
                    [0.43, 0.77, 0.62]
                };
                p.vel = vel.map(|v| v * 0.01);
                p.lifetime = self.random.next_int(30) + 10;
                p
            }
            (T::WaxOn | T::WaxOff, _) => {
                let mut p = Particle::glow(self.next_particle_seed(), pos, [0.0; 3], kind);
                p.colour = if kind == T::WaxOn {
                    [0.91, 0.55, 0.08]
                } else {
                    [1.0, 0.9, 1.0]
                };
                p.vel = [vel[0] * 0.01 / 2.0, vel[1] * 0.01, vel[2] * 0.01 / 2.0];
                p.lifetime = self.random.next_int(30) + 10;
                p
            }
            (T::DragonBreath, &ParticleData::Power(power)) => {
                let mut p = Particle::dragon_breath(self.next_particle_seed(), pos, vel, kind);
                p.set_power(power);
                p
            }
            (T::DustColorTransition, &ParticleData::DustTransition { from, to, scale }) => {
                let seed = self.next_particle_seed();
                Particle::dust_transition(seed, pos, vel, [from, to], scale, kind)
            }
            (T::DustPlume, _) => Particle::dust_plume(self.next_particle_seed(), pos, vel, kind),
            (T::PauseMobGrowth | T::ResetMobGrowth, _) => {
                let sprite = self.drawn(kind);
                let upwards = kind == T::ResetMobGrowth;
                Particle::vertical(self.next_particle_seed(), pos, vel, sprite, upwards)
            }
            (T::TrialSpawnerDetection | T::TrialSpawnerDetectionOminous, _) => {
                Particle::detection(self.next_particle_seed(), pos, vel, 1.5, kind)
            }
            (T::SculkCharge, &ParticleData::SculkCharge { roll }) => {
                let mut p = Particle::sculk(self.next_particle_seed(), pos, vel, 1.5, kind);
                p.alpha = 1.0;
                p.vel = vel;
                p.o_roll = roll;
                p.roll = roll;
                p.lifetime = self.random.next_int(12) + 8;
                p
            }
            (T::SculkChargePop, _) => {
                let mut p = Particle::sculk(self.next_particle_seed(), pos, vel, 1.0, kind);
                p.alpha = 1.0;
                p.vel = vel;
                p.lifetime = self.random.next_int(4) + 6;
                p
            }
            (T::Shriek, &ParticleData::Shriek { delay }) => {
                let sprite = self.drawn(kind);
                Particle::shriek(self.next_particle_seed(), pos, delay, sprite)
            }
            (T::SonicBoom, _) => Particle::sonic_boom(self.next_particle_seed(), pos, vel[0], kind),
            (T::Gust, _) => Particle::gust(self.next_particle_seed(), pos, None, kind),
            (T::SmallGust, _) => Particle::gust(self.next_particle_seed(), pos, Some(0.15), kind),
            (T::GustEmitterLarge, _) => {
                return unseen(SpecialSeed::gust(self.next_particle_seed(), pos, 3.0, 7, 0));
            }
            (T::GustEmitterSmall, _) => {
                return unseen(SpecialSeed::gust(self.next_particle_seed(), pos, 1.0, 3, 2));
            }
            (
                T::Vibration,
                &ParticleData::Vibration {
                    destination,
                    arrival_in_ticks,
                },
            ) => {
                let sprite = self.drawn(kind);
                let seed = self.next_particle_seed();
                Particle::vibration(seed, pos, destination, arrival_in_ticks, sprite, world)
            }
            (
                T::Trail,
                &ParticleData::Trail {
                    target,
                    colour,
                    duration,
                },
            ) => {
                let sprite = self.drawn(kind);
                let seed = self.next_particle_seed();
                let mut p = Particle::trail(seed, pos, vel, target, colour, sprite);
                p.lifetime = duration;
                p
            }
            (T::BlockMarker, &ParticleData::Block(state)) => {
                let state = u32::try_from(state).ok()?;
                Particle::block_marker(self.next_particle_seed(), pos, state)
            }
            (T::Firework, _) => Particle::spark(self.next_particle_seed(), pos, vel),
            (T::Flash, &ParticleData::Colour(colour)) => {
                let sprite = self.drawn(kind);
                Particle::firework_flash(self.next_particle_seed(), pos, colour, sprite)
            }
            (T::Bubble, _) => {
                let sprite = self.drawn(kind);
                Particle::bubble(self.next_particle_seed(), pos, vel, sprite)
            }
            (T::BubbleColumnUp, _) => {
                let sprite = self.drawn(kind);
                Particle::bubble_column_up(self.next_particle_seed(), pos, vel, sprite)
            }
            (T::BubblePop, _) => Particle::bubble_pop(self.next_particle_seed(), pos, vel, kind),
            (T::CurrentDown, _) => {
                let sprite = self.drawn(kind);
                Particle::current_down(self.next_particle_seed(), pos, sprite)
            }
            (T::Fishing, _) => Particle::wake(self.next_particle_seed(), pos, vel, kind),
            (T::Rain, _) => {
                let sprite = self.drawn(kind);
                Particle::rain(self.next_particle_seed(), pos, sprite)
            }
            (T::Snowflake, _) => Particle::snowflake(self.next_particle_seed(), pos, vel, kind),
            (T::SulfurBubbles, _) => {
                let sprite = self.drawn(kind);
                let across = [vel[0], vel[1]];
                Particle::sulfur_bubble(self.next_particle_seed(), pos, across, sprite)
            }
            (T::NoxiousGas, _) => Particle::noxious_gas(self.next_particle_seed(), pos, vel, kind),
            (T::NoxiousGasCloud, _) => {
                let mut cloud = Unseen::new(self.next_particle_seed(), pos, false);
                cloud.lifetime = 20;
                return unseen(SpecialSeed::NoxiousCloud(cloud));
            }
            (T::Geyser, &ParticleData::Geyser { water_blocks }) => {
                let mut eruption = Unseen::new(self.next_particle_seed(), pos, false);
                eruption.lifetime = 20;
                return unseen(SpecialSeed::Geyser {
                    unseen: eruption,
                    vel,
                    water_blocks,
                });
            }
            (
                T::GeyserBase | T::GeyserPoof,
                &ParticleData::GeyserBase {
                    water_blocks,
                    burst_impulse_base,
                },
            ) => {
                // Up to a quarter of a block any way, a fifth higher.
                let r = &mut self.random;
                let x = pos[0] + f64::from((r.next_float() - 0.5) * 0.5);
                let y = pos[1] + f64::from((r.next_float() - 0.5) * 0.5) + F02;
                let z = pos[2] + f64::from((r.next_float() - 0.5) * 0.5);
                let seed = self.next_particle_seed();
                Particle::geyser_base(
                    seed,
                    [x, y, z],
                    vel,
                    water_blocks,
                    burst_impulse_base,
                    kind,
                    &mut self.level_random,
                )
            }
            (T::GeyserPlume, &ParticleData::Geyser { water_blocks }) => {
                let r = &mut self.random;
                let x = pos[0] + f64::from((r.next_float() - 0.5) * 0.2);
                let y = pos[1] + f64::from(r.next_float());
                let z = pos[2] + f64::from((r.next_float() - 0.5) * 0.2);
                let seed = self.next_particle_seed();
                let level_random = &mut self.level_random;
                Particle::geyser_plume(seed, [x, y, z], vel, water_blocks, kind, level_random)
            }
            (T::SulfurCubeGoo, _) => Particle::sheet_piece(self.next_particle_seed(), pos, kind),
            _ => return None,
        };
        Some(Pending::Quad(Box::new(p)))
    }

    /// `GlowParticle.GlowSquidProvider`: drifting off sideways and rising, one of two
    /// greens, for one to five seconds.
    fn glow_squid(&mut self, pos: [f64; 3], vel: [f64; 3], kind: ParticleType) -> Particle {
        let r = &mut self.random;
        let thrown = [0.5 - r.next_double(), vel[1], 0.5 - r.next_double()];
        let mut p = Particle::glow(self.next_particle_seed(), pos, thrown, kind);
        p.colour = if next_boolean(&mut self.random) {
            [0.6, 1.0, 0.8]
        } else {
            [0.08, 0.4, 0.4]
        };
        p.vel[1] *= F02;
        if vel[0] == 0.0 && vel[2] == 0.0 {
            p.vel[0] *= F01;
            p.vel[2] *= F01;
        }
        p.lifetime = (8.0 / (self.random.next_double() * 0.8 + 0.2)) as i32;
        p
    }
}
