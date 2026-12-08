//! What events make: the level events the server sends (`LevelEventHandler.levelEvent`),
//! what entities do when an entity event reaches them (each class's
//! `handleEntityEvent`), a firework rocket going off (`ClientLevel.createFireworks`),
//! an elder guardian's curse (`ElderGuardianParticle`) and an item flying into whoever
//! picked it up (`ItemPickupParticle`).
//!
//! Vanilla draws these from the level's generator (`level.getRandom()`) or from the
//! entity's own (`Entity.random`, made on the client and never synced with the
//! server): both are the engine's level generator here. Where vanilla draws a sound's
//! volume or pitch from the same generator between particles, the draw is made here
//! too, so that what follows comes out as in vanilla.

use ruthenium_data::v26_3::registries::ParticleType;
use ruthenium_javamath::mth;
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::engine::ParticleEngine;
use super::piece::World;
use crate::direction::Direction;
use crate::shape::Axis;

/// `Mth.nextDouble`: between the two, the lower if they are the wrong way round.
fn between(r: &mut LegacyRandom, min: f64, max: f64) -> f64 {
    if min >= max {
        min
    } else {
        r.next_double() * (max - min) + min
    }
}

/// `UniformInt.sample` (`Mth.randomBetweenInclusive`).
fn uniform(r: &mut LegacyRandom, min: i32, max: i32) -> i32 {
    r.next_int(max - min + 1) + min
}

/// `BlockUtil.unpackDifferenceInPosition`: a block given as its distance from `pos`,
/// one byte an axis around the radii.
fn unpack_difference(pos: [i32; 3], packed: i32, radii: [i32; 3]) -> [i32; 3] {
    [
        pos[0] + ((packed >> 16) & 0xFF) - radii[0],
        pos[1] + ((packed >> 8) & 0xFF) - radii[1],
        pos[2] + (packed & 0xFF) - radii[2],
    ]
}

/// `EntityTypes.ENDERMAN`'s size.
const ENDERMAN_SIZE: (f32, f32) = (0.6, 2.9);
/// `PointedDripstoneBlock.STALACTITE_DRIP_START_PIXEL`: the bottom of a tip pointing
/// down (`SHAPE_TIP_DOWN.min(Y)`).
const DRIP_START: f64 = 5.0 / 16.0;
/// `SculkShriekerBlock.TOP_Y`: the top of its collision shape.
const SHRIEKER_TOP: f64 = 0.5;

fn simple(kind: ParticleType) -> Options {
    Options::simple(kind)
}

/// The state's outline as nothing in particular sees it (`getShape(level, pos)`): its
/// highest point in the column of `(x, z)` from the block's corner (`max(Y, x, z)`),
/// or over all (`max(Y)`, `None`); minus infinity for an empty one.
fn outline_top(world: &World<'_>, state: u32, pos: [i32; 3], column: Option<(f64, f64)>) -> f64 {
    let Some(env) = &world.env else {
        return f64::NEG_INFINITY;
    };
    let Some(placed) = env.level.outline(env.blocks, state, pos, "") else {
        return f64::NEG_INFINITY;
    };
    match column {
        Some((x, z)) => {
            let xi = placed.find_index_local(Axis::X, x);
            let zi = placed.find_index_local(Axis::Z, z);
            (0..placed.shape.size(Axis::Y))
                .rev()
                .find(|&y| placed.shape.is_full_at(xi, y as isize, zi))
                .map_or(f64::NEG_INFINITY, |y| placed.local(Axis::Y, y + 1))
        }
        None => placed
            .shape
            .boxes()
            .iter()
            .map(|cells| placed.local(Axis::Y, cells[4]))
            .fold(f64::NEG_INFINITY, f64::max),
    }
}

fn state_at(world: &World<'_>, pos: [i32; 3]) -> u32 {
    world.level.block(pos[0], pos[1], pos[2])
}

fn is_air(world: &World<'_>, state: u32) -> bool {
    world
        .env
        .as_ref()
        .map_or(state == 0, |env| env.blocks.is_air(state))
}

