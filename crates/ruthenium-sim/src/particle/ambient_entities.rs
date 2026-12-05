//! Block entities' client ticks that make particles (`Level.tickBlockEntities`): lit
//! campfires' smoke, spawners' flames, trial spawners and vaults, potent sulfur's gas and
//! geysers. They all draw from the level's generator.
//!
//! Vanilla ticks block entities in the order their chunks came; these go by the loaded
//! chunks' order. The generator isn't shared with the server, so only the order of the
//! draws between block entities differs.

use std::collections::HashMap;

use ruthenium_data::v26_3::registries::{BlockEntityType, ParticleType};
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::ambient::{at, collision_bounds, next_boolean, next_double_between, sound_seed};
use super::engine::ParticleEngine;
use super::piece::World;
use crate::block::state::{get, get_bool, get_dir};
use crate::direction::Direction;
use crate::fluid::Fluid;
use crate::player::Env;

/// A player as block entities look for one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerAt {
    pub uuid: u128,
    pub position: [f64; 3],
    pub height: f32,
    /// Alive and no spectator (`NO_SPECTATORS` and `LIVING_ENTITY_STILL_ALIVE`).
    pub counts: bool,
}

/// What block entities keep between ticks on the client.
#[derive(Debug, Default)]
pub(crate) struct EntityState {
    /// Potent sulfur's `eruptionTick`: the game time its block entity came, by
    /// position, with the tick it was last seen.
    pub(crate) eruptions: HashMap<[i32; 3], (i64, u64)>,
    ticks: u64,
}

/// The block entities' ticks of one client tick.
#[derive(Clone, Copy)]
pub struct EntityTick<'a> {
    pub env: Env<'a>,
    /// The game time before this tick's goes on (block entities tick before the level).
    pub game_time: i64,
    pub players: &'a [PlayerAt],
}

impl std::fmt::Debug for EntityTick<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntityTick")
            .field("game_time", &self.game_time)
            .field("players", &self.players)
            .finish_non_exhaustive()
    }
}

/// `Vec3.offsetRandom`: each axis moved by up to half of `f` either way.
fn offset_random(v: [f64; 3], r: &mut LegacyRandom, f: f32) -> [f64; 3] {
    let x = f64::from((r.next_float() - 0.5) * f);
    let y = f64::from((r.next_float() - 0.5) * f);
    let z = f64::from((r.next_float() - 0.5) * f);
    [v[0] + x, v[1] + y, v[2] + z]
}

fn centre(pos: [i32; 3]) -> [f64; 3] {
    let p = at(pos);
    [p[0] + 0.5, p[1] + 0.5, p[2] + 0.5]
}

fn compound(tag: Option<&Tag>) -> Option<&Compound> {
    tag.and_then(Tag::as_compound)
}

/// An item stack's tag that holds an item.
fn holds_item(tag: &Tag) -> bool {
    tag.as_compound().is_some_and(|c| {
        c.string("id").is_some_and(|id| id != "minecraft:air") && c.int("count").unwrap_or(1) > 0
    })
}

/// A UUID as an int array's four ints.
fn uuid_of(tag: &Tag) -> Option<u128> {
    match tag {
        Tag::IntArray(a) if a.len() == 4 => Some(
            a.iter()
                .fold(0_u128, |u, &i| (u << 32) | u128::from(i as u32)),
        ),
        _ => None,
    }
}

