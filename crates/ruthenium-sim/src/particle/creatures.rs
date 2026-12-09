//! What entities throw off in their own client-side ticks: mobs' smoke, portals and
//! sparks, projectiles' trails, area effect clouds, landing slimes, splashes into water,
//! and the like (`Entity.tick`, `aiStep` and their `level.isClientSide()` branches).
//!
//! The engine's functions here each follow one vanilla method, with its arithmetic and
//! its random draws in its order; [`Creatures`] keeps what the client knows of each
//! entity beyond what [`crate::entity`] keeps (synched fields only particles read,
//! counters vanilla's client keeps for itself) and runs the right ones each tick.
//!
//! The generator: vanilla draws from each entity's own `random` (and for a few, the
//! level's), which the server never shares; here every draw comes from the engine's
//! level generator, in vanilla's order. Where vanilla draws for a sound in between (a
//! blaze's burning, a phantom's flap), the draws are made and thrown away, so a source's
//! particles follow from the generator as vanilla's do from the entity's.

use std::collections::HashMap;

use ruthenium_data::v26_3::registries::ParticleType;
use ruthenium_javamath::mth;
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::packets::play::DataValue;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::engine::{EntitySpot, ParticleEngine};
use super::piece::World;
use crate::entity::{Entities, Entity};

/// Degrees to radians as vanilla's floats turn them.
const DEG: f32 = 0.017_453_292;
/// `Mth.PI` and `Mth.TWO_PI` as floats.
const PI_F: f32 = std::f32::consts::PI;
const TAU_F: f32 = 6.283_185_5;

fn simple(kind: ParticleType) -> Options {
    Options::simple(kind)
}

/// `ColorParticleOption.create(ENTITY_EFFECT, colour)`: 0xAARRGGBB as it is.
fn entity_effect(colour: i32) -> Options {
    Options {
        kind: ParticleType::EntityEffect,
        data: ParticleData::Colour(colour),
    }
}

/// `ARGB.colorFromFloat(1, r, g, b)`: each channel's 255ths, rounded down.
pub(crate) fn colour_from_floats(r: f32, g: f32, b: f32) -> i32 {
    let c = |v: f32| mth::floor_f32(v * 255.0) & 0xFF;
    (0xFF << 24) | c(r) << 16 | c(g) << 8 | c(b)
}

/// `RandomSource.nextBoolean`.
fn next_boolean(r: &mut LegacyRandom) -> bool {
    r.next(1) != 0
}

/// `Entity.calculateViewVector`: the way a look of `x_rot`, `y_rot` faces, by the
/// sine table.
pub(crate) fn view_vector(x_rot: f32, y_rot: f32) -> [f64; 3] {
    let f = x_rot * DEG;
    let g = -y_rot * DEG;
    let h = mth::cos(f64::from(g));
    let i = mth::sin(f64::from(g));
    let j = mth::cos(f64::from(f));
    let k = mth::sin(f64::from(f));
    [f64::from(i * j), f64::from(-k), f64::from(h * j)]
}

/// `Vec3.directionFromRotation` (`Entity.getForward`).
fn direction_from_rotation(x_rot: f32, y_rot: f32) -> [f64; 3] {
    let y_cos = mth::cos(f64::from(-y_rot * DEG - PI_F));
    let y_sin = mth::sin(f64::from(-y_rot * DEG - PI_F));
    let x_cos = -mth::cos(f64::from(-x_rot * DEG));
    let x_sin = mth::sin(f64::from(-x_rot * DEG));
    [
        f64::from(y_sin * x_cos),
        f64::from(x_sin),
        f64::from(y_cos * x_cos),
    ]
}

/// `Vec3.xRot` and `yRot`: turned about the x and the y axis, by the sine table.
fn x_rotated(v: [f64; 3], radians: f32) -> [f64; 3] {
    let (cos, sin) = (
        f64::from(mth::cos(f64::from(radians))),
        f64::from(mth::sin(f64::from(radians))),
    );
    [v[0], v[1] * cos + v[2] * sin, v[2] * cos - v[1] * sin]
}

fn y_rotated(v: [f64; 3], radians: f32) -> [f64; 3] {
    let (cos, sin) = (
        f64::from(mth::cos(f64::from(radians))),
        f64::from(mth::sin(f64::from(radians))),
    );
    [v[0] * cos + v[2] * sin, v[1], v[2] * cos - v[0] * sin]
}

/// What [`ParticleEngine::creature_cloud`] makes: an area effect cloud's synched
/// radius, waiting and particle.
#[derive(Debug, Clone, PartialEq)]
pub struct Cloud {
    pub radius: f32,
    pub waiting: bool,
    pub particle: Options,
}

impl Default for Cloud {
    /// `AreaEffectCloud.defineSynchedData`: a radius of 3, not waiting, the plain
    /// effect particle.
    fn default() -> Cloud {
        Cloud {
            radius: 3.0,
            waiting: false,
            particle: entity_effect(-1),
        }
    }
}

/// A guardian's beam towards its target, as its `aiStep` reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beam {
    /// `getAttackAnimationScale(0)`: how far the attack has come.
    pub progress: f32,
    /// The target's middle (`getY(0.5)`).
    pub target: [f64; 3],
}

impl ParticleEngine {
    /// `getRandomX(scale)`: across the entity's width, `scale` of it either way.
    fn random_x(&mut self, spot: &EntitySpot, scale: f64) -> f64 {
        let d = self.level_random.next_double();
        spot.position[0] + f64::from(spot.width) * ((2.0 * d - 1.0) * scale)
    }

    /// `getRandomY`: anywhere up its height.
    fn random_y(&mut self, spot: &EntitySpot) -> f64 {
        let d = self.level_random.next_double();
        spot.position[1] + f64::from(spot.height) * d
    }

    fn random_z(&mut self, spot: &EntitySpot, scale: f64) -> f64 {
        let d = self.level_random.next_double();
        spot.position[2] + f64::from(spot.width) * ((2.0 * d - 1.0) * scale)
    }

    /// Draws vanilla makes for a sound here, which nothing else reads.
    fn skip_floats(&mut self, n: usize) {
        for _ in 0..n {
            self.level_random.next_float();
        }
    }

    /// `Entity.doWaterSplashEffect`: falling into water, as many bubbles and then
    /// splashes as one and twenty times the width, around the feet one block over the
    /// floor of the block the feet are in. `movement` is the speed of what steers it.
    pub fn creature_splash(&mut self, world: &World<'_>, spot: EntitySpot, movement: [f64; 3]) {
        // The sound's pitch.
        self.skip_floats(2);
        let yt = mth::floor(spot.position[1]) as f32;
        let y = f64::from(yt + 1.0);
        let width = spot.width;
        let mut i = 0;
        while (i as f32) < 1.0 + width * 20.0 {
            let r = &mut self.level_random;
            let xo = (r.next_double() * 2.0 - 1.0) * f64::from(width);
            let zo = (r.next_double() * 2.0 - 1.0) * f64::from(width);
            let yd = movement[1] - r.next_double() * 0.200_000_002_980_232_24;
            let at = [spot.position[0] + xo, y, spot.position[2] + zo];
            self.add(
                world,
                &simple(ParticleType::Bubble),
                at,
                [movement[0], yd, movement[2]],
            );
            i += 1;
        }
        let mut i = 0;
        while (i as f32) < 1.0 + width * 20.0 {
            let r = &mut self.level_random;
            let xo = (r.next_double() * 2.0 - 1.0) * f64::from(width);
            let zo = (r.next_double() * 2.0 - 1.0) * f64::from(width);
            let at = [spot.position[0] + xo, y, spot.position[2] + zo];
            self.add(world, &simple(ParticleType::Splash), at, movement);
            i += 1;
        }
    }

    /// `AreaEffectCloud.clientTick`: over the whole disc, as many as its area (each
    /// drifting out a little), or while it waits, now and then two near the middle.
    /// Always visible, and a plain effect particle's colour sometimes white while it
    /// waits.
    pub fn creature_cloud(&mut self, world: &World<'_>, position: [f64; 3], cloud: &Cloud) {
        let waiting = cloud.waiting;
        if waiting && next_boolean(&mut self.level_random) {
            return;
        }
        let (count, radius) = if waiting {
            (2, 0.2_f32)
        } else {
            (
                (PI_F * cloud.radius * cloud.radius).ceil() as i32,
                cloud.radius,
            )
        };
        let effect = cloud.particle.kind == ParticleType::EntityEffect;
        for _ in 0..count {
            let r = &mut self.level_random;
            let angle = r.next_float() * TAU_F;
            let distance = r.next_float().sqrt() * radius;
            let x = position[0] + f64::from(mth::cos(f64::from(angle)) * distance);
            let y = position[1];
            let z = position[2] + f64::from(mth::sin(f64::from(angle)) * distance);
            let (particle, vel) = if effect {
                if waiting && next_boolean(r) {
                    (entity_effect(-1), [0.0; 3])
                } else {
                    (cloud.particle.clone(), [0.0; 3])
                }
            } else if waiting {
                (cloud.particle.clone(), [0.0; 3])
            } else {
                let xd = (0.5 - r.next_double()) * 0.15;
                let zd = (0.5 - r.next_double()) * 0.15;
                (cloud.particle.clone(), [xd, 0.009_999_999_776_482_582, zd])
            };
            self.add_with(world, &particle, false, true, [x, y, z], vel);
        }
    }