fn name_of(world: &World<'_>, state: u32) -> &'static str {
    world.env.as_ref().map_or("", |env| env.blocks.name(state))
}

/// How bone meal shows on a block (`BonemealableBlock.getType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Growth {
    /// `NEIGHBOR_SPREADER`: grass, nylium, netherrack, moss: around and over it.
    Spreader,
    /// `GROWER`: in the block itself.
    Grower,
}

/// What a dripstone drips where a level event is: from the environment's attributes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drip {
    /// `gameplay/water_evaporates`: mud over a dripstone gives no water.
    pub water_evaporates: bool,
    /// `visual/default_dripstone_particle` is lava: what drips with no fluid over it.
    pub lava_by_default: bool,
}

impl ParticleEngine {
    /// What a sound (`ClientLevel.playLocalSound`) draws from the level's generator,
    /// which the particles draw from too: `floats` for its volume or pitch, then the
    /// sound's seed (`nextLong`, two draws).
    pub(super) fn local_sound(&mut self, floats: usize) {
        for _ in 0..floats {
            self.level_random.next_float();
        }
        self.level_random.next(32);
        self.level_random.next(32);
    }

    /// The events that are only heard: what their sounds draw from the level's
    /// generator (`levelEvent`'s sounds from 1000 to 1054, and 3001).
    fn sound_event(&mut self, event: i32, data: i32) {
        match event {
            1000..=1002 | 1004 | 1033..=1035 | 1049 | 1050 => self.local_sound(0),
            1009 if data == 0 || data == 1 => self.local_sound(2),
            1015..=1022 | 1024..=1027 | 1040 | 1041 | 1048 => self.local_sound(2),
            1029..=1031 | 1039 | 1042..=1047 | 1051..=1054 | 3001 => self.local_sound(1),
            // `forLocalAmbience`: only the pitch is drawn here.
            1032 => {
                self.level_random.next_float();
            }
            _ => {}
        }
    }