impl ParticleEngine {
    /// Every loaded block entity's client tick that makes particles.
    pub fn tick_block_entities(
        &mut self,
        world: &World<'_>,
        state: &mut super::ambient::Ambient,
        t: &EntityTick<'_>,
    ) {
        let level = t.env.level;
        let entities = &mut state.entities;
        entities.ticks += 1;
        let tick = entities.ticks;
        let mut found = Vec::new();
        for (cx, cz) in level.chunk_positions() {
            let Some(column) = level.column(cx, cz) else {
                continue;
            };
            for record in column.block_entities() {
                let kind = u32::try_from(record.kind)
                    .ok()
                    .and_then(BlockEntityType::from_id);
                if matches!(
                    kind,
                    Some(
                        BlockEntityType::Campfire
                            | BlockEntityType::MobSpawner
                            | BlockEntityType::TrialSpawner
                            | BlockEntityType::Vault
                            | BlockEntityType::PotentSulfur
                    )
                ) {
                    found.push((kind, record.pos, record.tag.clone()));
                }
            }
        }
        for (kind, pos, tag) in found {
            let block = level.block(pos[0], pos[1], pos[2]);
            let name = t.env.blocks.name(block);
            let tag = compound(tag.as_deref());
            match kind {
                Some(BlockEntityType::Campfire)
                    if (name == "minecraft:campfire" || name == "minecraft:soul_campfire")
                        && get_bool(block, "lit") =>
                {
                    self.campfire_tick(world, pos, block, tag);
                }
                Some(BlockEntityType::MobSpawner) if name == "minecraft:spawner" => {
                    self.spawner_tick(world, t, pos, tag);
                }
                Some(BlockEntityType::TrialSpawner) if name == "minecraft:trial_spawner" => {
                    self.trial_spawner_tick(world, t, pos, block);
                }
                Some(BlockEntityType::Vault) if name == "minecraft:vault" => {
                    self.vault_tick(world, t, pos, block, tag);
                }
                Some(BlockEntityType::PotentSulfur) if name == "minecraft:potent_sulfur" => {
                    let entry = state
                        .entities
                        .eruptions
                        .entry(pos)
                        .or_insert((t.game_time, tick));
                    entry.1 = tick;
                    let eruption = entry.0;
                    self.potent_sulfur_tick(world, t, pos, block, eruption);
                }
                _ => {}
            }
        }
        state
            .entities
            .eruptions
            .retain(|_, (_, seen)| *seen == tick);
    }

    /// `CampfireBlockEntity.particleTick`: smoke rising a tenth of the time, and over
    /// each slot with food, a little smoke a fifth of the time.
    fn campfire_tick(
        &mut self,
        world: &World<'_>,
        pos: [i32; 3],
        block: u32,
        tag: Option<&Compound>,
    ) {
        let signal = get_bool(block, "signal_fire");
        if self.level_random.next_float() < 0.11 {
            let mut i = 0;
            while i < self.level_random.next_int(2) + 2 {
                self.campfire_smoke(world, pos, signal);
                i += 1;
            }
        }
        let rotation = get_dir(block, "facing")
            .unwrap_or(Direction::North)
            .data_2d();
        let mut slots = [false; 4];
        if let Some(tag) = tag {
            for item in tag.list("Items") {
                let slot = item
                    .as_compound()
                    .and_then(|c| c.int("Slot"))
                    .and_then(|s| usize::try_from(s).ok());
                if let Some(slot) = slot.filter(|&s| s < 4)
                    && holds_item(item)
                {
                    slots[slot] = true;
                }
            }
        }
        for (slot, full) in slots.into_iter().enumerate() {
            if full && self.level_random.next_float() < 0.2 {
                let direction = Direction::from_2d((slot as i32 + rotation).rem_euclid(4));
                let n = direction.normal();
                let c = direction.clockwise().normal();
                let x = f64::from(pos[0]) + 0.5 - f64::from(n[0] as f32 * 0.3125)
                    + f64::from(c[0] as f32 * 0.3125);
                let y = f64::from(pos[1]) + 0.5;
                let z = f64::from(pos[2]) + 0.5 - f64::from(n[2] as f32 * 0.3125)
                    + f64::from(c[2] as f32 * 0.3125);
                for _ in 0..4 {
                    let smoke = Options::simple(ParticleType::Smoke);
                    self.add(world, &smoke, [x, y, z], [0.0, 5.0e-4, 0.0]);
                }
            }
        }
    }

    /// `CampfireBlock.makeParticles` (not smoking): a column of the campfire's smoke,
    /// always shown and past the limit.
    pub(crate) fn campfire_smoke(&mut self, world: &World<'_>, pos: [i32; 3], signal: bool) {
        let r = &mut self.level_random;
        let side = |r: &mut LegacyRandom| {
            let d = r.next_double() / 3.0;
            d * if next_boolean(r) { 1.0 } else { -1.0 }
        };
        let x = f64::from(pos[0]) + 0.5 + side(r);
        let y = f64::from(pos[1]) + r.next_double() + r.next_double();
        let z = f64::from(pos[2]) + 0.5 + side(r);
        let kind = if signal {
            ParticleType::CampfireSignalSmoke
        } else {
            ParticleType::CampfireCosySmoke
        };
        self.add_with(
            world,
            &Options::simple(kind),
            true,
            true,
            [x, y, z],
            [0.0, 0.07, 0.0],
        );
    }

    /// `hasNearbyAlivePlayer`.
    fn player_near(t: &EntityTick<'_>, p: [f64; 3], range: f64) -> bool {
        t.players.iter().any(|player| {
            let d = [0, 1, 2].map(|i| player.position[i] - p[i]);
            player.counts
                && (range < 0.0 || d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < range * range)
        })
    }

