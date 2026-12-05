//! What blocks themselves make in the level's animate tick: every block class's
//! `animateTick` that makes particles (torches, fires, furnaces, portals, leaves, drips,
//! redstone and the rest), with the draws of those that only play sounds, so the
//! generator goes on as vanilla's does.
//!
//! A block runs the `animateTick` of the nearest class in its chain that declares one
//! ([`animate_of`]); what differs between blocks of one class (a torch's flame, a leaf's
//! chance) comes from the block's name or the fields the exporter lists.

use ruthenium_data::v26_3::registries::ParticleType;
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::ambient::{
    AnimateTick, at, collision_bounds, dust, next_boolean, next_int_between, of_block,
    random_direction, sound_seed,
};
use super::engine::ParticleEngine;
use crate::block::state::{get, get_bool, get_dir, get_int};
use crate::block::{Class, Kind, Support};
use crate::direction::Direction;
use crate::fluid::Fluid;
use crate::shape::Axis;

/// `DustParticleOptions.REDSTONE_PARTICLE_COLOR`.
const REDSTONE: i32 = 0xFF0000;
/// `DustColorTransitionOptions.SCULK_PARTICLE_COLOR`.
const SCULK: i32 = 0x39D6E0;
/// Azalea leaves' falling leaves' colour (`Blocks.AZALEA_LEAVES`).
const AZALEA_LEAF: i32 = -9_399_763;
/// The constant tints of birch and spruce leaves (`BlockColors`).
const BIRCH_TINT: i32 = -8_345_771;
const SPRUCE_TINT: i32 = -10_380_959;

/// The falling leaves of a leaves block (`FallingParticlesLeavesBlock`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Falling {
    None,
    /// `TintedParticleLeavesBlock`: tinted like the block.
    Tinted {
        chance: f32,
    },
    /// `UntintedParticleLeavesBlock`: a kind of its own, or tinted leaves of one colour.
    Untinted {
        chance: f32,
        kind: ParticleType,
        colour: Option<i32>,
    },
}

/// What a block does in the animate tick: the class whose `animateTick` it runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Animate {
    None,
    Candle,
    CreakingHeart,
    EnderChest,
    /// `LeavesBlock` (and its falling leaves); poplars listen for their ambience.
    Leaves {
        falling: Falling,
        poplar: bool,
    },
    BubbleColumn,
    Beehive,
    NetherPortal,
    Brushable,
    CryingObsidian,
    /// `FallingBlock`; sand listens for its ambience after.
    Falling {
        sand: bool,
    },
    Mycelium,
    Furnace,
    BrewingStand,
    WallTorch(ParticleType),
    Torch(ParticleType),
    RespawnAnchor,
    Campfire {
        lava: bool,
    },
    Lever,
    EndRod,
    DeadBush,
    EnchantingTable,
    DriedGhast,
    FireflyBush,
    PointedDripstone,
    Eyeblossom {
        open: bool,
    },
    HangingMoss,
    WetSponge,
    LightningRod,
    Fire {
        soul: bool,
    },
    PotentSulfur,
    BlastFurnace,
    RedstoneTorch,
    RedstoneWallTorch,
    RedstoneWire,
    RedstoneOre,
    DryGrass,
    Smoker,
    EndPortal,
    EndGateway,
    SporeBlossom,
    WitherRose,
    Repeater,
    SculkSensor,
}

/// A torch's flame by its block's name (`Blocks`: torch, soul torch, copper torch).
fn flame_of(name: &str) -> ParticleType {
    if name.contains("soul") {
        ParticleType::SoulFireFlame
    } else if name.contains("copper") {
        ParticleType::CopperFireFlame
    } else {
        ParticleType::Flame
    }
}

/// An untinted leaves block's falling leaf by its name (`Blocks`).
fn leaf_of(name: &str) -> Option<(ParticleType, Option<i32>)> {
    Some(match name {
        "minecraft:cherry_leaves" => (ParticleType::CherryLeaves, None),
        "minecraft:pale_oak_leaves" => (ParticleType::PaleOakLeaves, None),
        "minecraft:red_poplar_leaves" => (ParticleType::RedPoplarLeaves, None),
        "minecraft:orange_poplar_leaves" => (ParticleType::OrangePoplarLeaves, None),
        "minecraft:yellow_poplar_leaves" => (ParticleType::YellowPoplarLeaves, None),
        "minecraft:azalea_leaves" | "minecraft:flowering_azalea_leaves" => {
            (ParticleType::TintedLeaves, Some(AZALEA_LEAF))
        }
        _ => return None,
    })
}

/// What a block does: its chain's nearest class with an `animateTick` of its own.
pub(crate) fn animate_of(kind: &Kind, name: &str) -> Animate {
    use Class as C;
    for class in &kind.classes {
        return match class {
            C::AbstractCandleBlock => Animate::Candle,
            C::CreakingHeartBlock => Animate::CreakingHeart,
            C::EnderChestBlock => Animate::EnderChest,
            C::FallingParticlesLeavesBlock => {
                let chance = kind
                    .field("FallingParticlesLeavesBlock.leafParticleChance")
                    .and_then(|c| c.parse::<f32>().ok())
                    .unwrap_or(0.0);
                let falling = if kind.is(C::TintedParticleLeavesBlock) {
                    Falling::Tinted { chance }
                } else {
                    match leaf_of(name) {
                        Some((kind, colour)) => Falling::Untinted {
                            chance,
                            kind,
                            colour,
                        },
                        None => Falling::None,
                    }
                };
                Animate::Leaves {
                    falling,
                    poplar: name.ends_with("poplar_leaves"),
                }
            }
            C::LeavesBlock => Animate::Leaves {
                falling: Falling::None,
                poplar: name.ends_with("poplar_leaves"),
            },
            C::BubbleColumnBlock => Animate::BubbleColumn,
            C::BeehiveBlock => Animate::Beehive,
            C::NetherPortalBlock => Animate::NetherPortal,
            C::BrushableBlock => Animate::Brushable,
            C::CryingObsidianBlock => Animate::CryingObsidian,
            C::SandBlock => Animate::Falling { sand: true },
            C::FallingBlock => Animate::Falling { sand: false },
            C::MyceliumBlock => Animate::Mycelium,
            C::FurnaceBlock => Animate::Furnace,
            C::BrewingStandBlock => Animate::BrewingStand,
            C::WallTorchBlock => Animate::WallTorch(flame_of(name)),
            C::TorchBlock => Animate::Torch(flame_of(name)),
            C::RespawnAnchorBlock => Animate::RespawnAnchor,
            C::CampfireBlock => Animate::Campfire {
                lava: kind.field("CampfireBlock.spawnParticles") == Some("true"),
            },
            C::LeverBlock => Animate::Lever,
            C::EndRodBlock => Animate::EndRod,
            C::DryVegetationBlock => Animate::DeadBush,
            C::EnchantingTableBlock => Animate::EnchantingTable,
            C::DriedGhastBlock => Animate::DriedGhast,
            C::FireflyBushBlock => Animate::FireflyBush,
            C::PointedDripstoneBlock => Animate::PointedDripstone,
            C::EyeblossomBlock => Animate::Eyeblossom {
                open: name == "minecraft:open_eyeblossom",
            },
            C::HangingMossBlock => Animate::HangingMoss,
            C::WetSpongeBlock => Animate::WetSponge,
            C::LightningRodBlock => Animate::LightningRod,
            C::BaseFireBlock => Animate::Fire {
                soul: kind.is(C::SoulFireBlock),
            },
            C::PotentSulfurBlock => Animate::PotentSulfur,
            C::BlastFurnaceBlock => Animate::BlastFurnace,
            C::RedstoneWallTorchBlock => Animate::RedstoneWallTorch,
            C::RedstoneTorchBlock => Animate::RedstoneTorch,
            C::RedstoneWireBlock => Animate::RedstoneWire,
            C::RedStoneOreBlock => Animate::RedstoneOre,
            C::ShortDryGrassBlock | C::TallDryGrassBlock => Animate::DryGrass,
            C::SmokerBlock => Animate::Smoker,
            C::EndPortalBlock => Animate::EndPortal,
            C::EndGatewayBlock => Animate::EndGateway,
            C::SporeBlossomBlock => Animate::SporeBlossom,
            C::WitherRoseBlock => Animate::WitherRose,
            C::RepeaterBlock => Animate::Repeater,
            C::SculkSensorBlock => Animate::SculkSensor,
            C::Block | C::BlockBehaviour => Animate::None,
            _ => continue,
        };
    }
    Animate::None
}