    /// `LevelEventHandler.levelEvent`'s particles for the events [`Self::level_event`]
    /// leaves to this file. `drip`: what the place's environment says of a dripstone's
    /// drops.
    pub(crate) fn more_level_event(
        &mut self,
        world: &World<'_>,
        event: i32,
        pos: [i32; 3],
        data: i32,
        drip: Drip,
    ) {
        use ParticleType as T;
        let corner = pos.map(f64::from);
        match event {
            // `ComposterBlock.handleFill`.
            1500 => {
                self.local_sound(0);
                self.composter(world, pos);
            }
            // `PointedDripstoneBlock.spawnDripParticle`: a drop at a stalactite's tip.
            1504 => self.dripstone_drip(world, pos, drip),
            // `BoneMealItem.addGrowthParticles`.
            1505 => {
                self.growth(world, pos, data);
                self.local_sound(0);
            }
            // Dragon's breath spreading over the ground from a fireball.
            2006 => {
                for _ in 0..200 {
                    let r = &mut self.level_random;
                    let dist = r.next_float() * 4.0;
                    let angle = r.next_float() * 6.283_185_5;
                    let vx = f64::from(mth::cos(f64::from(angle)) * dist);
                    let vy = 0.01 + r.next_double() * 0.5;
                    let vz = f64::from(mth::sin(f64::from(angle)) * dist);
                    let particle = Options {
                        kind: T::DragonBreath,
                        data: ParticleData::Power(dist),
                    };
                    let at = [corner[0] + vx * 0.1, corner[1] + 0.3, corner[2] + vz * 0.1];
                    self.add(world, &particle, at, [vx, vy, vz]);
                }
                if data == 1 {
                    self.local_sound(1);
                }
            }
            // A crafter's or a dispenser's white smoke out of the face it faces.
            2010 => self.shoot(world, pos, data, T::WhiteSmoke),
            // A bee's pollen, a turtle's egg: growth in the block
            // (`ParticleUtils.spawnParticleInBlock`).
            2011 | 2012 => self.in_block(world, pos, data, T::HappyVillager),
            // Something taken from one block to another (a chorus fruit's eater, an
            // enderman's held block...): a trail of portal particles between them.
            2015 => self.teleport_trail(world, pos, unpack_difference(pos, data, [16, 8, 16])),
            2016 => self.teleport_trail(world, pos, unpack_difference(pos, data, [8, 8, 8])),
            2017 => {
                self.teleport_trail(world, pos, unpack_difference(pos, data, [127, 127, 127]));
            }
            // An enderman's teleport, as wide and as high as an enderman.
            2018 => {
                let to = unpack_difference(pos, data, [127, 127, 127]).map(f64::from);
                let (width, height) = ENDERMAN_SIZE;
                for _ in 0..128 {
                    let r = &mut self.level_random;
                    let along = r.next_double();
                    let v = [0, 1, 2].map(|_| (r.next_float() - 0.5) * 0.2);
                    let x = mth::lerp_f64(along, to[0], corner[0])
                        + (r.next_double() - 0.5) * f64::from(width) * 2.0;
                    let y = mth::lerp_f64(along, to[1], corner[1])
                        + r.next_double() * f64::from(height);
                    let z = mth::lerp_f64(along, to[2], corner[2])
                        + (r.next_double() - 0.5) * f64::from(width) * 2.0;
                    self.add(world, &simple(T::Portal), [x, y, z], v.map(f64::from));
                }
            }
            // Lightning's sparks on a lightning rod or copper (along the axis given,
            // else on every face).
            3002 => {
                if (0..3).contains(&data) {
                    self.along_axis(
                        world,
                        pos,
                        Axis::ALL[data as usize],
                        0.125,
                        T::ElectricSpark,
                    );
                } else {
                    self.on_faces(world, pos, &simple(T::ElectricSpark), (3, 5));
                }
            }
            3003 => self.on_faces(world, pos, &simple(T::WaxOn), (3, 5)),
            3004 => self.on_faces(world, pos, &simple(T::WaxOff), (3, 5)),
            3005 => self.on_faces(world, pos, &simple(T::Scrape), (3, 5)),
            3006 => self.sculk_charge(world, pos, data),
            // A shrieker's shriek: ten rings, five ticks apart.
            3007 => {
                for i in 0..10 {
                    let particle = Options {
                        kind: T::Shriek,
                        data: ParticleData::Shriek { delay: i * 5 },
                    };
                    let at = [corner[0] + 0.5, corner[1] + SHRIEKER_TOP, corner[2] + 0.5];
                    self.add(world, &particle, at, [0.0; 3]);
                }
                let state = state_at(world, pos);
                let waterlogged = crate::block::state::get(state, "waterlogged") == Some("true");
                if !waterlogged {
                    self.local_sound(1);
                }
            }
            // A block brushed clean (with its sound, if it was a brushable block).
            3008 => {
                if let Ok(state) = u32::try_from(data) {
                    let name = name_of(world, state);
                    if name == "minecraft:suspicious_sand" || name == "minecraft:suspicious_gravel"
                    {
                        self.local_sound(0);
                    }
                    self.destroy_block(world, pos, state);
                }
            }
            // A sniffer's egg cracking.
            3009 => self.on_faces(world, pos, &simple(T::EggCrack), (3, 6)),
            // A trial spawner spawning (3011 without its sound, 3012 and 3021 with).
            3011 => self.trial_spawn(world, pos, data),
            3012 | 3021 => {
                self.local_sound(2);
                self.trial_spawn(world, pos, data);
            }
            // A trial spawner seeing players (`data`: how many).
            3013 => {
                self.local_sound(2);
                self.trial_detect(world, pos, data, T::TrialSpawnerDetection);
            }
            3019 => {
                self.local_sound(2);
                self.trial_detect(world, pos, data, T::TrialSpawnerDetectionOminous);
            }
            // A trial spawner turning ominous.
            3020 => {
                self.local_sound(2);
                self.trial_detect(world, pos, 0, T::TrialSpawnerDetectionOminous);
                self.trial_ominous(world, pos);
            }
            // A trial spawner or a vault giving an item out.
            3014 => {
                self.local_sound(2);
                self.trial_eject(world, pos);
            }
            3017 => self.trial_eject(world, pos),
            // A vault opening for a player (`VaultBlockEntity.Client.emitActivationParticles`:
            // the lines to the players it is connected to are not drawn, see below).
            3015 => {
                let state = state_at(world, pos);
                if name_of(world, state) == "minecraft:vault" {
                    let flame = vault_flame(data);
                    for _ in 0..20 {
                        let r = &mut self.level_random;
                        let at = [
                            corner[0] + between(r, 0.1, 0.9),
                            corner[1] + between(r, 0.25, 0.75),
                            corner[2] + between(r, 0.1, 0.9),
                        ];
                        self.add(world, &simple(T::Smoke), at, [0.0; 3]);
                        self.add(world, &simple(flame), at, [0.0; 3]);
                    }
                    self.local_sound(2);
                }
            }
            // A vault closing.
            3016 => {
                let flame = vault_flame(data);
                for _ in 0..20 {
                    let r = &mut self.level_random;
                    let at = [
                        corner[0] + between(r, 0.4, 0.6),
                        corner[1] + between(r, 0.4, 0.6),
                        corner[2] + between(r, 0.4, 0.6),
                    ];
                    let dir = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
                    self.add(world, &simple(flame), at, dir);
                }
                self.local_sound(2);
            }
            // Cobweb placed by the Weaving effect: poofs in the block.
            3018 => {
                for _ in 0..10 {
                    let r = &mut self.level_random;
                    let v = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
                    let at = corner.map(|c| c + r.next_double());
                    self.add(world, &simple(T::Poof), at, v);
                }
                self.local_sound(2);
            }
            _ => self.sound_event(event, data),
        }
    }

