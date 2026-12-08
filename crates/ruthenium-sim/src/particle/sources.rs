//! Where particles come from: the server's `level_particles` packet, level events,
//! explosions, blocks being broken, and what entities throw off.

use ruthenium_data::v26_3::registries::{Item, ParticleType};
use ruthenium_javamath::mth;
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::packets::ParticleStatus;
use ruthenium_protocol::packets::play::ExplosionEffects;
use ruthenium_protocol::particle::{
    LevelParticles, Particle as Options, ParticleData, Randomization,
};

use super::engine::{EntitySpot, ParticleEngine, TrackedExplosion, leaves_pieces};
use super::piece::{Particle, World};
use crate::direction::Direction;
use crate::shape::Axis;

/// `ClientExplosionTracker.MAX_PARTICLES_PER_TICK`.
const MAX_EXPLOSION_PARTICLES_PER_TICK: i32 = 512;
/// Explosions tracked within one tick: what a tick's packets could reasonably bring.
const MAX_TRACKED_EXPLOSIONS: usize = 256;

/// Blocks that are not drawn (`RenderShape.INVISIBLE`): breaking and running on them
/// throws nothing off.
pub(super) fn invisible(name: &str) -> bool {
    matches!(
        name,
        "minecraft:air"
            | "minecraft:cave_air"
            | "minecraft:void_air"
            | "minecraft:water"
            | "minecraft:lava"
            | "minecraft:bubble_column"
            | "minecraft:barrier"
            | "minecraft:light"
            | "minecraft:structure_void"
            | "minecraft:moving_piston"
            | "minecraft:end_portal"
            | "minecraft:end_gateway"
    )
}

fn item_particle(item: Item) -> Options {
    Options {
        kind: ParticleType::Item,
        data: ParticleData::Item(Box::new(ItemStack {
            item: item as i32,
            count: 1,
            ..ItemStack::default()
        })),
    }
}

impl ParticleEngine {
    /// `ClientPacketListener.handleParticleEvent`: one particle moving as told for a
    /// count of 0; else that many, spread around the place and given speeds by bell
    /// curves, or evenly within the box from the place.
    pub fn level_particles(&mut self, world: &World<'_>, p: &LevelParticles) {
        let (limiter, show) = (p.override_limiter, p.always_show);
        if p.count == 0 {
            // Floats multiplied as floats.
            let vel = [0, 1, 2].map(|i| f64::from(p.max_speed[i] * p.dist[i]));
            self.add_with(world, &p.particle, limiter, show, p.position, vel);
            return;
        }
        let dist = p.dist.map(f64::from);
        let speed = p.max_speed.map(f64::from);
        for _ in 0..p.count {
            // Vanilla goes on to the packet's count; what the engine cannot take in
            // would only be made to be dropped.
            if self.queue_full() || !self.enabled() {
                break;
            }
            let r = &mut self.level_random;
            let (offset, vel) = match p.randomization {
                Randomization::Default => {
                    let offset = [0, 1, 2].map(|i| r.next_gaussian() * dist[i]);
                    let vel = [0, 1, 2].map(|i| r.next_gaussian() * speed[i]);
                    (offset, vel)
                }
                kind => {
                    let offset = [0, 1, 2].map(|i| r.next_double() * dist[i]);
                    let mut vel = speed;
                    if kind == Randomization::AlternativeWithSpeed {
                        for v in &mut vel {
                            *v *= r.next_double();
                        }
                    }
                    (offset, vel)
                }
            };
            let pos = [0, 1, 2].map(|i| p.position[i] + offset[i]);
            self.add_with(world, &p.particle, limiter, show, pos, vel);
        }
    }

    /// `handleExplosion`'s particles: the explosion's own at its centre, and its blocks'
    /// in the level's next tick.
    pub fn explosion(&mut self, world: &World<'_>, e: &ExplosionEffects) {
        self.add(world, &e.particle, e.center, [1.0, 0.0, 0.0]);
        if !e.block_particles.is_empty()
            && self.enabled()
            && self.explosions.len() < MAX_TRACKED_EXPLOSIONS
        {
            self.explosions.push(TrackedExplosion {
                center: e.center,
                radius: e.radius,
                block_count: e.block_count,
                particles: e.block_particles.clone(),
            });
        }
    }