    /// One particle at an entity's feet and `dy` up, standing still: primed TNT's and a
    /// TNT minecart's smoke (`PrimedTnt.tick`, `MinecartTNT.tick`).
    pub fn creature_above(&mut self, world: &World<'_>, at: [f64; 3], dy: f64, kind: ParticleType) {
        self.add(world, &simple(kind), [at[0], at[1] + dy, at[2]], [0.0; 3]);
    }

    /// `MinecartFurnace.tick`: with fuel, one tick in four, large smoke over it.
    pub fn creature_furnace_cart(&mut self, world: &World<'_>, at: [f64; 3]) {
        if self.level_random.next_int(4) == 0 {
            self.creature_above(world, at, 0.8, ParticleType::LargeSmoke);
        }
    }

    /// `Blaze.aiStep`: one tick in 24 its burning sound (unless it is silent), and
    /// two large smokes somewhere in it.
    pub fn creature_blaze(&mut self, world: &World<'_>, spot: EntitySpot, silent: bool) {
        if self.level_random.next_int(24) == 0 && !silent {
            self.skip_floats(2);
        }
        for _ in 0..2 {
            let x = self.random_x(&spot, 0.5);
            let y = self.random_y(&spot);
            let z = self.random_z(&spot, 0.5);
            self.add(
                world,
                &simple(ParticleType::LargeSmoke),
                [x, y, z],
                [0.0; 3],
            );
        }
    }

    /// `Enderman.aiStep` and `Endermite.aiStep`: two portal particles in it, drawn
    /// in and down (an enderman's a quarter of a block lower).
    pub fn creature_portal(&mut self, world: &World<'_>, spot: EntitySpot, dy: f64) {
        for _ in 0..2 {
            let x = self.random_x(&spot, 0.5);
            let y = self.random_y(&spot) + dy;
            let z = self.random_z(&spot, 0.5);
            let r = &mut self.level_random;
            let xd = (r.next_double() - 0.5) * 2.0;
            let yd = -r.next_double();
            let zd = (r.next_double() - 0.5) * 2.0;
            self.add(
                world,
                &simple(ParticleType::Portal),
                [x, y, z],
                [xd, yd, zd],
            );
        }
    }

    /// `GlowSquid.aiStep`: a glow somewhere in it, every tick.
    pub fn creature_glow(&mut self, world: &World<'_>, spot: EntitySpot) {
        let x = self.random_x(&spot, 0.6);
        let y = self.random_y(&spot);
        let z = self.random_z(&spot, 0.6);
        self.add(world, &simple(ParticleType::Glow), [x, y, z], [0.0; 3]);
    }

    /// `WitherBoss.aiStep`: smoke at each head; at half health or less, now and then
    /// a pale yellow effect too; while it builds up after being summoned, pale blue
    /// effects around its body.
    pub fn creature_wither(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        body_rot: f32,
        scale: f32,
        powered: bool,
        invulnerable: bool,
    ) {
        for i in 0..3 {
            let (hx, hz) = if i == 0 {
                (position[0], position[2])
            } else {
                let angle = (body_rot + (180 * (i - 1)) as f32) * DEG;
                let cos = mth::cos(f64::from(angle));
                let sin = mth::sin(f64::from(angle));
                (
                    position[0] + f64::from(cos) * 1.3 * f64::from(scale),
                    position[2] + f64::from(sin) * 1.3 * f64::from(scale),
                )
            };
            let height: f32 = if i == 0 { 3.0 } else { 2.2 };
            let hy = position[1] + f64::from(height * scale);
            let radius = f64::from(0.3_f32 * scale);
            let r = &mut self.level_random;
            let at = [
                hx + r.next_gaussian() * radius,
                hy + r.next_gaussian() * radius,
                hz + r.next_gaussian() * radius,
            ];
            self.add(world, &simple(ParticleType::Smoke), at, [0.0; 3]);
            if powered && self.level_random.next_int(4) == 0 {
                let r = &mut self.level_random;
                let at = [
                    hx + r.next_gaussian() * radius,
                    hy + r.next_gaussian() * radius,
                    hz + r.next_gaussian() * radius,
                ];
                let colour = colour_from_floats(0.7, 0.7, 0.5);
                self.add(world, &entity_effect(colour), at, [0.0; 3]);
            }
        }
        if invulnerable {
            let height = 3.3_f32 * scale;
            for _ in 0..3 {
                let r = &mut self.level_random;
                let x = position[0] + r.next_gaussian();
                let y = position[1] + f64::from(r.next_float() * height);
                let z = position[2] + r.next_gaussian();
                let colour = colour_from_floats(0.7, 0.7, 0.9);
                self.add(world, &entity_effect(colour), [x, y, z], [0.0; 3]);
            }
        }
    }

    /// `SpellcasterIllager.tick`: while it casts, the spell's colour at both hands,
    /// which swing as it waves them.
    pub fn creature_spell(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        body_rot: f32,
        tick_count: i32,
        scale: f32,
        spell: i32,
    ) {
        let colour = match spell {
            1 => [0.7, 0.7, 0.8],
            2 => [0.4, 0.3, 0.35],
            3 => [0.7, 0.5, 0.2],
            4 => [0.3, 0.3, 0.8],
            5 => [0.1, 0.1, 0.2],
            _ => return,
        };
        let [r, g, b] = colour.map(|c: f64| c as f32);
        let particle = entity_effect(colour_from_floats(r, g, b));
        let angle = body_rot * DEG + mth::cos(f64::from(tick_count as f32 * 0.6662)) * 0.25;
        let cos = f64::from(mth::cos(f64::from(angle)));
        let sin = f64::from(mth::sin(f64::from(angle)));
        let hand = 0.6 * f64::from(scale);
        let height = 1.8 * f64::from(scale);
        let y = position[1] + height;
        let right = [position[0] + cos * hand, y, position[2] + sin * hand];
        let left = [position[0] - cos * hand, y, position[2] - sin * hand];
        self.add(world, &particle, right, [0.0; 3]);
        self.add(world, &particle, left, [0.0; 3]);
    }

    /// `Ravager.stunEffect`: one tick in six while stunned, a grey effect over its
    /// head.
    pub fn creature_stunned(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        size: (f32, f32),
        body_rot: f32,
    ) {
        let r = &mut self.level_random;
        if r.next_int(6) != 0 {
            return;
        }
        let (width, height) = (f64::from(size.0), f64::from(size.1));
        let angle = f64::from(body_rot * DEG);
        let x = position[0] - width * mth::java_sin(angle) + (r.next_double() * 0.6 - 0.3);
        let y = position[1] + height - 0.3;
        let z = position[2] + width * mth::java_cos(angle) + (r.next_double() * 0.6 - 0.3);
        let colour = colour_from_floats(0.498_039_22, 0.513_725_5, 0.572_549_05);
        self.add(world, &entity_effect(colour), [x, y, z], [0.0; 3]);
    }

    /// `EvokerFangs.tick`: as the fangs close, twelve crits out of them.
    pub fn creature_fangs(&mut self, world: &World<'_>, position: [f64; 3], width: f32) {
        let width = f64::from(width);
        for _ in 0..12 {
            let r = &mut self.level_random;
            let x = position[0] + (r.next_double() * 2.0 - 1.0) * width * 0.5;
            let y = position[1] + 0.05 + r.next_double();
            let z = position[2] + (r.next_double() * 2.0 - 1.0) * width * 0.5;
            let xd = (r.next_double() * 2.0 - 1.0) * 0.3;
            let yd = 0.3 + r.next_double() * 0.3;
            let zd = (r.next_double() * 2.0 - 1.0) * 0.3;
            self.add(
                world,
                &simple(ParticleType::Crit),
                [x, y + 1.0, z],
                [xd, yd, zd],
            );
        }
    }