/// `CandleBlock.PARTICLE_OFFSETS`, in sixteenths, by the number of candles.
const CANDLE_OFFSETS: [&[[f64; 3]]; 4] = [
    &[[8.0, 8.0, 8.0]],
    &[[6.0, 7.0, 8.0], [10.0, 8.0, 7.0]],
    &[[8.0, 5.0, 10.0], [6.0, 7.0, 8.0], [9.0, 8.0, 7.0]],
    &[
        [7.0, 5.0, 9.0],
        [10.0, 7.0, 9.0],
        [6.0, 7.0, 6.0],
        [9.0, 8.0, 6.0],
    ],
];
/// `CandleCakeBlock.PARTICLE_OFFSETS`.
const CANDLE_CAKE_OFFSET: [f64; 3] = [8.0, 16.0, 8.0];

/// `RedstoneWireBlock.COLORS`: a wire's colour by its power, opaque.
fn wire_colour(power: i32) -> i32 {
    let power = power as f32 / 15.0;
    let red = power * 0.6 + if power > 0.0 { 0.4 } else { 0.3 };
    let green = (power * power * 0.7 - 0.5).clamp(0.0, 1.0);
    let blue = (power * power * 0.6 - 0.7).clamp(0.0, 1.0);
    // `ARGB.colorFromFloat`: each channel times 255, rounded down.
    let channel = |c: f32| (c * 255.0) as i32;
    (255 << 24) | (channel(red) << 16) | (channel(green) << 8) | channel(blue)
}

/// `EnchantingTableBlock.BOOKSHELF_OFFSETS`: the ring two blocks out, at the table's height
/// and one above, in `betweenClosed`'s order (x fastest, then y, then z).
fn bookshelf_offsets() -> impl Iterator<Item = [i32; 3]> {
    (-2_i32..=2).flat_map(|z| {
        (0..=1).flat_map(move |y| {
            (-2_i32..=2)
                .map(move |x| [x, y, z])
                .filter(|o| o[0].abs() == 2 || o[2].abs() == 2)
        })
    })
}

fn offset(pos: [i32; 3], d: Direction) -> [i32; 3] {
    d.step(pos)
}