    /// `ClientExplosionTracker.tick`, part of the level's tick: with the Particles option
    /// at All, as many particles as the tick's explosions broke blocks, 512 at most, each
    /// from an explosion picked by its share of the blocks.
    pub fn tick_explosions(&mut self, world: &World<'_>) {
        let explosions = std::mem::take(&mut self.explosions);
        if self.status() != ParticleStatus::All {
            return;
        }
        let total: i64 = explosions
            .iter()
            .map(|e| i64::from(e.block_count.max(0)))
            .sum();
        let total = total.min(i64::from(i32::MAX)) as i32;
        for _ in 0..total.min(MAX_EXPLOSION_PARTICLES_PER_TICK) {
            let mut selection = self.level_random.next_int(total);
            let picked = explosions.iter().find(|e| {
                selection -= e.block_count.max(0);
                selection < 0
            });
            if let Some(e) = picked {
                self.explosion_piece(world, e);
            }
        }
    }

    /// One particle out of an explosion's blocks: from a random place in its ball, if
    /// that is in air, flying outwards, faster from nearer the centre.
    fn explosion_piece(&mut self, world: &World<'_>, e: &TrackedExplosion) {
        let r = &mut self.level_random;
        let v = [0, 1, 2].map(|_| f64::from(r.next_float() * 2.0 - 1.0));
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let direction = if length < f64::from(1.0e-5_f32) {
            [0.0; 3]
        } else {
            v.map(|c| c / length)
        };
        let radius = mth::java_cbrt(f64::from(r.next_float())) as f32 * e.radius;
        let local = direction.map(|c| c * f64::from(radius));
        let at = [0, 1, 2].map(|i| mth::floor(e.center[i] + local[i]));
        let state = world.level.block(at[0], at[1], at[2]);
        let air = world
            .env
            .as_ref()
            .map_or(state == 0, |env| env.blocks.is_air(state));
        if !air {
            return;
        }
        let (a, b) = (r.next_float(), r.next_float());
        let speed = 0.5 / (radius / e.radius + 0.1) * a * b + 0.3;
        let weights: i64 = e.particles.iter().map(|p| i64::from(p.weight.max(0))).sum();
        if weights <= 0 || weights > i64::from(i32::MAX) {
            return;
        }
        let mut selection = r.next_int(weights as i32);
        let Some(info) = e.particles.iter().find(|p| {
            selection -= p.weight.max(0);
            selection < 0
        }) else {
            return;
        };
        let pos = [0, 1, 2].map(|i| e.center[i] + local[i] * f64::from(info.scaling));
        let vel = direction.map(|c| c * f64::from(speed * info.speed));
        self.add(world, &info.particle, pos, vel);
    }

    /// `ClientLevel.addDestroyBlockEffect`: the block's outline, box by box, filled with
    /// pieces a quarter of a block apart (two each way at least), each flying out from
    /// its box's middle. Made whatever the Particles option says.
    pub fn destroy_block(&mut self, world: &World<'_>, pos: [i32; 3], state: u32) {
        let Some(env) = &world.env else {
            return;
        };
        if !self.enabled() || !leaves_pieces(world, state) {
            return;
        }
        // The outline as nothing in particular sees it (`getShape(level, pos)`).
        let Some(placed) = env.level.outline(env.blocks, state, pos, "") else {
            return;
        };
        let origin = pos.map(f64::from);
        for cells in placed.shape.boxes() {
            let lo = [0, 1, 2].map(|i| placed.local(Axis::ALL[i], cells[i]));
            let hi = [0, 1, 2].map(|i| placed.local(Axis::ALL[i], cells[i + 3]));
            let width = [0, 1, 2].map(|i| (hi[i] - lo[i]).min(1.0));
            let count = width.map(|w| mth::ceil(w / 0.25).max(2));
            for xx in 0..count[0] {
                for yy in 0..count[1] {
                    for zz in 0..count[2] {
                        let rel = [
                            (f64::from(xx) + 0.5) / f64::from(count[0]),
                            (f64::from(yy) + 0.5) / f64::from(count[1]),
                            (f64::from(zz) + 0.5) / f64::from(count[2]),
                        ];
                        let at = [0, 1, 2].map(|i| origin[i] + (rel[i] * width[i] + lo[i]));
                        let vel = rel.map(|r| r - 0.5);
                        let seed = self.next_particle_seed();
                        self.add_quad(Particle::terrain(seed, at, vel, state, pos));
                    }
                }
            }
        }
    }