    /// `ComposterBlock.handleFill`: ten green bits over what the composter holds.
    fn composter(&mut self, world: &World<'_>, pos: [i32; 3]) {
        let state = state_at(world, pos);
        let center = outline_top(world, state, pos, Some((0.5, 0.5))) + 0.031_25;
        let corner = pos.map(f64::from);
        for _ in 0..10 {
            let r = &mut self.level_random;
            let v = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
            let x = corner[0] + 0.1875 + 0.625 * f64::from(r.next_float());
            let y = corner[1] + center + f64::from(r.next_float()) * (1.0 - center);
            let z = corner[2] + 0.1875 + 0.625 * f64::from(r.next_float());
            self.add(world, &simple(ParticleType::Composter), [x, y, z], v);
        }
    }

    /// `PointedDripstoneBlock.spawnDripParticle` for the tip at `pos`: if it hangs down,
    /// a drop of what is over the block it hangs from (eleven blocks up at most): lava,
    /// or water (from mud too where water doesn't evaporate); over nothing, the
    /// environment's `default_dripstone_particle` (lava in the nether, else water).
    fn dripstone_drip(&mut self, world: &World<'_>, pos: [i32; 3], drip: Drip) {
        use ParticleType as T;
        let Some(env) = &world.env else {
            return;
        };
        let state = env.state(pos);
        let dripstone = |s: u32| env.blocks.name(s) == "minecraft:pointed_dripstone";
        let down = |s: u32| crate::block::state::get(s, "vertical_direction") == Some("down");
        if !dripstone(state) || !down(state) {
            return;
        }
        // `findRootBlock`: up through the dripstone pointing down (ten blocks at most)
        // to the first other block, the one it hangs from; what drips is over that.
        let mut at = pos;
        let mut root = None;
        for _ in 1..11 {
            at[1] += 1;
            let s = env.state(at);
            if !dripstone(s) {
                root = Some(at);
                break;
            }
            if !down(s) {
                break;
            }
        }
        let Some(root) = root else {
            return;
        };
        let above = [root[0], root[1] + 1, root[2]];
        let above_state = env.state(above);
        let fluid = if env.blocks.name(above_state) == "minecraft:mud" && !drip.water_evaporates {
            crate::fluid::Fluid::Water
        } else {
            env.fluid(above).fluid
        };
        let kind = match fluid {
            crate::fluid::Fluid::Empty => {
                if drip.lava_by_default {
                    T::DrippingDripstoneLava
                } else {
                    T::DrippingDripstoneWater
                }
            }
            f if f.is_lava() => T::DrippingDripstoneLava,
            _ => T::DrippingDripstoneWater,
        };
        let offset = env.blocks.state(state).offset.map_or([0.0; 3], |o| {
            crate::blocks::offset(pos, o.vertical, o.max_horizontal, o.max_vertical)
        });
        let at = [
            f64::from(pos[0]) + 0.5 + offset[0],
            f64::from(pos[1]) + DRIP_START - 0.0625,
            f64::from(pos[2]) + 0.5 + offset[2],
        ];
        self.add(world, &simple(kind), at, [0.0; 3]);
    }