fn add3(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

impl ParticleEngine {
    fn put(&mut self, t: &AnimateTick<'_, '_>, kind: ParticleType, at: [f64; 3], vel: [f64; 3]) {
        self.add(t.world, &Options::simple(kind), at, vel);
    }

    /// `ParticleUtils.spawnParticleBelow`: under the block, anywhere across it.
    fn below(&mut self, t: &AnimateTick<'_, '_>, pos: [i32; 3], r: &mut LegacyRandom, p: &Options) {
        let x = f64::from(pos[0]) + r.next_double();
        let y = f64::from(pos[1]) - 0.05;
        let z = f64::from(pos[2]) + r.next_double();
        self.add(t.world, p, [x, y, z], [0.0; 3]);
    }

    fn block_at(t: &AnimateTick<'_, '_>, pos: [i32; 3]) -> u32 {
        t.env.level.block(pos[0], pos[1], pos[2])
    }

    /// `FallingBlock.isFree`: air, fire, a fluid, or a block anything may replace.
    fn is_free(t: &AnimateTick<'_, '_>, state: u32) -> bool {
        let b = t.env.blocks;
        b.is_air(state)
            || t.env.tags.is(state, "minecraft:fire")
            || b.liquid(state)
            || b.replaceable(state)
    }

    /// The block's `animateTick` at `pos`, drawing from `r` (and, where vanilla does,
    /// the level's generator).
    pub(crate) fn animate_block(
        &mut self,
        t: &AnimateTick<'_, '_>,
        animate: Animate,
        state: u32,
        pos: [i32; 3],
        r: &mut LegacyRandom,
    ) {
        let blocks = t.env.blocks;
        let p = at(pos);
        match animate {
            Animate::None => {}
            // `AbstractCandleBlock`: at each wick, smoke three times in ten (with a
            // crackle at under 0.17) and a small flame.
            Animate::Candle => {
                if !get_bool(state, "lit") {
                    return;
                }
                let candles = get_int(state, "candles");
                let offsets: &[[f64; 3]] = match candles {
                    1..=4 => CANDLE_OFFSETS[candles as usize - 1],
                    _ => std::slice::from_ref(&CANDLE_CAKE_OFFSET),
                };
                for o in offsets {
                    let at = [
                        o[0] * 0.0625 + p[0],
                        o[1] * 0.0625 + p[1],
                        o[2] * 0.0625 + p[2],
                    ];
                    let chance = r.next_float();
                    if chance < 0.3 {
                        self.put(t, ParticleType::Smoke, at, [0.0; 3]);
                        if chance < 0.17 {
                            r.next_float();
                            r.next_float();
                            sound_seed(&mut self.level_random);
                        }
                    }
                    self.put(t, ParticleType::SmallFlame, at, [0.0; 3]);
                }
            }
            // `CreakingHeartBlock`: a sound's chance while creaking is active (the
            // dimension's value; timelines are not read here).
            Animate::CreakingHeart => {
                let active = t
                    .environment
                    .attributes
                    .get("minecraft:gameplay/creaking_active")
                    .and_then(crate::environment::truthy)
                    .unwrap_or(false);
                if active && get(state, "creaking_heart_state") != Some("uprooted") {
                    r.next_int(16);
                }
            }
            // `EnderChestBlock`: three portal specks from two sides of the chest.
            Animate::EnderChest => {
                for _ in 0..3 {
                    let flip_x = r.next_int(2) * 2 - 1;
                    let flip_z = r.next_int(2) * 2 - 1;
                    let x = p[0] + 0.5 + 0.25 * f64::from(flip_x);
                    // An int and a float: a float.
                    let y = f64::from(pos[1] as f32 + r.next_float());
                    let z = p[2] + 0.5 + 0.25 * f64::from(flip_z);
                    let xa = f64::from(r.next_float() * flip_x as f32);
                    let ya = (f64::from(r.next_float()) - 0.5) * 0.125;
                    let za = f64::from(r.next_float() * flip_z as f32);
                    self.put(t, ParticleType::Portal, [x, y, z], [xa, ya, za]);
                }
            }
            Animate::Leaves { falling, poplar } => self.leaves(t, state, pos, falling, poplar, r),
            // `BubbleColumnBlock`: a current down, or bubbles up, always shown.
            Animate::BubbleColumn => {
                if get_bool(state, "drag") {
                    let p2 = Options::simple(ParticleType::CurrentDown);
                    self.add_with(
                        t.world,
                        &p2,
                        false,
                        true,
                        [p[0] + 0.5, p[1] + 0.8, p[2]],
                        [0.0; 3],
                    );
                } else {
                    let up = Options::simple(ParticleType::BubbleColumnUp);
                    let vel = [0.0, 0.04, 0.0];
                    self.add_with(
                        t.world,
                        &up,
                        false,
                        true,
                        [p[0] + 0.5, p[1], p[2] + 0.5],
                        vel,
                    );
                    let at = [
                        p[0] + f64::from(r.next_float()),
                        p[1] + f64::from(r.next_float()),
                        p[2] + f64::from(r.next_float()),
                    ];
                    self.add_with(t.world, &up, false, true, at, vel);
                }
                if r.next_int(200) == 0 {
                    r.next_float();
                    r.next_float();
                    sound_seed(&mut self.level_random);
                }
            }
            // `BeehiveBlock`: a full hive drips honey.
            Animate::Beehive => {
                if get_int(state, "honey_level") >= 5 {
                    let mut i = 0;
                    while i < r.next_int(1) + 1 {
                        self.honey_drip(t, state, pos);
                        i += 1;
                    }
                }
            }
            // `NetherPortalBlock`: four specks drawn into the portal's plane.
            Animate::NetherPortal => {
                if r.next_int(100) == 0 {
                    r.next_float();
                    sound_seed(&mut self.level_random);
                }
                let same = |d: Direction| {
                    crate::block::state::same_block(Self::block_at(t, offset(pos, d)), state)
                };
                let along_x = same(Direction::West) || same(Direction::East);
                for _ in 0..4 {
                    let mut x = p[0] + r.next_double();
                    let y = p[1] + r.next_double();
                    let mut z = p[2] + r.next_double();
                    let mut xa = (f64::from(r.next_float()) - 0.5) * 0.5;
                    let ya = (f64::from(r.next_float()) - 0.5) * 0.5;
                    let mut za = (f64::from(r.next_float()) - 0.5) * 0.5;
                    let flip = r.next_int(2) * 2 - 1;
                    if along_x {
                        z = p[2] + 0.5 + 0.25 * f64::from(flip);
                        za = f64::from(r.next_float() * 2.0 * flip as f32);
                    } else {
                        x = p[0] + 0.5 + 0.25 * f64::from(flip);
                        xa = f64::from(r.next_float() * 2.0 * flip as f32);
                    }
                    self.put(t, ParticleType::Portal, [x, y, z], [xa, ya, za]);
                }
            }
            // `BrushableBlock` and `FallingBlock`: dust of the block falls one time in
            // sixteen when nothing holds it up.
            Animate::Brushable | Animate::Falling { .. } => {
                if r.next_int(16) == 0 {
                    let below = Self::block_at(t, [pos[0], pos[1] - 1, pos[2]]);
                    if Self::is_free(t, below) {
                        self.below(t, pos, r, &of_block(ParticleType::FallingDust, state));
                    }
                }
                if animate == (Animate::Falling { sand: true })
                    && blocks.name(Self::block_at(t, [pos[0], pos[1] + 1, pos[2]]))
                        == "minecraft:air"
                {
                    r.next_int(2100);
                }
            }
            // `CryingObsidianBlock`: a tear on a random side but the top, one time in five.
            Animate::CryingObsidian => {
                if r.next_int(5) == 0 {
                    let dir = random_direction(r);
                    if dir != Direction::Up {
                        self.drip_from_side(
                            t,
                            state,
                            pos,
                            dir,
                            r,
                            ParticleType::DrippingObsidianTear,
                        );
                    }
                }
            }
            Animate::Mycelium => {
                if r.next_int(10) == 0 {
                    let x = p[0] + r.next_double();
                    let z_draw = r.next_double();
                    let at = [x, p[1] + 1.1, p[2] + z_draw];
                    self.put(t, ParticleType::Mycelium, at, [0.0; 3]);
                }
            }
            Animate::Furnace | Animate::BlastFurnace => {
                if !get_bool(state, "lit") {
                    return;
                }
                let (x, y, z) = (p[0] + 0.5, p[1], p[2] + 0.5);
                if r.next_double() < 0.1 {
                    sound_seed(&mut self.level_random);
                }
                let direction = get_dir(state, "facing").unwrap_or(Direction::North);
                let n = direction.normal().map(f64::from);
                let ss = r.next_double() * 0.6 - 0.3;
                let dx = if direction.axis() == Axis::X {
                    n[0] * 0.52
                } else {
                    ss
                };
                let height = if animate == Animate::Furnace {
                    6.0
                } else {
                    9.0
                };
                let dy = r.next_double() * height / 16.0;
                let dz = if direction.axis() == Axis::Z {
                    n[2] * 0.52
                } else {
                    ss
                };
                let at = [x + dx, y + dy, z + dz];
                self.put(t, ParticleType::Smoke, at, [0.0; 3]);
                if animate == Animate::Furnace {
                    self.put(t, ParticleType::Flame, at, [0.0; 3]);
                }
            }
            Animate::Smoker => {
                if get_bool(state, "lit") {
                    if r.next_double() < 0.1 {
                        sound_seed(&mut self.level_random);
                    }
                    self.put(
                        t,
                        ParticleType::Smoke,
                        [p[0] + 0.5, p[1] + 1.1, p[2] + 0.5],
                        [0.0; 3],
                    );
                }
            }
            Animate::BrewingStand => {
                let x = p[0] + 0.4 + f64::from(r.next_float()) * 0.2;
                let y = p[1] + 0.7 + f64::from(r.next_float()) * 0.3;
                let z = p[2] + 0.4 + f64::from(r.next_float()) * 0.2;
                self.put(t, ParticleType::Smoke, [x, y, z], [0.0; 3]);
            }
            // `TorchBlock`: smoke and a flame on top; `WallTorchBlock`: leaning out from the wall.
            Animate::Torch(flame) => {
                let at = [p[0] + 0.5, p[1] + 0.7, p[2] + 0.5];
                self.put(t, ParticleType::Smoke, at, [0.0; 3]);
                self.put(t, flame, at, [0.0; 3]);
            }
            Animate::WallTorch(flame) => {
                let facing = get_dir(state, "facing").unwrap_or(Direction::North);
                let o = facing.opposite().normal().map(f64::from);
                let at = [
                    p[0] + 0.5 + 0.27 * o[0],
                    p[1] + 0.7 + 0.22,
                    p[2] + 0.5 + 0.27 * o[2],
                ];
                self.put(t, ParticleType::Smoke, at, [0.0; 3]);
                self.put(t, flame, at, [0.0; 3]);
            }
            Animate::RespawnAnchor => {
                if get_int(state, "charges") != 0 {
                    if r.next_int(100) == 0 {
                        sound_seed(&mut self.level_random);
                    }
                    let x = p[0] + 0.5 + (0.5 - r.next_double());
                    let y = p[1] + 1.0;
                    let z = p[2] + 0.5 + (0.5 - r.next_double());
                    let ya = f64::from(r.next_float()) * 0.04;
                    self.put(t, ParticleType::ReversePortal, [x, y, z], [0.0, ya, 0.0]);
                }
            }
            // `CampfireBlock`: a crackle, and (a campfire, not a soul one) a spark of lava
            // one time in five.
            Animate::Campfire { lava } => {
                if !get_bool(state, "lit") {
                    return;
                }
                if r.next_int(10) == 0 {
                    r.next_float();
                    r.next_float();
                    sound_seed(&mut self.level_random);
                }
                if lava && r.next_int(5) == 0 {
                    let mut i = 0;
                    while i < r.next_int(1) + 1 {
                        let xa = f64::from(r.next_float() / 2.0);
                        let za = f64::from(r.next_float() / 2.0);
                        let at = [p[0] + 0.5, p[1] + 0.5, p[2] + 0.5];
                        self.put(t, ParticleType::Lava, at, [xa, 5.0e-5, za]);
                        i += 1;
                    }
                }
            }
            // `LeverBlock`: a powered lever's tip glows red a quarter of the time.
            Animate::Lever => {
                if get_bool(state, "powered") && r.next_float() < 0.25 {
                    let facing = get_dir(state, "facing").unwrap_or(Direction::North);
                    let connected = match get(state, "face") {
                        Some("floor") => Direction::Up,
                        Some("ceiling") => Direction::Down,
                        _ => facing,
                    };
                    let o = facing.opposite().normal().map(f64::from);
                    let c = connected.opposite().normal().map(f64::from);
                    let at = [0, 1, 2].map(|i| p[i] + 0.5 + 0.1 * o[i] + 0.2 * c[i]);
                    self.add(t.world, &dust(REDSTONE, 0.5), at, [0.0; 3]);
                }
            }
            // `EndRodBlock`: one time in five, a speck along the rod.
            Animate::EndRod => {
                let facing = get_dir(state, "facing").unwrap_or(Direction::Up);
                let x = p[0] + 0.55 - f64::from(r.next_float() * 0.1);
                let y = p[1] + 0.55 - f64::from(r.next_float() * 0.1);
                let z = p[2] + 0.55 - f64::from(r.next_float() * 0.1);
                let (a, b) = (r.next_float(), r.next_float());
                let along = f64::from(0.4 - (a + b) * 0.4);
                if r.next_int(5) == 0 {
                    let n = facing.normal().map(f64::from);
                    let at = [x + n[0] * along, y + n[1] * along, z + n[2] * along];
                    let vel = [
                        r.next_gaussian() * 0.005,
                        r.next_gaussian() * 0.005,
                        r.next_gaussian() * 0.005,
                    ];
                    self.put(t, ParticleType::EndRod, at, vel);
                }
            }
            // `DryVegetationBlock`: a dead bush's sound chance.
            Animate::DeadBush => {
                if r.next_int(130) == 0 {
                    let below = Self::block_at(t, [pos[0], pos[1] - 1, pos[2]]);
                    if blocks.name(below) == "minecraft:red_sand"
                        || t.env.tags.is(below, "minecraft:terracotta")
                    {
                        r.next_int(3);
                    }
                }
            }
            Animate::DryGrass => {
                r.next_int(200);
            }
            // `EnchantingTableBlock`: each bookshelf in the ring with nothing in between
            // sends a glyph to the table one time in sixteen.
            Animate::EnchantingTable => {
                for o in bookshelf_offsets() {
                    if r.next_int(16) == 0 && self.valid_bookshelf(t, pos, o) {
                        let at = [p[0] + 0.5, p[1] + 2.0, p[2] + 0.5];
                        let vel = [
                            f64::from(o[0] as f32 + r.next_float()) - 0.5,
                            f64::from(o[1] as f32 - r.next_float() - 1.0),
                            f64::from(o[2] as f32 + r.next_float()) - 0.5,
                        ];
                        self.put(t, ParticleType::Enchant, at, vel);
                    }
                }
            }
            // `DriedGhastBlock`: white smoke when dry, green sparkles in water.
            Animate::DriedGhast => {
                let (x, y, z) = (p[0] + 0.5, p[1] + 0.5, p[2] + 0.5);
                if !get_bool(state, "waterlogged") {
                    if r.next_int(40) == 0
                        && t.env.tags.is(
                            Self::block_at(t, [pos[0], pos[1] - 1, pos[2]]),
                            "minecraft:triggers_ambient_dried_ghast_block_sounds",
                        )
                    {
                        sound_seed(&mut self.level_random);
                    }
                    if r.next_int(6) == 0 {
                        self.put(t, ParticleType::WhiteSmoke, [x, y, z], [0.0, 0.02, 0.0]);
                    }
                } else {
                    if r.next_int(40) == 0 {
                        sound_seed(&mut self.level_random);
                    }
                    if r.next_int(6) == 0 {
                        let ax = x + f64::from((r.next_float() * 2.0 - 1.0) / 3.0);
                        let az = z + f64::from((r.next_float() * 2.0 - 1.0) / 3.0);
                        let ya = f64::from(r.next_float());
                        self.put(
                            t,
                            ParticleType::HappyVillager,
                            [ax, y + 0.4, az],
                            [0.0, ya, 0.0],
                        );
                    }
                }
            }
            // `FireflyBushBlock`: in light up to 13, a firefly somewhere around seven
            // times in ten. (Its sound's chance is drawn; whether the sound would play, an
            // attribute of the time of day, isn't read.)
            Animate::FireflyBush => {
                r.next_int(30);
                if self.max_local_raw_brightness(t, pos) <= 13 && r.next_double() <= 0.7 {
                    let x = p[0] + r.next_double() * 10.0 - 5.0;
                    let y = p[1] + r.next_double() * 5.0;
                    let z = p[2] + r.next_double() * 10.0 - 5.0;
                    self.put(t, ParticleType::Firefly, [x, y, z], [0.0; 3]);
                }
            }
            Animate::PointedDripstone => self.dripstone(t, state, pos, r),
            Animate::Eyeblossom { open } => {
                if open && r.next_int(700) == 0 {
                    let below = Self::block_at(t, [pos[0], pos[1] - 1, pos[2]]);
                    if blocks.name(below) == "minecraft:pale_moss_block" {
                        sound_seed(&mut self.level_random);
                    }
                }
            }
            Animate::HangingMoss => {
                if r.next_int(500) == 0 {
                    let above = Self::block_at(t, [pos[0], pos[1] + 1, pos[2]]);
                    if t.env.tags.is(above, "minecraft:pale_oak_logs")
                        || blocks.name(above) == "minecraft:pale_oak_leaves"
                    {
                        sound_seed(&mut self.level_random);
                    }
                }
            }
            // `WetSpongeBlock`: a drop from a random open side but the top.
            Animate::WetSponge => {
                let dir = random_direction(r);
                if dir != Direction::Up {
                    let rel = offset(pos, dir);
                    let rel_state = Self::block_at(t, rel);
                    if !blocks.can_occlude(state)
                        || !blocks.face_sturdy(rel_state, dir.opposite(), Support::Full)
                    {
                        let (mut xx, mut yy, mut zz) = (p[0], p[1], p[2]);
                        if dir == Direction::Down {
                            yy -= 0.05;
                            xx += r.next_double();
                            zz += r.next_double();
                        } else {
                            yy += r.next_double() * 0.8;
                            if dir.axis() == Axis::X {
                                zz += r.next_double();
                                xx += if dir == Direction::East { 1.1 } else { 0.05 };
                            } else {
                                xx += r.next_double();
                                zz += if dir == Direction::South { 1.1 } else { 0.05 };
                            }
                        }
                        self.put(t, ParticleType::DrippingWater, [xx, yy, zz], [0.0; 3]);
                    }
                }
            }
            Animate::LightningRod => self.lightning_rod(t, state, pos),
            Animate::Fire { soul } => self.fire(t, pos, soul, r),
            // `PotentSulfurBlock`: under a water source, two sulfur bubbles, always shown.
            Animate::PotentSulfur => {
                if get(state, "potent_sulfur_state") == Some("dry") {
                    return;
                }
                let above = Self::block_at(t, [pos[0], pos[1] + 1, pos[2]]);
                if blocks.fluid(above).fluid != Fluid::Water {
                    return;
                }
                let bubbles = Options::simple(ParticleType::SulfurBubbles);
                for _ in 0..2 {
                    let at = [
                        p[0] + f64::from(r.next_float()),
                        f64::from(pos[1] + 1) + f64::from(r.next_float()),
                        p[2] + f64::from(r.next_float()),
                    ];
                    self.add_with(t.world, &bubbles, false, true, at, [0.0; 3]);
                }
                if r.next_int(10) == 0 {
                    sound_seed(&mut self.level_random);
                }
            }
            Animate::RedstoneTorch | Animate::RedstoneWallTorch => {
                if !get_bool(state, "lit") {
                    return;
                }
                let mut at = [
                    p[0] + 0.5 + (r.next_double() - 0.5) * 0.2,
                    p[1] + 0.7 + (r.next_double() - 0.5) * 0.2,
                    p[2] + 0.5 + (r.next_double() - 0.5) * 0.2,
                ];
                if animate == Animate::RedstoneWallTorch {
                    // The same sums as vanilla's, which adds the lean last.
                    let o = get_dir(state, "facing")
                        .unwrap_or(Direction::North)
                        .opposite()
                        .normal()
                        .map(f64::from);
                    at = [at[0] + 0.27 * o[0], at[1] + 0.22, at[2] + 0.27 * o[2]];
                }
                self.add(t.world, &dust(REDSTONE, 1.0), at, [0.0; 3]);
            }
            Animate::RedstoneWire => self.redstone_wire(t, state, pos, r),
            // `RedStoneOreBlock`: lit ore glows on each face not covered, from the level's
            // generator.
            Animate::RedstoneOre => {
                if !get_bool(state, "lit") {
                    return;
                }
                for d in Direction::ALL {
                    if blocks.solid_render(Self::block_at(t, offset(pos, d))) {
                        continue;
                    }
                    let n = d.normal().map(f64::from);
                    let lr = &mut self.level_random;
                    let mut o = [0.0; 3];
                    for (i, axis) in Axis::ALL.into_iter().enumerate() {
                        o[i] = if d.axis() == axis {
                            0.5 + 0.5625 * n[i]
                        } else {
                            f64::from(lr.next_float())
                        };
                    }
                    let at = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                    self.add(t.world, &dust(REDSTONE, 1.0), at, [0.0; 3]);
                }
            }
            Animate::EndPortal => {
                let x = p[0] + r.next_double();
                let z_draw = r.next_double();
                self.put(
                    t,
                    ParticleType::Smoke,
                    [x, p[1] + 0.8, p[2] + z_draw],
                    [0.0; 3],
                );
            }
            // `EndGatewayBlock`: a portal speck for each face that shows.
            Animate::EndGateway => {
                let count = Direction::ALL
                    .into_iter()
                    .filter(|&d| {
                        let n = Self::block_at(t, offset(pos, d));
                        !(blocks.can_occlude(n) && blocks.outline_face_full(n, d.opposite()))
                    })
                    .count();
                for _ in 0..count {
                    let mut x = p[0] + r.next_double();
                    let y = p[1] + r.next_double();
                    let mut z = p[2] + r.next_double();
                    let mut xa = (r.next_double() - 0.5) * 0.5;
                    let ya = (r.next_double() - 0.5) * 0.5;
                    let mut za = (r.next_double() - 0.5) * 0.5;
                    let flip = r.next_int(2) * 2 - 1;
                    if next_boolean(r) {
                        z = p[2] + 0.5 + 0.25 * f64::from(flip);
                        za = f64::from(r.next_float() * 2.0 * flip as f32);
                    } else {
                        x = p[0] + 0.5 + 0.25 * f64::from(flip);
                        xa = f64::from(r.next_float() * 2.0 * flip as f32);
                    }
                    self.put(t, ParticleType::Portal, [x, y, z], [xa, ya, za]);
                }
            }
            // `SporeBlossomBlock`: spores fall from it, and fourteen tries at specks in the
            // air below and around.
            Animate::SporeBlossom => {
                let x = p[0] + r.next_double();
                let z_draw = r.next_double();
                let at = [x, p[1] + 0.7, p[2] + z_draw];
                self.put(t, ParticleType::FallingSporeBlossom, at, [0.0; 3]);
                for _ in 0..14 {
                    let ax = pos[0] + next_int_between(r, -10, 10);
                    let ay = pos[1] - r.next_int(10);
                    let az = pos[2] + next_int_between(r, -10, 10);
                    let s = Self::block_at(t, [ax, ay, az]);
                    if !blocks.collision_full_block(s) {
                        let at = [
                            f64::from(ax) + r.next_double(),
                            f64::from(ay) + r.next_double(),
                            f64::from(az) + r.next_double(),
                        ];
                        self.put(t, ParticleType::SporeBlossomAir, at, [0.0; 3]);
                    }
                }
            }
            // `WitherRoseBlock`: up to three puffs of smoke around its stem.
            Animate::WitherRose => {
                let Some(placed) = blocks.outline(state, pos, "") else {
                    return;
                };
                let Some(b) = placed.shape.bounds() else {
                    return;
                };
                let b = placed.offset.map_or(b, |o| b.moved(o));
                // `AABB.getCenter`: `Mth.lerp(0.5, min, max)`.
                let x = p[0] + (b.min[0] + 0.5 * (b.max[0] - b.min[0]));
                let z = p[2] + (b.min[2] + 0.5 * (b.max[2] - b.min[2]));
                for _ in 0..3 {
                    if next_boolean(r) {
                        let at = [
                            x + r.next_double() / 5.0,
                            p[1] + (0.5 - r.next_double()),
                            z + r.next_double() / 5.0,
                        ];
                        self.put(t, ParticleType::Smoke, at, [0.0; 3]);
                    }
                }
            }
            // `RepeaterBlock`: a powered repeater glows at its back torch or its moving one.
            Animate::Repeater => {
                if !get_bool(state, "powered") {
                    return;
                }
                let direction = get_dir(state, "facing").unwrap_or(Direction::North);
                let x = p[0] + 0.5 + (r.next_double() - 0.5) * 0.2;
                let y = p[1] + 0.4 + (r.next_double() - 0.5) * 0.2;
                let z = p[2] + 0.5 + (r.next_double() - 0.5) * 0.2;
                let mut along = -5.0_f32;
                if next_boolean(r) {
                    along = (get_int(state, "delay") * 2 - 1) as f32;
                }
                along /= 16.0;
                let n = direction.normal();
                let xo = f64::from(along * n[0] as f32);
                let zo = f64::from(along * n[2] as f32);
                self.add(t.world, &dust(REDSTONE, 1.0), [x + xo, y, z + zo], [0.0; 3]);
            }
            // `SculkSensorBlock`: an active sensor sheds blue-to-red dust from a side.
            Animate::SculkSensor => {
                if get(state, "sculk_sensor_phase") != Some("active") {
                    return;
                }
                let dir = random_direction(r);
                if dir == Direction::Up || dir == Direction::Down {
                    return;
                }
                let n = dir.normal();
                let x = p[0]
                    + 0.5
                    + if n[0] == 0 {
                        0.5 - r.next_double()
                    } else {
                        f64::from(n[0]) * 0.6
                    };
                let y = p[1] + 0.25;
                let z = p[2]
                    + 0.5
                    + if n[2] == 0 {
                        0.5 - r.next_double()
                    } else {
                        f64::from(n[2]) * 0.6
                    };
                let ya = f64::from(r.next_float()) * 0.04;
                let particle = Options {
                    kind: ParticleType::DustColorTransition,
                    data: ParticleData::DustTransition {
                        from: SCULK,
                        to: REDSTONE,
                        scale: 1.0,
                    },
                };
                self.add(t.world, &particle, [x, y, z], [0.0, ya, 0.0]);
            }
        }
    }

    /// `LeavesBlock` (drips in the rain, poplars' ambience) and
    /// `FallingParticlesLeavesBlock` (a leaf falls with the block's chance when nothing
    /// is right under it).
    fn leaves(
        &mut self,
        t: &AnimateTick<'_, '_>,
        state: u32,
        pos: [i32; 3],
        falling: Falling,
        poplar: bool,
        r: &mut LegacyRandom,
    ) {
        let blocks = t.env.blocks;
        let below = [pos[0], pos[1] - 1, pos[2]];
        let below_state = Self::block_at(t, below);
        if t.sky.is_raining_at([pos[0], pos[1] + 1, pos[2]])
            && r.next_int(15) == 1
            && (!blocks.can_occlude(below_state)
                || !blocks.face_sturdy(below_state, Direction::Up, Support::Full))
        {
            self.below(t, pos, r, &Options::simple(ParticleType::DrippingWater));
        }
        // `AmbientLeavesBlockSoundPlayer`: a poplar's rustle with a log and three of its
        // leaves around.
        if poplar && r.next_int(300) == 0 {
            let (mut logs, mut leaves) = (0, 0);
            for d in Direction::HORIZONTAL {
                let n = Self::block_at(t, offset(pos, d));
                if t.env
                    .tags
                    .is(n, "minecraft:required_for_poplar_leaf_ambience")
                {
                    logs += 1;
                }
                if crate::block::state::same_block(n, state) {
                    leaves += 1;
                }
                if logs == 1 && leaves == 3 {
                    sound_seed(&mut self.level_random);
                    break;
                }
            }
        }
        let (chance, particle) = match falling {
            Falling::None => return,
            Falling::Tinted { chance } => {
                let colour = match blocks.name(state) {
                    "minecraft:birch_leaves" => BIRCH_TINT,
                    "minecraft:spruce_leaves" => SPRUCE_TINT,
                    _ => (t.foliage)(pos),
                };
                let p = Options {
                    kind: ParticleType::TintedLeaves,
                    data: ParticleData::Colour(colour),
                };
                (chance, p)
            }
            Falling::Untinted {
                chance,
                kind,
                colour,
            } => {
                let data = colour.map_or(ParticleData::None, ParticleData::Colour);
                (chance, Options { kind, data })
            }
        };
        if r.next_float() < chance && !blocks.collision_face_full(below_state, Direction::Up) {
            self.below(t, pos, r, &particle);
        }
    }

    /// `BeehiveBlock.trySpawnDripParticles`: seven times in ten (the level's generator), a
    /// drop of honey from under the hive, or from under the block below it if that is
    /// low.
    fn honey_drip(&mut self, t: &AnimateTick<'_, '_>, state: u32, pos: [i32; 3]) {
        let blocks = t.env.blocks;
        if !blocks.fluid(state).is_empty() || self.level_random.next_float() < 0.3 {
            return;
        }
        let Some(shape) = collision_bounds(blocks, state, pos) else {
            return;
        };
        if shape.max[1] < 1.0 || t.env.tags.is(state, "minecraft:impermeable") {
            return;
        }
        let p = at(pos);
        let xs = [p[0] + shape.min[0], p[0] + shape.max[0]];
        let zs = [p[2] + shape.min[2], p[2] + shape.max[2]];
        let y = if shape.min[1] > 0.0 {
            p[1] + shape.min[1] - 0.05
        } else {
            let below = [pos[0], pos[1] - 1, pos[2]];
            let below_state = Self::block_at(t, below);
            let below_top = collision_bounds(blocks, below_state, below)
                .map_or(f64::NEG_INFINITY, |b| b.max[1]);
            let low = below_top < 1.0 || !blocks.collision_full_block(below_state);
            if !(low && blocks.fluid(below_state).is_empty()) {
                return;
            }
            p[1] - 0.05
        };
        let lr = &mut self.level_random;
        let x = ruthenium_javamath::mth::lerp_f64(lr.next_double(), xs[0], xs[1]);
        let z = ruthenium_javamath::mth::lerp_f64(lr.next_double(), zs[0], zs[1]);
        self.put(t, ParticleType::DrippingHoney, [x, y, z], [0.0; 3]);
    }

    /// A drop from one side of a block (`CryingObsidianBlock`): where the block doesn't
    /// occlude or the neighbour's face against it isn't sturdy.
    fn drip_from_side(
        &mut self,
        t: &AnimateTick<'_, '_>,
        state: u32,
        pos: [i32; 3],
        dir: Direction,
        r: &mut LegacyRandom,
        kind: ParticleType,
    ) {
        let blocks = t.env.blocks;
        let rel = offset(pos, dir);
        let rel_state = Self::block_at(t, rel);
        if blocks.can_occlude(state) && blocks.face_sturdy(rel_state, dir.opposite(), Support::Full)
        {
            return;
        }
        let n = dir.normal();
        let mut o = [0.0; 3];
        for i in 0..3 {
            o[i] = if n[i] == 0 {
                r.next_double()
            } else {
                0.5 + f64::from(n[i]) * 0.6
            };
        }
        let p = at(pos);
        self.put(t, kind, [p[0] + o[0], p[1] + o[1], p[2] + o[2]], [0.0; 3]);
    }

    /// `EnchantingTableBlock.isValidBookShelf`: a power provider at the offset and a
    /// transmitter (air, mostly) halfway.
    fn valid_bookshelf(&self, t: &AnimateTick<'_, '_>, pos: [i32; 3], o: [i32; 3]) -> bool {
        let tags = t.env.tags;
        tags.is(
            Self::block_at(t, add3(pos, o)),
            "minecraft:enchantment_power_provider",
        ) && tags.is(
            Self::block_at(t, add3(pos, [o[0] / 2, o[1], o[2] / 2])),
            "minecraft:enchantment_power_transmitter",
        )
    }

    /// `getMaxLocalRawBrightness`: the block light or the sky's less what the sky is
    /// darkened by, whichever is more.
    fn max_local_raw_brightness(&self, t: &AnimateTick<'_, '_>, pos: [i32; 3]) -> i32 {
        let level = t.env.level;
        let [x, y, z] = pos;
        if !(-30_000_000..30_000_000).contains(&x) || !(-30_000_000..30_000_000).contains(&z) {
            return 15;
        }
        let sky = if level.has_skylight() {
            i32::from(level.sky_light(x, y, z)) - t.sky_darken
        } else {
            0
        };
        i32::from(level.block_light(x, y, z)).max(sky)
    }

    /// `PointedDripstoneBlock.animateTick`: a hanging tip drips what is above its root,
    /// twelve times in a hundred (two in a hundred if that is no fluid a cauldron takes).
    fn dripstone(
        &mut self,
        t: &AnimateTick<'_, '_>,
        state: u32,
        pos: [i32; 3],
        r: &mut LegacyRandom,
    ) {
        let blocks = t.env.blocks;
        // `isFreeHangingStalactite`: a speleothem's tip pointing down, not in water.
        let stalactite = t.env.tags.is(state, "minecraft:speleothems")
            && get(state, "vertical_direction") == Some("down");
        if !stalactite || get(state, "thickness") != Some("tip") || get_bool(state, "waterlogged") {
            return;
        }
        let v = r.next_float();
        if v > 0.12 {
            return;
        }
        // `findRootBlock`: up the column of this block pointing down, to the first other
        // block, at most ten blocks up.
        let level = t.env.level;
        let mut root = None;
        for i in 1..11 {
            let y = pos[1] + i;
            let s = level.block(pos[0], y, pos[2]);
            if !crate::block::state::same_block(s, state) {
                root = Some(y);
                break;
            }
            if y < level.min_y()
                || y >= level.min_y() + level.height()
                || get(s, "vertical_direction") != Some("down")
            {
                break;
            }
        }
        let Some(root) = root else {
            return;
        };
        let above = [pos[0], root + 1, pos[2]];
        let above_state = level.block(above[0], above[1], above[2]);
        let evaporates = || {
            let cell = [above[0] >> 2, above[1] >> 2, above[2] >> 2];
            t.environment.water_evaporates(level.noise_biome_id(cell))
        };
        let fluid = if blocks.name(above_state) == "minecraft:mud" && !evaporates() {
            Fluid::Water
        } else {
            blocks.fluid(above_state).fluid
        };
        let fills_cauldron = matches!(fluid, Fluid::Water | Fluid::Lava);
        if !(v < 0.02 || fills_cauldron) {
            return;
        }
        // `spawnDripParticle`: from the tip's bottom, where its offset puts it.
        let o = blocks.state(state).offset.map_or([0.0; 3], |o| {
            crate::blocks::offset(pos, o.vertical, o.max_horizontal, o.max_vertical)
        });
        let p = at(pos);
        // `SHAPE_TIP_DOWN.min(Y)`: five sixteenths.
        let start = 5.0 / 16.0;
        let at = [p[0] + 0.5 + o[0], p[1] + start - 0.0625, p[2] + 0.5 + o[2]];
        let kind = match fluid {
            Fluid::Empty => self.default_dripstone_particle(t),
            Fluid::Lava | Fluid::FlowingLava => ParticleType::DrippingDripstoneLava,
            _ => ParticleType::DrippingDripstoneWater,
        };
        self.put(t, kind, at, [0.0; 3]);
    }

    /// `visual/default_dripstone_particle`: the dimension's (water's drop where it names
    /// none; the nether's is lava's).
    fn default_dripstone_particle(&self, t: &AnimateTick<'_, '_>) -> ParticleType {
        t.environment
            .attributes
            .get("minecraft:visual/default_dripstone_particle")
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v.get("type").and_then(|t| t.as_str()))
            })
            .and_then(|id| {
                if id.contains(':') {
                    ParticleType::from_name(id)
                } else {
                    ParticleType::from_name(&format!("minecraft:{id}"))
                }
            })
            .unwrap_or(ParticleType::DrippingDripstoneWater)
    }

    /// `LightningRodBlock`: in a thunderstorm, sparks along a rod at the top of its column,
    /// more often as the game time nears a multiple of 200 (the level's generator).
    fn lightning_rod(&mut self, t: &AnimateTick<'_, '_>, state: u32, pos: [i32; 3]) {
        let level = t.env.level;
        if !level.weather.is_thundering()
            || i64::from(self.level_random.next_int(200)) > t.game_time.rem_euclid(200)
            || pos[1] != world_surface(t, pos[0], pos[2]) - 1
        {
            return;
        }
        let axis = get_dir(state, "facing").unwrap_or(Direction::Up).axis();
        let lr = &mut self.level_random;
        let count = lr.next_int(2) + 1;
        let centre = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + 0.5,
            f64::from(pos[2]) + 0.5,
        ];
        for _ in 0..count {
            let lr = &mut self.level_random;
            let mut at = [0.0; 3];
            for (i, a) in Axis::ALL.into_iter().enumerate() {
                let reach = if axis == a { 0.5 } else { 0.125 };
                at[i] = centre[i] + super::ambient::next_double_between(lr, -1.0, 1.0) * reach;
            }
            let mut vel = [0.0; 3];
            for (i, a) in Axis::ALL.into_iter().enumerate() {
                if axis == a {
                    vel[i] = super::ambient::next_double_between(lr, -1.0, 1.0);
                }
            }
            self.put(t, ParticleType::ElectricSpark, at, vel);
        }
    }

    /// `BaseFireBlock`: a crackle one time in 24; smoke rising off what burns, or (on
    /// sturdy ground or what burns) three puffs in the upper half.
    fn fire(&mut self, t: &AnimateTick<'_, '_>, pos: [i32; 3], soul: bool, r: &mut LegacyRandom) {
        if r.next_int(24) == 0 {
            r.next_float();
            r.next_float();
            sound_seed(&mut self.level_random);
        }
        let blocks = t.env.blocks;
        // `canBurn`: soul fire burns on anything; fire on what catches (not waterlogged).
        let can_burn =
            |s: u32| soul || (blocks.kinds().of(s).ignite_odds > 0 && !get_bool(s, "waterlogged"));
        let below_pos = [pos[0], pos[1] - 1, pos[2]];
        let below = Self::block_at(t, below_pos);
        let p = at(pos);
        // A tenth as a float, as a double.
        let tenth = 0.100_000_001_490_116_12;
        let large = ParticleType::LargeSmoke;
        if !can_burn(below) && !blocks.face_sturdy(below, Direction::Up, Support::Full) {
            if can_burn(Self::block_at(t, offset(pos, Direction::West))) {
                for _ in 0..2 {
                    let xx = p[0] + r.next_double() * tenth;
                    let yy = p[1] + r.next_double();
                    let zz = p[2] + r.next_double();
                    self.put(t, large, [xx, yy, zz], [0.0; 3]);
                }
            }
            if can_burn(Self::block_at(t, offset(pos, Direction::East))) {
                for _ in 0..2 {
                    let xx = f64::from(pos[0] + 1) - r.next_double() * tenth;
                    let yy = p[1] + r.next_double();
                    let zz = p[2] + r.next_double();
                    self.put(t, large, [xx, yy, zz], [0.0; 3]);
                }
            }
            if can_burn(Self::block_at(t, offset(pos, Direction::North))) {
                for _ in 0..2 {
                    let xx = p[0] + r.next_double();
                    let yy = p[1] + r.next_double();
                    let zz = p[2] + r.next_double() * tenth;
                    self.put(t, large, [xx, yy, zz], [0.0; 3]);
                }
            }
            if can_burn(Self::block_at(t, offset(pos, Direction::South))) {
                for _ in 0..2 {
                    let xx = p[0] + r.next_double();
                    let yy = p[1] + r.next_double();
                    let zz = f64::from(pos[2] + 1) - r.next_double() * tenth;
                    self.put(t, large, [xx, yy, zz], [0.0; 3]);
                }
            }
            if can_burn(Self::block_at(t, offset(pos, Direction::Up))) {
                for _ in 0..2 {
                    let xx = p[0] + r.next_double();
                    let yy = f64::from(pos[1] + 1) - r.next_double() * tenth;
                    let zz = p[2] + r.next_double();
                    self.put(t, large, [xx, yy, zz], [0.0; 3]);
                }
            }
        } else {
            for _ in 0..3 {
                let xx = p[0] + r.next_double();
                let yy = p[1] + r.next_double() * 0.5 + 0.5;
                let zz = p[2] + r.next_double();
                self.put(t, large, [xx, yy, zz], [0.0; 3]);
            }
        }
    }

    /// `RedstoneWireBlock`: powered wire glows along each side it runs (and up the
    /// blocks it climbs), in its power's colour.
    fn redstone_wire(
        &mut self,
        t: &AnimateTick<'_, '_>,
        state: u32,
        pos: [i32; 3],
        r: &mut LegacyRandom,
    ) {
        let power = get_int(state, "power");
        if power == 0 {
            return;
        }
        let colour = wire_colour(power);
        for d in Direction::HORIZONTAL {
            match get(state, d.name()) {
                Some("up") => {
                    self.wire_line(t, pos, r, colour, d, Direction::Up, -0.5, 0.5);
                    self.wire_line(t, pos, r, colour, Direction::Down, d, 0.0, 0.5);
                }
                Some("side") => self.wire_line(t, pos, r, colour, Direction::Down, d, 0.0, 0.5),
                _ => self.wire_line(t, pos, r, colour, Direction::Down, d, 0.0, 0.3),
            }
        }
    }

    /// `spawnParticlesAlongLine`: a fifth of the line's length is the chance of a speck
    /// somewhere along it, on the block's side `side`.
    #[allow(clippy::too_many_arguments)]
    fn wire_line(
        &mut self,
        t: &AnimateTick<'_, '_>,
        pos: [i32; 3],
        r: &mut LegacyRandom,
        colour: i32,
        side: Direction,
        along: Direction,
        from: f32,
        to: f32,
    ) {
        let span = to - from;
        if r.next_float() >= 0.2 * span {
            return;
        }
        let on_line = from + span * r.next_float();
        let s = side.normal();
        let a = along.normal();
        let mut o = [0.0; 3];
        for i in 0..3 {
            o[i] = 0.5 + f64::from(0.4375_f32 * s[i] as f32) + f64::from(on_line * a[i] as f32);
        }
        let p = at(pos);
        let at = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
        self.add(t.world, &dust(colour, 1.0), at, [0.0; 3]);
    }
}

/// `getHeight(WORLD_SURFACE, x, z)`: one above the column's highest block that isn't air;
/// the level's bottom where there is none.
fn world_surface(t: &AnimateTick<'_, '_>, x: i32, z: i32) -> i32 {
    let level = t.env.level;
    let blocks = t.env.blocks;
    let bottom = level.min_y();
    let Some(Some(top)) = level.top_filled_section(x, z, |s| blocks.is_air(s)) else {
        return bottom;
    };
    let from = bottom + (top as i32 + 1) * 16;
    (bottom..from)
        .rev()
        .find(|&y| !blocks.is_air(level.block(x, y, z)))
        .map_or(bottom, |y| y + 1)
}