    /// `ClientLevel.addBreakingBlockEffects`'s particle: one small, slow piece of the
    /// block at `pos`, a tenth of a block off the face being hit.
    pub fn crack(&mut self, world: &World<'_>, pos: [i32; 3], face: Direction) {
        let Some(env) = &world.env else {
            return;
        };
        let state = env.state(pos);
        if !self.enabled()
            || env.blocks.is_air(state)
            || invisible(env.blocks.name(state))
            || !leaves_pieces(world, state)
        {
            return;
        }
        let Some(bounds) = env
            .level
            .outline(env.blocks, state, pos, "")
            .and_then(|placed| local_bounds(&placed))
        else {
            return;
        };
        let (lo, hi) = bounds;
        let r = &mut self.level_random;
        let mut at = [0, 1, 2].map(|i| {
            f64::from(pos[i]) + r.next_double() * (hi[i] - lo[i] - INSET * 2.0) + INSET + lo[i]
        });
        let (axis, positive) = match face {
            Direction::Down => (1, false),
            Direction::Up => (1, true),
            Direction::North => (2, false),
            Direction::South => (2, true),
            Direction::West => (0, false),
            Direction::East => (0, true),
        };
        at[axis] = if positive {
            f64::from(pos[axis]) + hi[axis] + INSET
        } else {
            f64::from(pos[axis]) + lo[axis] - INSET
        };
        let seed = self.next_particle_seed();
        let mut p = Particle::terrain(seed, at, [0.0; 3], state, pos);
        p.set_power(0.2);
        p.scale(0.6);
        self.add_quad(p);
    }

    /// `LevelEventHandler.levelEvent`'s particles.
    pub fn level_event(&mut self, world: &World<'_>, event: i32, pos: [i32; 3], data: i32) {
        self.level_event_in(world, event, pos, data, super::events::Drip::default());
    }