    /// `BaseSpawner.clientTick`: with a player in range and a mob to show, smoke and a
    /// flame somewhere in the cage. (Vanilla's mob to show is made when the spawner is
    /// first drawn; here, when the spawner names one.)
    fn spawner_tick(
        &mut self,
        world: &World<'_>,
        t: &EntityTick<'_>,
        pos: [i32; 3],
        tag: Option<&Compound>,
    ) {
        let range = tag.and_then(|c| c.int("RequiredPlayerRange")).unwrap_or(16);
        if !Self::player_near(t, centre(pos), f64::from(range)) {
            return;
        }
        let shows = tag
            .and_then(|c| compound(c.get("SpawnData")))
            .and_then(|d| compound(d.get("entity")))
            .is_some_and(|e| e.string("id").is_some());
        if !shows {
            return;
        }
        let r = &mut self.level_random;
        let p = at(pos);
        let at = [
            p[0] + r.next_double(),
            p[1] + r.next_double(),
            p[2] + r.next_double(),
        ];
        self.add(world, &Options::simple(ParticleType::Smoke), at, [0.0; 3]);
        self.add(world, &Options::simple(ParticleType::Flame), at, [0.0; 3]);
    }

    /// `TrialSpawner.tickClient`: its state's particles (`TrialSpawnerState`'s
    /// emissions) and, while it can spawn, its ambient sound's chance.
    fn trial_spawner_tick(
        &mut self,
        world: &World<'_>,
        t: &EntityTick<'_>,
        pos: [i32; 3],
        block: u32,
    ) {
        let ominous = get_bool(block, "ominous");
        let state = get(block, "trial_spawner_state").unwrap_or("inactive");
        let c = centre(pos);
        let smoke = Options::simple(ParticleType::Smoke);
        match state {
            "waiting_for_players" | "waiting_for_reward_ejection" | "ejecting_reward" => {
                if self.level_random.next_int(2) == 0 {
                    let v = offset_random(c, &mut self.level_random, 0.9);
                    let kind = if ominous {
                        ParticleType::SoulFireFlame
                    } else {
                        ParticleType::SmallFlame
                    };
                    self.add(world, &Options::simple(kind), v, [0.0; 3]);
                }
            }
            "active" => {
                let v = offset_random(c, &mut self.level_random, 1.0);
                self.add(world, &smoke, v, [0.0; 3]);
                let kind = if ominous {
                    ParticleType::SoulFireFlame
                } else {
                    ParticleType::Flame
                };
                self.add(world, &Options::simple(kind), v, [0.0; 3]);
            }
            "cooldown" => {
                let v = offset_random(c, &mut self.level_random, 0.9);
                if self.level_random.next_int(3) == 0 {
                    self.add(world, &smoke, v, [0.0; 3]);
                }
                if t.game_time % 20 == 0 {
                    let top = [c[0], c[1] + 0.5, c[2]];
                    let count = self.level_random.next_int(4) + 20;
                    for _ in 0..count {
                        self.add(world, &smoke, top, [0.0; 3]);
                    }
                }
            }
            _ => {}
        }
        if matches!(state, "waiting_for_players" | "active")
            && self.level_random.next_float() <= 0.02
        {
            let r = &mut self.level_random;
            r.next_float();
            r.next_float();
            sound_seed(r);
        }
    }