    /// `BoneMealItem.addGrowthParticles`: on a block bone meal works on, over and around
    /// one that spreads, else in it; in water, around it.
    fn growth(&mut self, world: &World<'_>, pos: [i32; 3], count: i32) {
        let state = state_at(world, pos);
        let Some(env) = &world.env else {
            return;
        };
        let kind = env.blocks.kind(state);
        let particle = simple(ParticleType::HappyVillager);
        if kind
            .declared(crate::block::Behaviour::IsValidBonemealTarget)
            .is_some()
        {
            use crate::block::Class as C;
            let growth = if kind.is(C::GrassBlock)
                || kind.is(C::NyliumBlock)
                || kind.is(C::NetherrackBlock)
                || kind.is(C::BonemealableFeaturePlacerBlock)
            {
                Growth::Spreader
            } else {
                Growth::Grower
            };
            // `getParticlePos`.
            let at = if kind.is(C::MangroveLeavesBlock) || kind.is(C::RootedDirtBlock) {
                [pos[0], pos[1] - 1, pos[2]]
            } else if growth == Growth::Spreader {
                [pos[0], pos[1] + 1, pos[2]]
            } else {
                pos
            };
            match growth {
                Growth::Spreader => {
                    self.spread(
                        world,
                        at,
                        count.saturating_mul(3),
                        3.0,
                        1.0,
                        false,
                        &particle,
                    );
                }
                Growth::Grower => self.in_block(world, at, count, ParticleType::HappyVillager),
            }
        } else if env.blocks.name(state) == "minecraft:water" {
            self.spread(
                world,
                pos,
                count.saturating_mul(3),
                3.0,
                1.0,
                false,
                &particle,
            );
        }
    }

    /// `ParticleUtils.spawnParticleInBlock`: `count` particles in the block, as high as
    /// its outline (a whole block for air).
    fn in_block(&mut self, world: &World<'_>, pos: [i32; 3], count: i32, kind: ParticleType) {
        let state = state_at(world, pos);
        let height = if is_air(world, state) {
            1.0
        } else {
            outline_top(world, state, pos, None)
        };
        self.spread(world, pos, count, 0.5, height, true, &simple(kind));
    }

    /// `ParticleUtils.spawnParticles`: `count` particles drifting slowly, in a box
    /// `width` out from the block's middle each way and `height` up from its bottom; on
    /// `floating` false only those over something that is not air.
    #[allow(clippy::too_many_arguments)]
    fn spread(
        &mut self,
        world: &World<'_>,
        pos: [i32; 3],
        count: i32,
        width: f64,
        height: f64,
        floating: bool,
        particle: &Options,
    ) {
        // A count from the server: no more than could ever be shown.
        for _ in 0..count.clamp(0, 4096) {
            let r = &mut self.level_random;
            let v = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
            let start = 0.5 - width;
            let x = f64::from(pos[0]) + start + r.next_double() * width * 2.0;
            let y = f64::from(pos[1]) + r.next_double() * height;
            let z = f64::from(pos[2]) + start + r.next_double() * width * 2.0;
            let below = [mth::floor(x), mth::floor(y) - 1, mth::floor(z)];
            if floating || !is_air(world, state_at(world, below)) {
                self.add(world, particle, [x, y, z], v);
            }
        }
    }

    /// `singleBlockTeleportationParticles`: 128 portal particles along the line from
    /// one block to the other.
    fn teleport_trail(&mut self, world: &World<'_>, pos: [i32; 3], to: [i32; 3]) {
        let (from, to) = (pos.map(f64::from), to.map(f64::from));
        for _ in 0..128 {
            let r = &mut self.level_random;
            let along = r.next_double();
            let v = [0, 1, 2].map(|_| (r.next_float() - 0.5) * 0.2);
            let x = mth::lerp_f64(along, to[0], from[0]) + (r.next_double() - 0.5) + 0.5;
            let y = mth::lerp_f64(along, to[1], from[1]) + r.next_double() - 0.5;
            let z = mth::lerp_f64(along, to[2], from[2]) + (r.next_double() - 0.5) + 0.5;
            let particle = simple(ParticleType::Portal);
            self.add(world, &particle, [x, y, z], v.map(f64::from));
        }
    }