    /// The same with what a dripstone drips where the event is (`drip`).
    pub fn level_event_in(
        &mut self,
        world: &World<'_>,
        event: i32,
        pos: [i32; 3],
        data: i32,
        drip: super::events::Drip,
    ) {
        use ParticleType as T;
        let corner = pos.map(f64::from);
        let simple = Options::simple;
        match event {
            // Lava put out: large smoke over the block (after the sound's pitch).
            1501 => {
                self.local_sound(2);
                for _ in 0..8 {
                    let r = &mut self.level_random;
                    let at = [
                        corner[0] + r.next_double(),
                        corner[1] + 1.2,
                        corner[2] + r.next_double(),
                    ];
                    self.add(world, &simple(T::LargeSmoke), at, [0.0; 3]);
                }
            }
            // A redstone torch burnt out: smoke in the block's middle.
            1502 => {
                self.local_sound(2);
                for _ in 0..5 {
                    let r = &mut self.level_random;
                    let at = corner.map(|c| c + r.next_double() * 0.6 + 0.2);
                    self.add(world, &simple(T::Smoke), at, [0.0; 3]);
                }
            }
            // An eye set into a portal frame (after its sound).
            1503 => {
                self.local_sound(0);
                for _ in 0..16 {
                    let r = &mut self.level_random;
                    let x = corner[0] + (5.0 + r.next_double() * 6.0) / 16.0;
                    let z = corner[2] + (5.0 + r.next_double() * 6.0) / 16.0;
                    let at = [x, corner[1] + 0.8125, z];
                    self.add(world, &simple(T::Smoke), at, [0.0; 3]);
                }
            }
            // A dispenser's smoke, out of the face it shoots from.
            2000 => self.shoot(world, pos, data, T::Smoke),
            // A block broken (2001, after its sound), or brushed away (2014).
            2001 | 2014 => {
                if let Ok(state) = u32::try_from(data) {
                    let air = world
                        .env
                        .as_ref()
                        .map_or(state == 0, |env| env.blocks.is_air(state));
                    if event == 2001 && !air {
                        self.local_sound(0);
                    }
                    self.destroy_block(world, pos, state);
                }
            }
            2002 => self.potion_splash(world, T::Effect, pos, data),
            2007 => self.potion_splash(world, T::InstantEffect, pos, data),
            // An eye of ender breaks: its pieces, and two rings of portal particles
            // five blocks out drawn in to it.
            2003 => {
                let at = [corner[0] + 0.5, corner[1], corner[2] + 0.5];
                self.item_burst(world, Item::EnderEye, at);
                let portal = simple(T::Portal);
                let mut angle = 0.0_f64;
                while angle < std::f64::consts::TAU {
                    let (cos, sin) = (mth::java_cos(angle), mth::java_sin(angle));
                    let from = [at[0] + cos * 5.0, at[1] - 0.4, at[2] + sin * 5.0];
                    self.add(world, &portal, from, [cos * -5.0, 0.0, sin * -5.0]);
                    self.add(world, &portal, from, [cos * -7.0, 0.0, sin * -7.0]);
                    angle += std::f64::consts::PI / 20.0;
                }
            }
            // A spawner spawns: smoke and flames.
            2004 => {
                for _ in 0..20 {
                    let r = &mut self.level_random;
                    let at = corner.map(|c| c + 0.5 + (r.next_double() - 0.5) * 2.0);
                    self.add(world, &simple(T::Smoke), at, [0.0; 3]);
                    self.add(world, &simple(T::Flame), at, [0.0; 3]);
                }
            }
            2008 => {
                let at = corner.map(|c| c + 0.5);
                self.add(world, &simple(T::Explosion), at, [0.0; 3]);
            }
            2009 => {
                for _ in 0..8 {
                    let r = &mut self.level_random;
                    let at = [
                        corner[0] + r.next_double(),
                        corner[1] + 1.2,
                        corner[2] + r.next_double(),
                    ];
                    self.add(world, &simple(T::Cloud), at, [0.0; 3]);
                }
            }
            // A mace's smash: pillars of the block's dust, in a heap and in a ring.
            2013 => self.smash(world, pos, data),
            // A block being hit by something other than the player's own hands.
            2019 | 2020 => {
                let face = Direction::ALL[data.clamp(0, 5) as usize];
                self.crack(world, pos, face);
            }
            3000 => {
                let at = corner.map(|c| c + 0.5);
                let emitter = simple(T::ExplosionEmitter);
                self.add_with(world, &emitter, true, true, at, [0.0; 3]);
                self.local_sound(2);
            }
            _ => self.more_level_event(world, event, pos, data, drip),
        }
    }

    /// `shootParticles`: ten out of the middle of a block's face (`data`: the face).
    pub(super) fn shoot(
        &mut self,
        world: &World<'_>,
        pos: [i32; 3],
        data: i32,
        kind: ParticleType,
    ) {
        let face = Direction::ALL[data.rem_euclid(6) as usize];
        let normal = face.normal().map(f64::from);
        let corner = pos.map(f64::from);
        for _ in 0..10 {
            let r = &mut self.level_random;
            let power = r.next_double() * 0.2 + 0.01;
            // Across the face: x spreads along the face's z and z along its x.
            let across = [normal[2], normal[1], normal[0]];
            let at = [0, 1, 2].map(|i| {
                corner[i]
                    + normal[i] * 0.6
                    + 0.5
                    + normal[i] * 0.01
                    + (r.next_double() - 0.5) * across[i] * 0.5
            });
            let vel = [0, 1, 2].map(|i| normal[i] * power + r.next_gaussian() * 0.01);
            self.add(world, &Options::simple(kind), at, vel);
        }
    }

    /// Eight pieces of an item bursting from a place (a potion's bottle, an eye).
    fn item_burst(&mut self, world: &World<'_>, item: Item, at: [f64; 3]) {
        let particle = item_particle(item);
        for _ in 0..8 {
            let r = &mut self.level_random;
            let vel = [
                r.next_gaussian() * 0.15,
                r.next_double() * 0.2,
                r.next_gaussian() * 0.15,
            ];
            self.add(world, &particle, at, vel);
        }
    }