    /// `Illusioner.aiStep`, when an invisible one moves its images: their new places
    /// (drawn here; its drawing keeps its own) and sixteen clouds in it.
    pub fn creature_illusion(&mut self, world: &World<'_>, spot: EntitySpot) {
        for _ in 0..4 {
            let r = &mut self.level_random;
            r.next_int(13);
            r.next_int(6);
            r.next_int(13);
        }
        for _ in 0..16 {
            let x = self.random_x(&spot, 0.5);
            let y = self.random_y(&spot);
            let z = spot.position[2] + f64::from(spot.width) * 0.5;
            self.add(world, &simple(ParticleType::Cloud), [x, y, z], [0.0; 3]);
        }
    }

    /// The ender dragon's death: one of `kind` somewhere in the eight by four by eight
    /// blocks around it, two above its feet (`EnderDragon.aiStep`'s explosions,
    /// `tickDeath`'s and `DragonDeathPhase.doClientTick`'s emitters).
    pub fn creature_dragon_blast(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        kind: ParticleType,
    ) {
        let r = &mut self.level_random;
        let xo = (r.next_float() - 0.5) * 8.0;
        let yo = (r.next_float() - 0.5) * 4.0;
        let zo = (r.next_float() - 0.5) * 8.0;
        let at = [
            position[0] + f64::from(xo),
            position[1] + 2.0 + f64::from(yo),
            position[2] + f64::from(zo),
        ];
        self.add(world, &simple(kind), at, [0.0; 3]);
    }

    /// `AbstractCubeMob.tick`, as a slime or magma cube lands: sixteen of its
    /// particle per block of its width (twice its radius) in a ring half to all the way
    /// out, then its squish's pitch. `kind`: none for one that makes none.
    pub fn creature_landing(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        width: f32,
        kind: Option<ParticleType>,
    ) {
        let size = width * 2.0;
        let radius = size / 2.0;
        let mut i = 0;
        while (i as f32) < size * 16.0 {
            let r = &mut self.level_random;
            let dir = r.next_float() * TAU_F;
            let d = r.next_float() * 0.5 + 0.5;
            let xd = mth::sin(f64::from(dir)) * radius * d;
            let zd = mth::cos(f64::from(dir)) * radius * d;
            if let Some(kind) = kind {
                let at = [
                    position[0] + f64::from(xd),
                    position[1],
                    position[2] + f64::from(zd),
                ];
                self.add(world, &simple(kind), at, [0.0; 3]);
            }
            i += 1;
        }
        self.skip_floats(2);
    }

    /// `AbstractArrow.tick` while it flies: in water, four bubbles behind it (its
    /// motion as the water left it); a critical arrow's four crits along the tick's way,
    /// thrown back up.
    pub fn creature_arrow_flight(
        &mut self,
        world: &World<'_>,
        from: [f64; 3],
        movement: [f64; 3],
        water_inertia: Option<f32>,
        crit: bool,
    ) {
        if let Some(inertia) = water_inertia {
            let slowed = movement.map(|m| m * f64::from(inertia));
            self.creature_bubbles(world, from, slowed);
        }
        if crit {
            for i in 0..4 {
                let i = f64::from(i);
                let at = [0, 1, 2].map(|a| from[a] + movement[a] * i / 4.0);
                let vel = [-movement[0], -movement[1] + 0.2, -movement[2]];
                self.add(world, &simple(ParticleType::Crit), at, vel);
            }
        }
    }

    /// `addBubbleParticles` and `applyInertia`'s bubbles (arrows, thrown things,
    /// fireballs in water): four, a quarter of the motion behind where it was, going as
    /// it goes.
    pub fn creature_bubbles(&mut self, world: &World<'_>, from: [f64; 3], movement: [f64; 3]) {
        for _ in 0..4 {
            let at = [0, 1, 2].map(|a| from[a] - movement[a] * 0.25);
            self.add(world, &simple(ParticleType::Bubble), at, movement);
        }
    }

    /// `Arrow.makeParticle`: a tipped arrow's colour, `amount` times somewhere in it.
    pub fn creature_tipped(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        colour: i32,
        amount: i32,
    ) {
        if colour == -1 {
            return;
        }
        for _ in 0..amount {
            let x = self.random_x(&spot, 0.5);
            let y = self.random_y(&spot);
            let z = self.random_z(&spot, 0.5);
            self.add(world, &entity_effect(colour), [x, y, z], [0.0; 3]);
        }
    }

    /// `SpectralArrow.tick`: in flight, a white effect where it is.
    pub fn creature_spectral(&mut self, world: &World<'_>, at: [f64; 3]) {
        let particle = Options {
            kind: ParticleType::Effect,
            data: ParticleData::Spell {
                colour: -1,
                power: 1.0,
            },
        };
        self.add(world, &particle, at, [0.0; 3]);
    }

    /// `AbstractHurtingProjectile.createParticleTrail`: its trail half a block above
    /// where it now is.
    pub fn creature_trail(&mut self, world: &World<'_>, at: [f64; 3], particle: &Options) {
        self.add(world, particle, [at[0], at[1] + 0.5, at[2]], [0.0; 3]);
    }

    /// `ShulkerBullet.tick`: an end rod where it was before this tick's move.
    pub fn creature_bullet(&mut self, world: &World<'_>, from: [f64; 3], movement: [f64; 3]) {
        let to = [0, 1, 2].map(|a| from[a] + movement[a]);
        let at = [
            to[0] - movement[0],
            to[1] - movement[1] + 0.15,
            to[2] - movement[2],
        ];
        self.add(world, &simple(ParticleType::EndRod), at, [0.0; 3]);
    }

    /// `FireworkRocketEntity.tick`: a spark every tick, falling back as it rises.
    pub fn creature_rocket(&mut self, world: &World<'_>, at: [f64; 3], movement: [f64; 3]) {
        let r = &mut self.level_random;
        let xd = r.next_gaussian() * 0.05;
        let yd = -movement[1] * 0.5;
        let zd = r.next_gaussian() * 0.05;
        self.add(world, &simple(ParticleType::Firework), at, [xd, yd, zd]);
    }

    /// `EyeOfEnder.tick`'s particles: a quarter of a move behind where the move takes
    /// it, four bubbles in water, else a portal particle half a block lower.
    pub fn creature_eye(
        &mut self,
        world: &World<'_>,
        from: [f64; 3],
        movement: [f64; 3],
        in_water: bool,
    ) {
        let to = [0, 1, 2].map(|a| from[a] + movement[a]);
        let origin = [0, 1, 2].map(|a| to[a] - movement[a] * 0.25);
        if in_water {
            for _ in 0..4 {
                self.add(world, &simple(ParticleType::Bubble), origin, movement);
            }
        } else {
            let r = &mut self.level_random;
            let x = origin[0] + r.next_double() * 0.6 - 0.3;
            let z = origin[2] + r.next_double() * 0.6 - 0.3;
            let at = [x, origin[1] - 0.5, z];
            self.add(world, &simple(ParticleType::Portal), at, movement);
        }
    }

    /// `LlamaSpit.recreateFromPacket`: seven spits where it starts, ever faster
    /// sideways.
    pub fn creature_spit(&mut self, world: &World<'_>, at: [f64; 3], movement: [f64; 3]) {
        for i in 0..7 {
            let k = 0.4 + 0.1 * f64::from(i);
            let vel = [movement[0] * k, movement[1], movement[2] * k];
            self.add(world, &simple(ParticleType::Spit), at, vel);
        }
    }

    /// `Phantom.tick`: its flap's sound as the wings go down, and mycelium at both
    /// wing tips.
    pub fn creature_phantom(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        id: i32,
        tick_count: i32,
        y_rot: f32,
    ) {
        let flap = |t: i32| {
            mth::cos(f64::from(
                id.wrapping_mul(3).wrapping_add(t) as f32 * 7.448_451 * DEG + PI_F,
            ))
        };
        let anim = flap(tick_count);
        let next = flap(tick_count.wrapping_add(1));
        if anim > 0.0 && next <= 0.0 {
            self.skip_floats(2);
        }
        let width = spot.width * 1.48;
        let c = mth::cos(f64::from(y_rot * DEG)) * width;
        let s = mth::sin(f64::from(y_rot * DEG)) * width;
        let h = (0.3 + anim * 0.45) * spot.height * 2.5;
        let p = spot.position;
        let y = p[1] + f64::from(h);
        let mycelium = simple(ParticleType::Mycelium);
        let right = [p[0] + f64::from(c), y, p[2] + f64::from(s)];
        let left = [p[0] - f64::from(c), y, p[2] - f64::from(s)];
        self.add(world, &mycelium, right, [0.0; 3]);
        self.add(world, &mycelium, left, [0.0; 3]);
    }