    /// `ParticleUtils.spawnParticlesAlongAxis`: ten to nineteen in a rod along the axis
    /// through the block's middle, `radius` thick, moving along it.
    fn along_axis(
        &mut self,
        world: &World<'_>,
        pos: [i32; 3],
        axis: Axis,
        radius: f64,
        kind: ParticleType,
    ) {
        let centre = pos.map(|c| f64::from(c) + 0.5);
        let step = [0, 1, 2].map(|i| Axis::ALL[i] == axis);
        let count = uniform(&mut self.level_random, 10, 19);
        for _ in 0..count {
            let r = &mut self.level_random;
            let at = [0, 1, 2]
                .map(|i| centre[i] + between(r, -1.0, 1.0) * if step[i] { 0.5 } else { radius });
            let v = [0, 1, 2].map(|i| if step[i] { between(r, -1.0, 1.0) } else { 0.0 });
            self.add(world, &simple(kind), at, v);
        }
    }

    /// `ParticleUtils.spawnParticlesOnBlockFaces`: on each face of the block, a number
    /// from the range of particles moving along it.
    fn on_faces(
        &mut self,
        world: &World<'_>,
        pos: [i32; 3],
        particle: &Options,
        range: (i32, i32),
    ) {
        for face in Direction::ALL {
            self.on_face(world, pos, particle, range, face, 0.55, |r| {
                [0, 1, 2].map(|_| between(r, -0.5, 0.5))
            });
        }
    }

    /// `ParticleUtils.spawnParticlesOnBlockFace`: a number from the range of particles
    /// just off a face (`step` from the block's middle), moving along it at a speed from
    /// `speed` (drawn before each particle's place).
    #[allow(clippy::too_many_arguments)]
    fn on_face(
        &mut self,
        world: &World<'_>,
        pos: [i32; 3],
        particle: &Options,
        range: (i32, i32),
        face: Direction,
        step: f64,
        speed: impl Fn(&mut LegacyRandom) -> [f64; 3],
    ) {
        let count = uniform(&mut self.level_random, range.0, range.1);
        let normal = face.normal();
        let centre = pos.map(|c| f64::from(c) + 0.5);
        for _ in 0..count {
            let r = &mut self.level_random;
            let speed = speed(r);
            // `spawnParticleOnFace`.
            let at = [0, 1, 2].map(|i| {
                centre[i]
                    + if normal[i] == 0 {
                        between(r, -0.5, 0.5)
                    } else {
                        f64::from(normal[i]) * step
                    }
            });
            let v = [0, 1, 2].map(|i| if normal[i] == 0 { speed[i] } else { 0.0 });
            self.add(world, particle, at, v);
        }
    }

    /// Level event 3006: sculk spreading. With a charge (`data >> 6`), charge particles
    /// on the faces the sculk covers (`data & 63`, all of them for a whole block);
    /// without, the charge popping out of the block.
    fn sculk_charge(&mut self, world: &World<'_>, pos: [i32; 3], data: i32) {
        let count = data >> 6;
        let corner = pos.map(f64::from);
        if count > 0 {
            if self.level_random.next_float() < 0.3 + count as f32 * 0.1 {
                // The sound, with its volume and pitch.
                self.local_sound(2);
            }
            let faces = (data & 63) as u8;
            let speed = |r: &mut LegacyRandom| {
                let s = f64::from(0.005_f32);
                [0, 1, 2].map(|_| between(r, -s, s))
            };
            let charge = |roll: f32| Options {
                kind: ParticleType::SculkCharge,
                data: ParticleData::SculkCharge { roll },
            };
            for face in Direction::ALL {
                let (roll, step) = if faces == 0 {
                    let roll = if face == Direction::Down {
                        std::f32::consts::PI
                    } else {
                        0.0
                    };
                    let vertical = matches!(face, Direction::Down | Direction::Up);
                    (roll, if vertical { 0.65 } else { 0.57 })
                } else if faces & (1 << face as u8) > 0 {
                    // `MultifaceBlock.unpack`: the faces in the bits, in their order.
                    let roll = if face == Direction::Up {
                        std::f32::consts::PI
                    } else {
                        0.0
                    };
                    (roll, 0.35)
                } else {
                    continue;
                };
                self.on_face(world, pos, &charge(roll), (0, count), face, step, speed);
            }
        } else {
            self.local_sound(0);
            let state = state_at(world, pos);
            let solid = world
                .env
                .as_ref()
                .is_some_and(|env| env.blocks.collision_full_block(state));
            let (n, spread) = if solid {
                (40, 0.45_f32)
            } else {
                (20, 0.25_f32)
            };
            for _ in 0..n {
                let r = &mut self.level_random;
                let v = [0, 1, 2].map(|_| 2.0 * r.next_float() - 1.0);
                let at = [0, 1, 2].map(|i| corner[i] + 0.5 + f64::from(v[i] * spread));
                let speed = v.map(|c| f64::from(c * 0.07));
                self.add(world, &simple(ParticleType::SculkChargePop), at, speed);
            }
        }
    }