    /// `potionSplashParticles`: the bottle's pieces, and a hundred effect particles of
    /// the potion's colour (`data`) spreading out over the ground.
    fn potion_splash(&mut self, world: &World<'_>, kind: ParticleType, pos: [i32; 3], data: i32) {
        let at = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]),
            f64::from(pos[2]) + 0.5,
        ];
        self.item_burst(world, Item::SplashPotion, at);
        let rgb = [16, 8, 0].map(|shift| ((data >> shift) & 0xFF) as f32 / 255.0);
        for _ in 0..100 {
            let r = &mut self.level_random;
            let dist = r.next_double() * 4.0;
            let angle = r.next_double() * std::f64::consts::PI * 2.0;
            let vx = mth::java_cos(angle) * dist;
            let vy = 0.01 + r.next_double() * 0.5;
            let vz = mth::java_sin(angle) * dist;
            let brightness = 0.75 + r.next_float() * 0.25;
            // `ARGB.colorFromFloat`: the option keeps whole 255ths.
            let c = rgb.map(|c| mth::floor_f32(c * brightness * 255.0) & 0xFF);
            let particle = Options {
                kind,
                data: ParticleData::Spell {
                    colour: (0xFF << 24) | c[0] << 16 | c[1] << 8 | c[2],
                    power: dist as f32,
                },
            };
            let from = [at[0] + vx * 0.1, at[1] + 0.3, at[2] + vz * 0.1];
            self.add(world, &particle, from, [vx, vy, vz]);
        }
    }

    /// `ParticleUtils.spawnSmashAttackParticles`.
    fn smash(&mut self, world: &World<'_>, pos: [i32; 3], count: i32) {
        let center = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + 1.0,
            f64::from(pos[2]) + 0.5,
        ];
        let state = world.level.block(pos[0], pos[1], pos[2]);
        let particle = Options {
            kind: ParticleType::DustPillar,
            data: ParticleData::Block(state as i32),
        };
        // A count from the server: no more than could ever be shown.
        let count = count.clamp(0, 4096) as f32;
        let mut i = 0;
        while (i as f32) < count / 3.0 {
            let r = &mut self.level_random;
            let x = center[0] + r.next_gaussian() / 2.0;
            let z = center[2] + r.next_gaussian() / 2.0;
            let vel = [0, 1, 2].map(|_| r.next_gaussian() * f64::from(0.2_f32));
            self.add(world, &particle, [x, center[1], z], vel);
            i += 1;
        }
        let mut i = 0;
        while (i as f32) < count / 1.5 {
            let r = &mut self.level_random;
            let x = center[0] + 3.5 * mth::java_cos(f64::from(i)) + r.next_gaussian() / 2.0;
            let z = center[2] + 3.5 * mth::java_sin(f64::from(i)) + r.next_gaussian() / 2.0;
            let vel = [0, 1, 2].map(|_| r.next_gaussian() * f64::from(0.05_f32));
            self.add(world, &particle, [x, center[1], z], vel);
            i += 1;
        }
    }

    /// `LivingEntity.makePoofParticles` (entity event 60, a death): twenty poofs around
    /// the entity.
    pub fn death_poof(&mut self, world: &World<'_>, spot: EntitySpot) {
        for _ in 0..20 {
            let r = &mut self.level_random;
            let vel = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
            let x = (2.0 * r.next_double() - 1.0) * 1.0;
            let y = r.next_double();
            let z = (2.0 * r.next_double() - 1.0) * 1.0;
            let at = spot.at([x, y, z]);
            let pos = [0, 1, 2].map(|i| at[i] - vel[i] * 10.0);
            self.add(world, &Options::simple(ParticleType::Poof), pos, vel);
        }
    }

    /// `LivingEntity.spawnItemParticles`: `count` pieces of an item from before the
    /// entity's mouth (eating, and an item that breaks).
    pub fn item_pieces(
        &mut self,
        world: &World<'_>,
        eye: [f64; 3],
        rotation: (f32, f32),
        stack: &ItemStack,
        count: u32,
    ) {
        if stack.is_empty() {
            return;
        }
        let particle = Options {
            kind: ParticleType::Item,
            data: ParticleData::Item(Box::new(stack.clone())),
        };
        let (y_rot, x_rot) = rotation;
        let turn =
            |v: [f64; 3]| y_rotated(x_rotated(v, -x_rot * 0.017_453_292), -y_rot * 0.017_453_292);
        for _ in 0..count.min(64) {
            let r = &mut self.level_random;
            let d = [
                (f64::from(r.next_float()) - 0.5) * 0.1,
                f64::from(r.next_float()) * 0.1 + 0.1,
                0.0,
            ];
            let d = turn(d);
            let y1 = f64::from(-r.next_float()) * 0.6 - 0.3;
            let p = [(f64::from(r.next_float()) - 0.5) * 0.3, y1, 0.6];
            let p = turn(p);
            let at = [p[0] + eye[0], p[1] + eye[1], p[2] + eye[2]];
            self.add(world, &particle, at, [d[0], d[1] + 0.05, d[2]]);
        }
    }

    /// `Entity.spawnSprintParticle`: a piece of the block run on, at the runner's feet,
    /// thrown up and back. `on` is the block it stands on.
    pub fn sprint(&mut self, world: &World<'_>, spot: EntitySpot, on: [i32; 3]) {
        let Some(env) = &world.env else {
            return;
        };
        let state = env.state(on);
        if invisible(env.blocks.name(state)) {
            return;
        }
        let r = &mut self.level_random;
        let width = f64::from(spot.width);
        let mut x = spot.position[0] + (r.next_double() - 0.5) * width;
        let mut z = spot.position[2] + (r.next_double() - 0.5) * width;
        if mth::floor(spot.position[0]) != on[0] {
            x = x.clamp(f64::from(on[0]), f64::from(on[0]) + 1.0);
        }
        if mth::floor(spot.position[2]) != on[2] {
            z = z.clamp(f64::from(on[2]), f64::from(on[2]) + 1.0);
        }
        let particle = Options {
            kind: ParticleType::Block,
            data: ParticleData::Block(state as i32),
        };
        let at = [x, spot.position[1] + 0.1, z];
        let vel = [spot.delta[0] * -4.0, 1.5, spot.delta[2] * -4.0];
        self.add(world, &particle, at, vel);
    }

    /// `LivingEntity.tickEffects` on the client: one tick's chance (one in four; one in
    /// fifteen for the invisible; a fifth of that for ambient effects) of one of the
    /// entity's effect particles somewhere in its box.
    pub fn effect_tick(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        particles: &[Options],
        ambient: bool,
        invisible: bool,
    ) {
        if particles.is_empty() || !self.enabled() {
            return;
        }
        let bound = if invisible { 15 } else { 4 };
        let factor = if ambient { 5 } else { 1 };
        let r = &mut self.level_random;
        if r.next_int(bound * factor) != 0 {
            return;
        }
        let particle =
            &particles[r.next_int(particles.len().min(i32::MAX as usize) as i32) as usize];
        let x = (2.0 * r.next_double() - 1.0) * 0.5;
        let y = r.next_double();
        let z = (2.0 * r.next_double() - 1.0) * 0.5;
        self.add(world, particle, spot.at([x, y, z]), [1.0; 3]);
    }
}