    /// `Dolphin.tick`: swimming fast, two pairs of its trail behind it, either side.
    /// `view`: `getViewVector(0)`.
    pub fn creature_dolphin(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        view: [f64; 3],
        y_rot: f32,
    ) {
        let c = mth::cos(f64::from(y_rot * DEG)) * 0.3;
        let s = mth::sin(f64::from(y_rot * DEG)) * 0.3;
        let multiplier = 1.2 - self.level_random.next_float() * 0.7;
        let (c, s, m) = (f64::from(c), f64::from(s), f64::from(multiplier));
        let dolphin = simple(ParticleType::Dolphin);
        for _ in 0..2 {
            let x = position[0] - view[0] * m;
            let y = position[1] - view[1];
            let z = position[2] - view[2] * m;
            self.add(world, &dolphin, [x + c, y, z + s], [0.0; 3]);
            self.add(world, &dolphin, [x - c, y, z - s], [0.0; 3]);
        }
    }

    /// `Guardian.aiStep` on the client: out of water a new spike draw; moving in
    /// water, two bubbles behind it; with a target, bubbles along the beam, closer
    /// together as the attack comes; out of water on the ground, its flop's draws.
    #[allow(clippy::too_many_arguments)]
    pub fn creature_guardian(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        eye_y: f64,
        view: [f64; 3],
        in_water: bool,
        moving: bool,
        beam: Option<Beam>,
        on_ground: bool,
    ) {
        if !in_water {
            self.level_random.next_float();
        }
        if moving && in_water {
            for _ in 0..2 {
                let x = self.random_x(&spot, 0.5) - view[0] * 1.5;
                let y = self.random_y(&spot) - view[1] * 1.5;
                let z = self.random_z(&spot, 0.5) - view[2] * 1.5;
                self.add(world, &simple(ParticleType::Bubble), [x, y, z], [0.0; 3]);
            }
        }
        if let Some(beam) = beam {
            let at = f64::from(beam.progress);
            let p = spot.position;
            let mut d = [
                beam.target[0] - p[0],
                beam.target[1] - eye_y,
                beam.target[2] - p[2],
            ];
            let dd = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            d = d.map(|c| c / dd);
            let mut dist = self.level_random.next_double();
            while dist < dd {
                dist += 1.8 - at + self.level_random.next_double() * (1.7 - at);
                let at = [p[0] + d[0] * dist, eye_y + d[1] * dist, p[2] + d[2] * dist];
                self.add(world, &simple(ParticleType::Bubble), at, [0.0; 3]);
            }
        }
        if !in_water && on_ground {
            self.skip_floats(3);
        }
    }

    /// `Bee.tick`: a bee with nectar, one tick in twenty, drips one or two drops
    /// (the count drawn again before each) from under it.
    pub fn creature_bee(&mut self, world: &World<'_>, spot: EntitySpot) {
        if self.level_random.next_float() >= 0.05 {
            return;
        }
        let p = spot.position;
        let y = p[1] + f64::from(spot.height) * 0.5;
        let mut i = 0;
        while i < self.level_random.next_int(2) + 1 {
            let r = &mut self.level_random;
            let x = mth::lerp_f64(
                r.next_double(),
                p[0] - 0.300_000_011_920_928_96,
                p[0] + 0.300_000_011_920_928_96,
            );
            let z = mth::lerp_f64(
                r.next_double(),
                p[2] - 0.300_000_011_920_928_96,
                p[2] + 0.300_000_011_920_928_96,
            );
            self.add(
                world,
                &simple(ParticleType::FallingNectar),
                [x, y, z],
                [0.0; 3],
            );
            i += 1;
        }
    }

    /// `Panda.addEatingParticles`: every fifth tick of eating, its sound and six
    /// pieces of what it holds from before its mouth.
    #[allow(clippy::too_many_arguments)]
    pub fn creature_panda_eats(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        eye_y: f64,
        rotation: (f32, f32),
        body_rot: f32,
        eat_counter: i32,
        held: Option<&ItemStack>,
    ) {
        if eat_counter % 5 != 0 {
            return;
        }
        let r = &mut self.level_random;
        r.next_int(2);
        r.next_float();
        r.next_float();
        let Some(held) = held.filter(|s| !s.is_empty()) else {
            return;
        };
        let particle = Options {
            kind: ParticleType::Item,
            data: ParticleData::Item(Box::new(held.clone())),
        };
        let (y_rot, x_rot) = rotation;
        for _ in 0..6 {
            let r = &mut self.level_random;
            let v = [
                (f64::from(r.next_float()) - 0.5) * 0.1,
                f64::from(r.next_float()) * 0.1 + 0.1,
                (f64::from(r.next_float()) - 0.5) * 0.1,
            ];
            let v = y_rotated(x_rotated(v, -x_rot * DEG), -y_rot * DEG);
            let p = [
                (f64::from(r.next_float()) - 0.5) * 0.8,
                f64::from(-r.next_float()) * 0.6 - 0.3,
                1.0 + (f64::from(r.next_float()) - 0.5) * 0.4,
            ];
            let p = y_rotated(p, -body_rot * DEG);
            let at = [p[0] + position[0], p[1] + (eye_y + 1.0), p[2] + position[2]];
            self.add(world, &particle, at, [v[0], v[1] + 0.05, v[2]]);
        }
    }

    /// `Panda.afterSneeze`: the sneeze, before its nose.
    pub fn creature_sneeze(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        eye_y: f64,
        body_rot: f32,
    ) {
        let reach = f64::from(spot.width + 1.0) * 0.5;
        let p = spot.position;
        let x = p[0] - reach * f64::from(mth::sin(f64::from(body_rot * DEG)));
        let z = p[2] + reach * f64::from(mth::cos(f64::from(body_rot * DEG)));
        let at = [x, eye_y - 0.100_000_001_490_116_12, z];
        let vel = [spot.delta[0], 0.0, spot.delta[2]];
        self.add(world, &simple(ParticleType::Sneeze), at, vel);
    }

    /// `Wolf.tick` while it shakes itself dry, past the start: splashes off it, more
    /// as the shake peaks. `shake`: `shakeAnim`.
    pub fn creature_shake(&mut self, world: &World<'_>, spot: EntitySpot, shake: f32) {
        let yt = spot.position[1] as f32;
        let count = (mth::sin(f64::from((shake - 0.4) * PI_F)) * 7.0) as i32;
        for _ in 0..count {
            let r = &mut self.level_random;
            let xo = (r.next_float() * 2.0 - 1.0) * spot.width * 0.5;
            let zo = (r.next_float() * 2.0 - 1.0) * spot.width * 0.5;
            let at = [
                spot.position[0] + f64::from(xo),
                f64::from(yt + 0.8),
                spot.position[2] + f64::from(zo),
            ];
            self.add(world, &simple(ParticleType::Splash), at, spot.delta);
        }
    }

    /// `Sniffer.emitDiggingParticles`: from 85 to 300 ticks into its digging, thirty
    /// pieces of the block it digs in each tick, just below the middle of the block
    /// over it, two and a quarter blocks before it. `rotation`: `(y_rot, x_rot)`;
    /// `drawn`: the state at a place, if it is drawn.
    pub fn creature_sniffer(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        rotation: (f32, f32),
        tick_count: i32,
        start_tick: i32,
        drawn: &dyn Fn([i32; 3]) -> Option<u32>,
    ) {
        let time = ((tick_count as f32 - start_tick as f32) * 50.0) as i64;
        if time <= 1700 || time >= 6000 {
            return;
        }
        let forward = direction_from_rotation(rotation.1, rotation.0);
        let head = [
            mth::floor(position[0] + forward[0] * 2.25),
            mth::floor(position[1] + 0.200_000_002_980_232_24),
            mth::floor(position[2] + forward[2] * 2.25),
        ];
        let Some(below) = drawn([head[0], head[1] - 1, head[2]]) else {
            return;
        };
        let at = [
            f64::from(head[0]) + 0.5,
            f64::from(head[1]) + 0.5 + -0.649_999_976_158_142_1,
            f64::from(head[2]) + 0.5,
        ];
        let particle = block_particle(below);
        for _ in 0..30 {
            self.add(world, &particle, at, [0.0; 3]);
        }
    }

    /// `Warden.clientDiggingParticles`: for the first 90 ticks of digging in or out,
    /// thirty pieces of the block it stands on (`on`, if drawn) each tick, within 0.7
    /// of its feet either way.
    pub fn creature_warden_digs(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        tick_count: i32,
        start_tick: i32,
        on: Option<u32>,
    ) {
        let time = ((tick_count as f32 - start_tick as f32) * 50.0) as i64;
        if time as f32 >= 4500.0 {
            return;
        }
        let Some(on) = on else {
            return;
        };
        let particle = block_particle(on);
        for _ in 0..30 {
            let r = &mut self.level_random;
            let x = position[0] + f64::from(r.next_float() * 1.4 + -0.7);
            let z = position[2] + f64::from(r.next_float() * 1.4 + -0.7);
            self.add(world, &particle, [x, position[1], z], [0.0; 3]);
        }
    }