    /// `TrialSpawner.addSpawnParticles`: smoke and flames (soul flames for an ominous
    /// spawner) around the block.
    fn trial_spawn(&mut self, world: &World<'_>, pos: [i32; 3], data: i32) {
        // `FlameParticle.decode`: 1 is ominous, anything out of range normal; but its
        // bounds check lets 2 through to the array of two, which throws: nothing.
        let flame = match data {
            1 => ParticleType::SoulFireFlame,
            2 => return,
            _ => ParticleType::Flame,
        };
        let corner = pos.map(f64::from);
        for _ in 0..20 {
            let r = &mut self.level_random;
            let at = corner.map(|c| c + 0.5 + (r.next_double() - 0.5) * 2.0);
            self.add(world, &simple(ParticleType::Smoke), at, [0.0; 3]);
            self.add(world, &simple(flame), at, [0.0; 3]);
        }
    }

    /// `TrialSpawner.addDetectPlayerParticles`: thirty, and five more for each player
    /// up to ten, in the block.
    fn trial_detect(&mut self, world: &World<'_>, pos: [i32; 3], data: i32, kind: ParticleType) {
        let corner = pos.map(f64::from);
        for _ in 0..30 + data.min(10) * 5 {
            let r = &mut self.level_random;
            let sx = f64::from(2.0 * r.next_float() - 1.0) * 0.65;
            let sz = f64::from(2.0 * r.next_float() - 1.0) * 0.65;
            let y = corner[1] + 0.1 + f64::from(r.next_float()) * 0.8;
            let at = [corner[0] + 0.5 + sx, y, corner[2] + 0.5 + sz];
            self.add(world, &simple(kind), at, [0.0; 3]);
        }
    }

    /// `TrialSpawner.addEjectItemParticles`: small flames and smoke from the middle.
    fn trial_eject(&mut self, world: &World<'_>, pos: [i32; 3]) {
        let corner = pos.map(f64::from);
        for _ in 0..20 {
            let r = &mut self.level_random;
            let at = corner.map(|c| c + 0.4 + r.next_double() * 0.2);
            let v = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
            // (The flame's last speed is a quarter of the smoke's, as in vanilla.)
            let flame = [v[0], v[1], v[2] * 0.25];
            self.add(world, &simple(ParticleType::SmallFlame), at, flame);
            self.add(world, &simple(ParticleType::Smoke), at, v);
        }
    }

    /// `TrialSpawner.addBecomeOminousParticles`.
    fn trial_ominous(&mut self, world: &World<'_>, pos: [i32; 3]) {
        let corner = pos.map(f64::from);
        for _ in 0..20 {
            let r = &mut self.level_random;
            let at = corner.map(|c| c + 0.5 + (r.next_double() - 0.5) * 2.0);
            let v = [0, 1, 2].map(|_| r.next_gaussian() * 0.02);
            self.add(world, &simple(ParticleType::TrialOmen), at, v);
            self.add(world, &simple(ParticleType::SoulFireFlame), at, v);
        }
    }
}

/// A vault's flame: soul fire for an ominous one (`data` 1).
fn vault_flame(data: i32) -> ParticleType {
    if data == 0 {
        ParticleType::SmallFlame
    } else {
        ParticleType::SoulFireFlame
    }
}