/// How far inside a block's bounds, and off its face, a crack's particle is made.
const INSET: f64 = 0.1_f32 as f64;

/// A placed shape's bounds from its block's corner (`bounds()` of the shape as the block
/// gives it).
fn local_bounds(placed: &crate::shape::Placed<'_>) -> Option<([f64; 3], [f64; 3])> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for cells in placed.shape.boxes() {
        for i in 0..3 {
            lo[i] = lo[i].min(placed.local(Axis::ALL[i], cells[i]));
            hi[i] = hi[i].max(placed.local(Axis::ALL[i], cells[i + 3]));
        }
    }
    (lo[0] <= hi[0]).then_some((lo, hi))
}

/// `Vec3.xRot` and `yRot`: turned about the x and the y axis, by the sine table.
pub(super) fn x_rotated(v: [f64; 3], radians: f32) -> [f64; 3] {
    let (cos, sin) = (
        f64::from(mth::cos(f64::from(radians))),
        f64::from(mth::sin(f64::from(radians))),
    );
    [v[0], v[1] * cos + v[2] * sin, v[2] * cos - v[1] * sin]
}

pub(super) fn y_rotated(v: [f64; 3], radians: f32) -> [f64; 3] {
    let (cos, sin) = (
        f64::from(mth::cos(f64::from(radians))),
        f64::from(mth::sin(f64::from(radians))),
    );
    [v[0] * cos + v[2] * sin, v[1], v[2] * cos - v[0] * sin]
}