    /// `Breeze.emitGroundParticles`: `count` pieces of the block it is in or on
    /// (`ground`, if drawn) at the middle of its box, at its feet.
    pub fn creature_breeze_ground(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        width: f32,
        count: i32,
        ground: Option<u32>,
    ) {
        let half = f64::from(width / 2.0);
        let (lo, hi) = (
            [position[0] - half, position[2] - half],
            [position[0] + half, position[2] + half],
        );
        let at = [
            mth::lerp_f64(0.5, lo[0], hi[0]),
            position[1],
            mth::lerp_f64(0.5, lo[1], hi[1]),
        ];
        let Some(ground) = ground else {
            return;
        };
        let particle = block_particle(ground);
        for _ in 0..count {
            self.add(world, &particle, at, [0.0; 3]);
        }
    }

    /// `Breeze.emitJumpTrailParticles`' particles: three pieces of the block it is in
    /// or on, where this tick's motion takes it, a tenth of a block up.
    pub fn creature_breeze_jump(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        movement: [f64; 3],
        ground: u32,
    ) {
        let at = [
            position[0] + movement[0],
            position[1] + movement[1] + 0.100_000_001_490_116_12,
            position[2] + movement[2],
        ];
        let particle = block_particle(ground);
        for _ in 0..3 {
            self.add(world, &particle, at, [0.0; 3]);
        }
    }

    /// `AbstractNautilus.spawnBubbles`: in water, by chance (more the faster it goes),
    /// a bubble from its mouth, spread more the faster.
    pub fn creature_nautilus(
        &mut self,
        world: &World<'_>,
        position: [f64; 3],
        movement: [f64; 3],
        rotation: (f32, f32),
    ) {
        let speed =
            (movement[0] * movement[0] + movement[1] * movement[1] + movement[2] * movement[2])
                .sqrt();
        let chance = (speed * 2.0).clamp(0.150_000_005_960_464_48, 1.0);
        let r = &mut self.level_random;
        if f64::from(r.next_float()) >= chance {
            return;
        }
        let (y_rot, x_rot) = rotation;
        let mouth = view_vector(x_rot.clamp(-10.0, 10.0), y_rot);
        let spread = r.next_double() * 0.8 * (1.0 + speed);
        let dx = (f64::from(r.next_float()) - 0.5) * spread;
        let dy = (f64::from(r.next_float()) - 0.5) * spread;
        let dz = (f64::from(r.next_float()) - 0.5) * spread;
        let at = [
            position[0] - mouth[0] * 1.1,
            position[1] - mouth[1] + 0.25,
            position[2] - mouth[2] * 1.1,
        ];
        self.add(world, &simple(ParticleType::Bubble), at, [dx, dy, dz]);
    }

    /// `OminousItemSpawner.addParticles`: one to three, each from where it is out
    /// towards a place near it.
    pub fn creature_ominous(&mut self, world: &World<'_>, position: [f64; 3]) {
        let count = self.level_random.next_int(3) + 1;
        for _ in 0..count {
            let r = &mut self.level_random;
            let mut from = [0.0; 3];
            for (a, f) in from.iter_mut().enumerate() {
                let (g1, g2) = (r.next_gaussian(), r.next_gaussian());
                *f = position[a] + 0.4 * (g1 - g2);
            }
            let dir = [0, 1, 2].map(|a| from[a] - position[a]);
            self.add(world, &simple(ParticleType::OminousSpawning), position, dir);
        }
    }
}

/// `new BlockParticleOption(BLOCK, state)`.
fn block_particle(state: u32) -> Options {
    Options {
        kind: ParticleType::Block,
        data: ParticleData::Block(state as i32),
    }
}

/// What an entity type throws off in its own ticks, by its class chain.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Source {
    #[default]
    None,
    PrimedTnt,
    MinecartTnt,
    MinecartFurnace,
    AreaEffectCloud,
    Blaze,
    Enderman,
    Endermite,
    GlowSquid,
    Wither,
    Spellcaster,
    Ravager,
    Illusioner,
    EnderDragon,
    /// A slime, magma cube or sulfur cube, with its particle.
    CubeMob(ParticleType),
    /// `AbstractArrow`: how much of its motion water leaves it, and whether it is a
    /// tipped (`Arrow`) or spectral arrow.
    Arrow {
        water_inertia: f32,
        tipped: bool,
        spectral: bool,
    },
    /// `AbstractHurtingProjectile`, with its trail: none (wind charges), the dragon's
    /// breath (a dragon fireball), smoke (the others).
    Hurting(Option<ParticleType>),
    /// `ThrowableProjectile`, with its gravity.
    Throwable(f32),
    ShulkerBullet,
    Firework,
    EyeOfEnder,
    LlamaSpit,
    EvokerFangs,
    Phantom,
    Dolphin,
    Guardian,
    Bee,
    Panda,
    Wolf,
    Sniffer,
    Warden,
    Breeze,
    Nautilus,
    OminousItemSpawner,
}

/// The synched fields only particles read, by type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fields {
    silent: Option<u8>,
    fuse: Option<u8>,
    fuel: Option<u8>,
    radius: Option<u8>,
    waiting: Option<u8>,
    particle: Option<u8>,
    arrow_flags: Option<u8>,
    colour: Option<u8>,
    spell: Option<u8>,
    panda_flags: Option<u8>,
    eat_counter: Option<u8>,
    sneeze_counter: Option<u8>,
}

/// An entity type's particle source and the fields it reads.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Kind {
    pub source: Source,
    fields: Fields,
    /// It falls into water with a splash (`doWaterSplashEffect`): not experience orbs,
    /// and not what never runs `baseTick` (markers, displays, interactions, item
    /// frames and paintings, falling blocks, end crystals, primed TNT, minecarts).
    splashes: bool,
}

impl Kind {
    /// The kind of an exported entity type.
    pub fn of(d: &EntityTypeData) -> Kind {
        let source = if d.is("PrimedTnt") {
            Source::PrimedTnt
        } else if d.is("MinecartTNT") {
            Source::MinecartTnt
        } else if d.is("MinecartFurnace") {
            Source::MinecartFurnace
        } else if d.is("AreaEffectCloud") {
            Source::AreaEffectCloud
        } else if d.is("Blaze") {
            Source::Blaze
        } else if d.is("Enderman") {
            Source::Enderman
        } else if d.is("Endermite") {
            Source::Endermite
        } else if d.is("GlowSquid") {
            Source::GlowSquid
        } else if d.is("WitherBoss") {
            Source::Wither
        } else if d.is("Illusioner") {
            Source::Illusioner
        } else if d.is("SpellcasterIllager") {
            Source::Spellcaster
        } else if d.is("Ravager") {
            Source::Ravager
        } else if d.is("EnderDragon") {
            Source::EnderDragon
        } else if d.is("MagmaCube") {
            Source::CubeMob(ParticleType::Flame)
        } else if d.is("SulfurCube") {
            Source::CubeMob(ParticleType::SulfurCubeGoo)
        } else if d.is("Slime") {
            Source::CubeMob(ParticleType::ItemSlime)
        } else if d.is("AbstractArrow") {
            Source::Arrow {
                water_inertia: if d.is("ThrownTrident") { 0.99 } else { 0.6 },
                tipped: d.is("Arrow"),
                spectral: d.is("SpectralArrow"),
            }
        } else if d.is("AbstractWindCharge") {
            Source::Hurting(None)
        } else if d.is("DragonFireball") {
            Source::Hurting(Some(ParticleType::DragonBreath))
        } else if d.is("AbstractHurtingProjectile") {
            Source::Hurting(Some(ParticleType::Smoke))
        } else if d.is("ThrowableProjectile") {
            Source::Throwable(if d.is("ThrownExperienceBottle") {
                0.07
            } else if d.is("AbstractThrownPotion") {
                0.05
            } else {
                0.03
            })
        } else if d.is("ShulkerBullet") {
            Source::ShulkerBullet
        } else if d.is("FireworkRocketEntity") {
            Source::Firework
        } else if d.is("EyeOfEnder") {
            Source::EyeOfEnder
        } else if d.is("LlamaSpit") {
            Source::LlamaSpit
        } else if d.is("EvokerFangs") {
            Source::EvokerFangs
        } else if d.is("Phantom") {
            Source::Phantom
        } else if d.is("Dolphin") {
            Source::Dolphin
        } else if d.is("Guardian") {
            Source::Guardian
        } else if d.is("Bee") {
            Source::Bee
        } else if d.is("Panda") {
            Source::Panda
        } else if d.is("Wolf") {
            Source::Wolf
        } else if d.is("Sniffer") {
            Source::Sniffer
        } else if d.is("Warden") {
            Source::Warden
        } else if d.is("Breeze") {
            Source::Breeze
        } else if d.is("AbstractNautilus") {
            Source::Nautilus
        } else if d.is("OminousItemSpawner") {
            Source::OminousItemSpawner
        } else {
            Source::None
        };
        let splashes = ![
            "ExperienceOrb",
            "Marker",
            "Display",
            "Interaction",
            "BlockAttachedEntity",
            "FallingBlockEntity",
            "EndCrystal",
            "PrimedTnt",
            "AbstractMinecart",
            // `LightningBolt`'s water splash runs in `entity::lightning::Bolt::tick` so it
            // shares the bolt's own random (`Entity.baseTick` -> `doWaterSplashEffect`).
            "LightningBolt",
        ]
        .iter()
        .any(|c| d.is(c));
        Kind {
            source,
            fields: Fields {
                silent: d.field("Entity.DATA_SILENT"),
                fuse: d.field("PrimedTnt.DATA_FUSE_ID"),
                fuel: d.field("MinecartFurnace.DATA_ID_FUEL"),
                radius: d.field("AreaEffectCloud.DATA_RADIUS"),
                waiting: d.field("AreaEffectCloud.DATA_WAITING"),
                particle: d.field("AreaEffectCloud.DATA_PARTICLE"),
                arrow_flags: d.field("AbstractArrow.ID_FLAGS"),
                colour: d.field("Arrow.ID_EFFECT_COLOR"),
                spell: d.field("SpellcasterIllager.DATA_SPELL_CASTING_ID"),
                panda_flags: d.field("Panda.DATA_ID_FLAGS"),
                eat_counter: d.field("Panda.EAT_COUNTER"),
                sneeze_counter: d.field("Panda.SNEEZE_COUNTER"),
            },
            splashes,
        }
    }
}