    /// `VaultBlockEntity.Client.tick`: every second, sparks from the keyhole to each
    /// connected player in range; smoke in the cage half the time, with a flame while it
    /// shows an item; its ambient sound's chance.
    fn vault_tick(
        &mut self,
        world: &World<'_>,
        t: &EntityTick<'_>,
        pos: [i32; 3],
        block: u32,
        tag: Option<&Compound>,
    ) {
        let shared = tag.and_then(|c| compound(c.get("shared_data")));
        let shows = shared
            .and_then(|s| s.get("display_item"))
            .is_some_and(holds_item);
        if t.game_time % 20 == 0
            && let Some(shared) = shared
        {
            let range = match shared.get("connected_particles_range") {
                Some(Tag::Double(d)) => *d,
                Some(Tag::Float(f)) => f64::from(*f),
                // `VaultConfig.DEFAULT.deactivationRange`.
                _ => 4.5,
            };
            let facing = get_dir(block, "facing")
                .unwrap_or(Direction::North)
                .normal();
            // `keyholePos`: the bottom centre, half a block out the front, 1.75 up.
            let keyhole = [
                f64::from(pos[0]) + 0.5 + f64::from(facing[0]) * 0.5,
                f64::from(pos[1]) + 1.75,
                f64::from(pos[2]) + 0.5 + f64::from(facing[2]) * 0.5,
            ];
            for uuid in shared.list("connected_players").iter().filter_map(uuid_of) {
                let Some(player) = t.players.iter().find(|p| p.uuid == uuid) else {
                    continue;
                };
                let b = player.position.map(ruthenium_javamath::mth::floor);
                let d = [0, 1, 2].map(|i| f64::from(b[i] - pos[i]));
                if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > range * range {
                    continue;
                }
                let target = [
                    player.position[0],
                    player.position[1] + f64::from(player.height / 2.0),
                    player.position[2],
                ];
                let direction = [0, 1, 2].map(|i| target[i] - keyhole[i]);
                let r = &mut self.level_random;
                let count = super::ambient::next_int_between(r, 2, 5);
                for _ in 0..count {
                    let v = offset_random(direction, &mut self.level_random, 1.0);
                    let p = Options::simple(ParticleType::VaultConnection);
                    self.add(world, &p, keyhole, v);
                }
            }
        }
        let r = &mut self.level_random;
        if r.next_float() <= 0.5 {
            // `randomPosInsideCage`.
            let p = at(pos);
            let x = p[0] + next_double_between(r, 0.1, 0.9);
            let y = p[1] + next_double_between(r, 0.25, 0.75);
            let z = p[2] + next_double_between(r, 0.1, 0.9);
            self.add(
                world,
                &Options::simple(ParticleType::Smoke),
                [x, y, z],
                [0.0; 3],
            );
            if shows {
                let kind = if get_bool(block, "ominous") {
                    ParticleType::SoulFireFlame
                } else {
                    ParticleType::SmallFlame
                };
                self.add(world, &Options::simple(kind), [x, y, z], [0.0; 3]);
            }
        }
        if shows && self.level_random.next_float() <= 0.02 {
            let r = &mut self.level_random;
            r.next_float();
            r.next_float();
            sound_seed(r);
        }
    }

    /// `PotentSulfurBlockEntity`'s client tickers: a wet or dormant block puffs gas over
    /// its water every second; an erupting one sends up a geyser every second from
    /// when its block entity came, and its sound every two.
    fn potent_sulfur_tick(
        &mut self,
        world: &World<'_>,
        t: &EntityTick<'_>,
        pos: [i32; 3],
        block: u32,
        eruption: i64,
    ) {
        match get(block, "potent_sulfur_state") {
            Some("wet" | "dormant") => {
                if t.game_time % 20 == 0
                    && let Some(source) = gas_source(t, pos)
                {
                    let p = Options::simple(ParticleType::NoxiousGasCloud);
                    self.add(world, &p, centre(source), [0.0; 3]);
                }
            }
            Some("erupting" | "continuous") => {
                let Some(source) = gas_source(t, pos) else {
                    return;
                };
                let since = t.game_time - eruption;
                if since % 20 == 0 {
                    let p = Options {
                        kind: ParticleType::Geyser,
                        data: ParticleData::Geyser {
                            water_blocks: source[1] - pos[1] - 1,
                        },
                    };
                    let s = at(source);
                    self.add(world, &p, [s[0] + 0.5, s[1], s[2] + 0.5], [0.0; 3]);
                }
                if since % 40 == 0 {
                    sound_seed(&mut self.level_random);
                }
            }
            _ => {}
        }
    }
}

/// `isGeyserPassableBlock`: air, water, or a block with nothing to collide with.
fn geyser_passable(t: &EntityTick<'_>, state: u32, pos: [i32; 3]) -> bool {
    let blocks = t.env.blocks;
    blocks.is_air(state)
        || blocks.name(state) == "minecraft:water"
        || collision_bounds(blocks, state, pos).is_none()
}

/// `findNoxiousGasSourceBlock`: up through the water sources over the sulfur (at most
/// five blocks), the first block the gas passes that isn't one.
fn gas_source(t: &EntityTick<'_>, origin: [i32; 3]) -> Option<[i32; 3]> {
    let level = t.env.level;
    let blocks = t.env.blocks;
    for y in origin[1] + 1..=origin[1] + 5 {
        let pos = [origin[0], y, origin[2]];
        let state = level.block(pos[0], pos[1], pos[2]);
        let fluid = blocks.fluid(state);
        let source_water = fluid.fluid == Fluid::Water && fluid.is_source();
        if !source_water
            || (blocks.name(state) != "minecraft:water" && !geyser_passable(t, state, pos))
        {
            return (blocks.is_air(state) || geyser_passable(t, state, pos)).then_some(pos);
        }
    }
    None
}