/// `EvokerFangs.lifeTicks` when it starts.
const FANGS_LIFE: i32 = 22;
/// `EnderDragonPhase.DYING`.
const DRAGON_DYING: i32 = 9;
/// `Entity.FLAG_INVISIBLE`.
const FLAG_INVISIBLE: u8 = 1 << 5;
/// `AbstractArrow.FLAG_CRIT` and `FLAG_NOPHYSICS`.
const ARROW_CRIT: u8 = 1;
const ARROW_NO_PHYSICS: u8 = 2;
/// `Panda`'s flags: sneezing and sitting.
const PANDA_SNEEZING: u8 = 2;
const PANDA_SITTING: u8 = 8;
/// The entities kept at once: more than a client is ever sent, few enough to bound.
const MAX_CREATURES: usize = 16384;

/// What the client keeps of one entity for its particles.
#[derive(Debug, Clone, PartialEq)]
struct Creature {
    /// `wasTouchingWater`; none before its first tick (`firstTick`).
    was_in_water: Option<bool>,
    silent: bool,
    /// Primed TNT's `DATA_FUSE_ID`, counted down by the client too; a TNT minecart's
    /// `fuse` (lit by entity event 10).
    fuse: i32,
    has_fuel: bool,
    cloud: Option<Box<Cloud>>,
    arrow_flags: u8,
    colour: i32,
    in_ground_time: i32,
    spell: i32,
    /// A ravager's `stunnedTick` (entity event 39).
    stunned: i32,
    /// Evoker fangs' `lifeTicks` once entity event 4 started them.
    fangs: Option<i32>,
    /// The dragon's `dragonDeathTime`, its phase and its dying phase's `time`.
    death_time: i32,
    phase: i32,
    phase_time: i32,
    /// A cube mob's `wasOnGround`.
    was_on_ground: bool,
    panda_flags: u8,
    eat_counter: i32,
    sneeze_counter: i32,
    /// A wolf's `isWet`, `isShaking` and `shakeAnim`.
    wet: bool,
    shaking: bool,
    shake: f32,
    /// A breeze's `jumpTrailStartedTick` and `soundTick`.
    jump_trail: i32,
    sound_tick: i32,
}

impl Creature {
    fn new(source: Source) -> Creature {
        Creature {
            was_in_water: None,
            silent: false,
            fuse: if source == Source::PrimedTnt { 80 } else { -1 },
            has_fuel: false,
            cloud: (source == Source::AreaEffectCloud).then(Box::default),
            arrow_flags: 0,
            colour: -1,
            in_ground_time: 0,
            spell: 0,
            stunned: 0,
            fangs: None,
            death_time: 0,
            phase: 10,
            phase_time: 0,
            was_on_ground: false,
            panda_flags: 0,
            eat_counter: 0,
            sneeze_counter: 0,
            wet: false,
            shaking: false,
            shake: 0.0,
            jump_trail: 0,
            sound_tick: 0,
        }
    }

    /// One synched field.
    fn set(&mut self, f: &Fields, field: u8, value: &DataValue) {
        let is = |id: Option<u8>| id == Some(field);
        match value {
            DataValue::Boolean(b) if is(f.silent) => self.silent = *b,
            DataValue::Boolean(b) if is(f.fuel) => self.has_fuel = *b,
            DataValue::Boolean(b) if is(f.waiting) => {
                if let Some(c) = &mut self.cloud {
                    c.waiting = *b;
                }
            }
            DataValue::Int(n) if is(f.fuse) => self.fuse = *n,
            DataValue::Int(n) if is(f.colour) => self.colour = *n,
            DataValue::Int(n) if is(f.eat_counter) => self.eat_counter = *n,
            DataValue::Int(n) if is(f.sneeze_counter) => self.sneeze_counter = *n,
            DataValue::Float(r) if is(f.radius) => {
                if let Some(c) = &mut self.cloud {
                    c.radius = *r;
                }
            }
            DataValue::Particle(p) if is(f.particle) => {
                if let Some(c) = &mut self.cloud {
                    c.particle = (**p).clone();
                }
            }
            DataValue::Byte(b) if is(f.arrow_flags) => self.arrow_flags = *b as u8,
            DataValue::Byte(b) if is(f.spell) => self.spell = i32::from(*b),
            DataValue::Byte(b) if is(f.panda_flags) => self.panda_flags = *b as u8,
            _ => {}
        }
    }
}

/// The client's side of the entities' particles: what it keeps of each, by entity id.
#[derive(Debug, Default)]
pub struct Creatures {
    states: HashMap<i32, Creature>,
}

/// The local player, as its splash reads it.
#[derive(Debug, Clone, Copy)]
pub struct LocalSplash {
    pub spot: EntitySpot,
}

impl Creatures {
    pub fn clear(&mut self) {
        self.states.clear();
    }

    pub fn removed(&mut self, ids: &[i32]) {
        for id in ids {
            self.states.remove(id);
        }
    }

    fn state(&mut self, id: i32, kind: &Kind) -> Option<&mut Creature> {
        if !self.states.contains_key(&id) && self.states.len() >= MAX_CREATURES {
            return None;
        }
        Some(
            self.states
                .entry(id)
                .or_insert_with(|| Creature::new(kind.source)),
        )
    }

    /// An entity's synched data: what of it particles read.
    pub fn entity_data(&mut self, id: i32, kind: &Kind, values: &[(u8, DataValue)]) {
        let f = kind.fields;
        let read = [
            f.silent,
            f.fuse,
            f.fuel,
            f.radius,
            f.waiting,
            f.particle,
            f.arrow_flags,
            f.colour,
            f.spell,
            f.panda_flags,
            f.eat_counter,
            f.sneeze_counter,
        ];
        if !values.iter().any(|(field, _)| read.contains(&Some(*field))) {
            return;
        }
        if let Some(state) = self.state(id, kind) {
            for (field, value) in values {
                state.set(&f, *field, value);
            }
        }
    }

    /// `handleEntityEvent`s that start what an entity's ticks then do: a TNT
    /// minecart lit (70), evoker fangs closing (4), a ravager stunned (39), a wolf
    /// shaking itself (8) or stopping (56).
    pub fn entity_event(&mut self, id: i32, kind: &Kind, event: u8) {
        let relevant = matches!(
            (kind.source, event),
            (Source::MinecartTnt, 70)
                | (Source::EvokerFangs, 4)
                | (Source::Ravager, 39)
                | (Source::Wolf, 8 | 56)
        );
        if !relevant {
            return;
        }
        let Some(state) = self.state(id, kind) else {
            return;
        };
        match event {
            70 => state.fuse = 80,
            4 => state.fangs = Some(FANGS_LIFE),
            39 => state.stunned = 40,
            8 => {
                state.shaking = true;
                state.shake = 0.0;
            }
            _ => {
                state.shaking = false;
                state.shake = 0.0;
            }
        }
    }
}

/// What a creature tick reads besides the particles' world.
#[derive(Debug)]
pub struct TickView<'a> {
    pub entities: &'a Entities,
    /// The local player: its id and where it is (a guardian may aim at it).
    pub local_id: i32,
    pub local: EntitySpot,
    /// The level's game time as the entities' ticks saw it.
    pub game_time: i64,
    /// `TickRateManager.runsNormally`: while not, only players and what carries one
    /// tick (`isEntityFrozen`).
    pub runs_normally: bool,
}

impl TickView<'_> {
    /// Where an entity is, by id: the local player or another.
    fn spot(&self, id: i32) -> Option<EntitySpot> {
        if id == self.local_id {
            return Some(self.local);
        }
        self.entities.get(id).filter(|e| !e.removed).map(spot)
    }
}

fn spot(e: &Entity) -> EntitySpot {
    EntitySpot {
        position: e.position,
        width: e.size.width,
        height: e.size.height,
        delta: e.delta,
    }
}

/// The same entity where its tick began.
fn old_spot(e: &Entity) -> EntitySpot {
    EntitySpot {
        position: e.old_position,
        ..spot(e)
    }
}

/// A block state that is drawn: one that leaves pieces (not `RenderShape.INVISIBLE`).
fn drawn_state(world: &World<'_>, pos: [i32; 3]) -> Option<u32> {
    let env = world.env.as_ref()?;
    let state = env.state(pos);
    (!super::sources::invisible(env.blocks.name(state))).then_some(state)
}

fn floor3(p: [f64; 3]) -> [i32; 3] {
    p.map(mth::floor)
}

/// `getOnPos` of what has no supporting block: the block a hundred-thousandth below
/// the feet.
fn on_pos(p: [f64; 3]) -> [i32; 3] {
    [
        mth::floor(p[0]),
        mth::floor(p[1] - f64::from(1.0e-5_f32)),
        mth::floor(p[2]),
    ]
}

impl Creatures {
    /// The local player fell into water (`Player.doWaterSplashEffect`; its own tick
    /// found it).
    pub fn local_splash(engine: &mut ParticleEngine, world: &World<'_>, local: LocalSplash) {
        engine.creature_splash(world, local.spot, local.spot.delta);
    }

    /// The entities' own ticks' particles, in the order the entities ticked, after
    /// they ticked.
    pub fn tick(&mut self, engine: &mut ParticleEngine, world: &World<'_>, view: &TickView<'_>) {
        let entities = view.entities;
        self.states
            .retain(|id, _| entities.get(*id).is_some_and(|e| !e.removed));
        for &id in entities.tick_order() {
            if id == view.local_id {
                continue;
            }
            let Some(e) = entities.get(id).filter(|e| !e.removed) else {
                continue;
            };
            if entities.tick_entity_frozen(id, view.runs_normally) {
                continue;
            }
            let kind = e.info.creature;
            if kind.source == Source::None && !kind.splashes {
                continue;
            }
            let Some(state) = self.state(id, &kind) else {
                continue;
            };
            let in_water = world
                .env
                .as_ref()
                .is_some_and(|env| crate::entity::touches_water(env, &e.bounding_box));
            if kind.splashes {
                if state.was_in_water == Some(false) && in_water {
                    // What steers it (a boat's or a ridden mob's rider) sets the speed.
                    let movement = e
                        .passengers
                        .first()
                        .filter(|_| e.info.ride != crate::vehicle::RideKind::None)
                        .and_then(|p| view.spot(*p))
                        .map_or(e.delta, |p| p.delta);
                    engine.creature_splash(world, spot(e), movement);
                }
                state.was_in_water = Some(in_water);
            }
            Self::tick_one(engine, world, view, e, kind.source, state, in_water);
        }
    }

    /// One entity's source.
    fn tick_one(
        engine: &mut ParticleEngine,
        world: &World<'_>,
        view: &TickView<'_>,
        e: &Entity,
        source: Source,
        state: &mut Creature,
        in_water: bool,
    ) {
        let alive = e.health > 0.0;
        let mob = e.mob.as_deref();
        let scale = e.scale.value() as f32;
        match source {
            Source::None => {}
            Source::PrimedTnt => {
                state.fuse -= 1;
                if state.fuse > 0 {
                    engine.creature_above(world, e.position, 0.5, ParticleType::Smoke);
                }
            }
            Source::MinecartTnt => {
                if state.fuse > 0 {
                    state.fuse -= 1;
                    engine.creature_above(world, e.position, 0.5, ParticleType::Smoke);
                }
            }
            Source::MinecartFurnace => {
                if state.has_fuel {
                    engine.creature_furnace_cart(world, e.position);
                }
            }
            Source::AreaEffectCloud => {
                if let Some(cloud) = &state.cloud {
                    engine.creature_cloud(world, e.position, cloud);
                }
            }
            // Before `super.aiStep` moves it on.
            Source::Blaze => engine.creature_blaze(world, old_spot(e), state.silent),
            Source::Enderman => engine.creature_portal(world, old_spot(e), -0.25),
            Source::Endermite => engine.creature_portal(world, spot(e), 0.0),
            Source::GlowSquid => engine.creature_glow(world, spot(e)),
            Source::Wither => {
                let Some(m) = mob else {
                    return;
                };
                let invulnerable = matches!(m.extra, crate::entity::mob::MobExtra::Wither { invuln, .. } if invuln > 0);
                let powered = e.health <= m.max_health / 2.0;
                // `aiStep` comes before this tick turns the body.
                engine.creature_wither(
                    world,
                    e.position,
                    m.body_rot_old,
                    scale,
                    powered,
                    invulnerable,
                );
            }
            Source::Spellcaster | Source::Illusioner => {
                let Some(m) = mob else {
                    return;
                };
                // `Illusioner.aiStep` runs inside `super.tick`, before the spell's.
                let invisible = e.shared_flags & FLAG_INVISIBLE != 0;
                if source == Source::Illusioner
                    && invisible
                    && (m.hurt_time == 1 || e.tick_count % 1200 == 0)
                {
                    engine.creature_illusion(world, spot(e));
                }
                engine.creature_spell(
                    world,
                    e.position,
                    m.body_rot,
                    e.tick_count,
                    scale,
                    state.spell,
                );
            }
            Source::Ravager => {
                if alive
                    && state.stunned > 0
                    && let Some(m) = mob
                {
                    state.stunned -= 1;
                    let size = (e.size.width, e.size.height);
                    engine.creature_stunned(world, e.position, size, m.body_rot_old);
                }
            }
            Source::EnderDragon => {
                let phase = match mob.map(|m| &m.extra) {
                    Some(crate::entity::mob::MobExtra::EnderDragon { phase, .. }) => *phase,
                    _ => state.phase,
                };
                if phase != state.phase {
                    state.phase = phase;
                    state.phase_time = 0;
                }
                if !alive {
                    state.death_time += 1;
                    if (180..=200).contains(&state.death_time) {
                        engine.creature_dragon_blast(
                            world,
                            e.position,
                            ParticleType::ExplosionEmitter,
                        );
                    }
                    engine.creature_dragon_blast(world, e.position, ParticleType::Explosion);
                } else {
                    // `checkCrystals`' look for a crystal.
                    engine.level_random.next_int(10);
                }
                if alive && !e.no_ai && phase == DRAGON_DYING {
                    let time = state.phase_time;
                    state.phase_time += 1;
                    if time % 10 == 0 {
                        engine.creature_dragon_blast(
                            world,
                            e.position,
                            ParticleType::ExplosionEmitter,
                        );
                    }
                }
            }
            Source::CubeMob(kind) => {
                if e.on_ground && !state.was_on_ground {
                    engine.creature_landing(world, e.position, e.size.width, Some(kind));
                }
                state.was_on_ground = e.on_ground;
            }
            Source::Arrow {
                water_inertia,
                tipped,
                spectral,
            } => {
                if let Some(start) = e.projectile.as_deref().map(|p| p.start) {
                    let physics = state.arrow_flags & ARROW_NO_PHYSICS == 0;
                    if start.in_ground && physics {
                        state.in_ground_time += 1;
                    } else {
                        state.in_ground_time = 0;
                        let water = start.in_water.then_some(water_inertia);
                        let crit = state.arrow_flags & ARROW_CRIT != 0;
                        engine.creature_arrow_flight(
                            world,
                            start.position,
                            start.delta,
                            water,
                            crit,
                        );
                    }
                }
                if tipped {
                    if !e.in_ground {
                        engine.creature_tipped(world, spot(e), state.colour, 2);
                    } else if state.in_ground_time % 5 == 0 {
                        engine.creature_tipped(world, spot(e), state.colour, 1);
                    }
                }
                if spectral && !e.in_ground {
                    engine.creature_spectral(world, e.position);
                }
            }
            Source::Hurting(trail) => {
                if let Some(start) = e.projectile.as_deref().map(|p| p.start)
                    && start.in_water
                {
                    engine.creature_bubbles(world, start.position, start.delta);
                }
                let particle = trail.map(|kind| match kind {
                    ParticleType::DragonBreath => Options {
                        kind,
                        data: ParticleData::Power(1.0),
                    },
                    kind => simple(kind),
                });
                if let Some(particle) = particle {
                    engine.creature_trail(world, e.position, &particle);
                }
            }
            Source::Throwable(gravity) => {
                if let Some(start) = e.projectile.as_deref().map(|p| p.start)
                    && start.in_water
                {
                    let mut movement = start.delta;
                    if !e.no_gravity {
                        movement[1] += -f64::from(gravity);
                    }
                    engine.creature_bubbles(world, start.position, movement);
                }
            }
            Source::ShulkerBullet => {
                let (from, movement) = e.bullet_trail();
                engine.creature_bullet(world, from, movement);
            }
            Source::Firework => engine.creature_rocket(world, e.position, e.delta),
            Source::EyeOfEnder => engine.creature_eye(world, e.position, e.delta, in_water),
            // Made as it is added ([`Creatures::added`]).
            Source::LlamaSpit => {}
            Source::EvokerFangs => {
                if let Some(life) = &mut state.fangs {
                    *life -= 1;
                    if *life == 14 {
                        engine.creature_fangs(world, e.position, e.size.width);
                    }
                }
            }
            Source::Phantom => engine.creature_phantom(world, spot(e), e.id, e.tick_count, e.y_rot),
            Source::Dolphin => {
                let d = e.delta;
                let fast = d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > 0.03;
                if !e.no_ai
                    && in_water
                    && fast
                    && let Some(m) = mob
                {
                    let view = view_vector(e.old_rot.1, m.head_rot_old);
                    engine.creature_dolphin(world, e.position, view, e.y_rot);
                }
            }
            Source::Guardian => {
                let Some(m) = mob else {
                    return;
                };
                let crate::entity::mob::MobExtra::Guardian {
                    elder,
                    moving,
                    attack_target,
                    attack_time,
                    ..
                } = m.extra
                else {
                    return;
                };
                if !alive {
                    return;
                }
                let eye_y = e.old_position[1] + (e.eye_y() - e.position[1]);
                let beam = (attack_target != 0)
                    .then(|| view.spot(attack_target))
                    .flatten()
                    .map(|t| Beam {
                        progress: attack_time as f32 / if elder { 60.0 } else { 80.0 },
                        target: [
                            t.position[0],
                            t.position[1] + f64::from(t.height) * 0.5,
                            t.position[2],
                        ],
                    });
                let look = view_vector(e.old_rot.1, m.head_rot_old);
                engine.creature_guardian(
                    world,
                    old_spot(e),
                    eye_y,
                    look,
                    in_water,
                    moving,
                    beam,
                    e.on_ground,
                );
            }
            Source::Bee => {
                if matches!(
                    mob.map(|m| &m.extra),
                    Some(crate::entity::mob::MobExtra::Bee {
                        has_nectar: true,
                        ..
                    })
                ) {
                    engine.creature_bee(world, spot(e));
                }
            }
            Source::Panda => {
                let Some(m) = mob else {
                    return;
                };
                if state.panda_flags & PANDA_SNEEZING != 0 {
                    state.sneeze_counter += 1;
                    if state.sneeze_counter > 20 {
                        state.panda_flags &= !PANDA_SNEEZING;
                        state.sneeze_counter = 0;
                        engine.creature_sneeze(world, spot(e), e.eye_y(), m.body_rot);
                    }
                }
                // `handleEating` (thunder, which scares a worried panda, isn't read).
                let sitting = state.panda_flags & PANDA_SITTING != 0;
                let held = &m.held[0];
                let has_food = held.item != 0 && held.count > 0;
                if state.eat_counter <= 0 && sitting && has_food {
                    if engine.level_random.next_int(80) == 1 {
                        state.eat_counter = 1;
                    }
                } else if !has_food || !sitting {
                    state.eat_counter = 0;
                }
                if state.eat_counter > 0 {
                    let stack = ItemStack {
                        item: held.item,
                        count: held.count.max(1),
                        ..ItemStack::default()
                    };
                    let rotation = (e.y_rot, e.x_rot);
                    engine.creature_panda_eats(
                        world,
                        e.position,
                        e.eye_y(),
                        rotation,
                        m.body_rot,
                        state.eat_counter,
                        Some(&stack),
                    );
                    state.eat_counter += 1;
                }
            }
            Source::Wolf => {
                if !alive {
                    return;
                }
                if in_water {
                    state.wet = true;
                } else if state.shaking {
                    if state.shake == 0.0 {
                        engine.level_random.next_float();
                        engine.level_random.next_float();
                    }
                    let old = state.shake;
                    state.shake += 0.05;
                    if old >= 2.0 {
                        state.wet = false;
                        state.shaking = false;
                        state.shake = 0.0;
                    }
                    if state.shake > 0.4 {
                        engine.creature_shake(world, spot(e), state.shake);
                    }
                }
            }
            Source::Sniffer => {
                let Some(m) = mob else {
                    return;
                };
                if let crate::entity::mob::MobExtra::Sniffer {
                    digging, state: 5, ..
                } = m.extra
                {
                    // Before `super.tick`: where it was, turned as it was.
                    let drawn = |p: [i32; 3]| drawn_state(world, p);
                    engine.creature_sniffer(
                        world,
                        e.old_position,
                        e.old_rot,
                        e.tick_count,
                        digging.start_tick,
                        &drawn,
                    );
                }
            }
            Source::Warden => {
                let Some(m) = mob else {
                    return;
                };
                let crate::entity::mob::MobExtra::Warden {
                    digging,
                    emerge,
                    anger,
                    ..
                } = m.extra
                else {
                    return;
                };
                // The heartbeat's pitch (`getHeartBeatDelay`, `getVoicePitch`).
                let fraction = (anger as f32 / 80.0).clamp(0.0, 1.0);
                let delay = 40 - mth::floor_f32(fraction * 30.0);
                if e.tick_count % delay == 0 && !state.silent {
                    engine.level_random.next_float();
                    engine.level_random.next_float();
                }
                let anim = match e.pose {
                    crate::entity::pose::EMERGING => emerge,
                    crate::entity::pose::DIGGING => digging,
                    _ => return,
                };
                let on = drawn_state(world, on_pos(e.position));
                engine.creature_warden_digs(world, e.position, e.tick_count, anim.start_tick, on);
            }
            Source::Breeze => {
                // Before `super.tick`: where it was.
                let p = e.old_position;
                // `getInBlockState`, or `getBlockStateOn` where that is air.
                let ground = world.env.as_ref().map(|env| {
                    let inside = env.state(floor3(p));
                    if env.blocks.is_air(inside) {
                        env.state(on_pos(p))
                    } else {
                        inside
                    }
                });
                let drawn = ground.filter(|s| {
                    world
                        .env
                        .as_ref()
                        .is_some_and(|env| !super::sources::invisible(env.blocks.name(*s)))
                });
                let width = e.size.width;
                let riding = e.vehicle.is_some();
                use crate::entity::pose;
                match e.pose {
                    pose::SHOOTING | pose::INHALING | pose::STANDING => {
                        state.jump_trail = 0;
                        let count = 1 + engine.level_random.next_int(1);
                        if !riding {
                            engine.creature_breeze_ground(world, p, width, count, drawn);
                        }
                    }
                    pose::SLIDING => {
                        if !riding {
                            engine.creature_breeze_ground(world, p, width, 20, drawn);
                        }
                    }
                    pose::LONG_JUMPING => {
                        state.jump_trail += 1;
                        if state.jump_trail <= 5
                            && let Some(ground) = ground
                        {
                            engine.creature_breeze_jump(world, p, e.delta, ground);
                        }
                    }
                    _ => {}
                }
                if state.sound_tick == 0 {
                    state.sound_tick = engine.level_random.next_int(80) + 1;
                } else {
                    state.sound_tick -= 1;
                    if state.sound_tick == 0 {
                        engine.level_random.next_float();
                        engine.level_random.next_float();
                    }
                }
            }
            Source::Nautilus => {
                if in_water {
                    engine.creature_nautilus(world, e.position, e.delta, (e.y_rot, e.x_rot));
                }
            }
            Source::OminousItemSpawner => {
                if view.game_time % 5 == 0 {
                    engine.creature_ominous(world, e.position);
                }
            }
        }
    }

    /// An entity just added (`recreateFromPacket`): llama spit's spits.
    pub fn added(engine: &mut ParticleEngine, world: &World<'_>, e: &Entity) {
        if e.info.creature.source == Source::LlamaSpit {
            engine.creature_spit(world, e.position, e.delta);
        }
    }
}
